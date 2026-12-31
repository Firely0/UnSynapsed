use super::*;
use crate::catalog::winrt::{self, Runtime};
use std::{
    cell::{Cell, RefCell},
    collections::BTreeMap,
    rc::Weak,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver},
    },
    time::{Duration, Instant},
};
use windows::{
    Devices::{
        Bluetooth::{
            BluetoothCacheMode, BluetoothConnectionStatus, BluetoothLEDevice,
            GenericAttributeProfile::*,
        },
        Enumeration::DeviceInformation,
    },
    Foundation::TypedEventHandler,
    Storage::Streams::{DataReader, DataWriter},
    core::{GUID, HSTRING, RuntimeType},
};
use windows_future::IAsyncOperation;

#[path = "winrt/watch.rs"]
mod watch;
use watch::Watch;

// Check the budget before starting the operation, including a write. A
// timeout of the last read must not leave an unobserved command in flight.
fn wait<T: RuntimeType + Send + 'static>(
    start: impl FnOnce() -> windows::core::Result<IAsyncOperation<T>>,
) -> Result<T> {
    let left = deadline::remaining(Duration::from_secs(3))?;
    winrt::wait_for(start()?, left)
}

#[derive(Default)]
struct Devices {
    entries: BTreeMap<Unit, (HSTRING, BluetoothLEDevice)>,
    // One live subscription per service for Pod, battery, lighting and
    // profile operations. A weak entry never keeps a connection open.
    live: BTreeMap<Unit, Weak<Connection>>,
    runtime: Option<Runtime>,
}
thread_local! {static DEVICES:RefCell<Devices>=RefCell::new(Devices::default());}
pub(crate) fn known_units() -> Vec<Unit> {
    DEVICES.with_borrow_mut(|known| {
        let Devices { entries, live, .. } = &mut *known;
        entries.retain(|&unit, (id, dev)| {
            let active = dev
                .ConnectionStatus()
                .is_ok_and(|s| s == BluetoothConnectionStatus::Connected)
                && live
                    .get(&unit)
                    .and_then(Weak::upgrade)
                    .is_none_or(|io| io.owns_subscription());
            if !active {
                disconnected(live, unit, id);
            }
            active
        });
        known.entries.keys().copied().collect()
    })
}

fn characteristic(service: &GattDeviceService, id: GUID) -> Result<GattCharacteristic> {
    let result = wait(|| service.GetCharacteristicsForUuidAsync(id))?;
    ensure!(
        result.Status()? == GattCommunicationStatus::Success,
        "Bluetooth service inaccessible"
    );
    let chars = result.Characteristics()?;
    ensure!(
        chars.Size()? == 1,
        "Missing or ambiguous Bluetooth characteristic"
    );
    Ok(chars.GetAt(0)?)
}

fn bytes(buffer: &windows::Storage::Streams::IBuffer) -> Result<Vec<u8>> {
    let len = buffer.Length()? as usize;
    ensure!(
        (1..=512).contains(&len),
        "Invalid Bluetooth response length"
    );
    let mut b = vec![0; len];
    DataReader::FromBuffer(buffer)?.ReadBytes(&mut b)?;
    Ok(b)
}

fn accessory_pid(device: &BluetoothLEDevice, family: Family) -> Result<u16> {
    // Bluetooth SIG Device Information / PnP ID, USB-IF vendor namespace.
    let services = wait(|| {
        device.GetGattServicesForUuidAsync(GUID::from_u128(0x0000180a_0000_1000_8000_00805f9b34fb))
    })?;
    let list = services.Services()?;
    ensure!(
        services.Status()? == GattCommunicationStatus::Success && list.Size()? == 1,
        "Missing Bluetooth device information"
    );
    let id = characteristic(
        &list.GetAt(0)?,
        GUID::from_u128(0x00002a50_0000_1000_8000_00805f9b34fb),
    )?;
    // The parameterless overload can return a stale Windows cache entry.
    // The access decision must come from the current peripheral.
    let reply = wait(|| id.ReadValueWithCacheModeAsync(BluetoothCacheMode::Uncached))?;
    ensure!(
        reply.Status()? == GattCommunicationStatus::Success,
        "Missing Bluetooth PnP ID"
    );
    parse_pnp(&bytes(&reply.Value()?)?, family)
}
type Ccc = GattClientCharacteristicConfigurationDescriptorValue;
fn active(service: &GattDeviceService, family: Family) -> Result<BluetoothLEDevice> {
    let device = service.Device()?;
    ensure!(
        service.Uuid()? == GUID::from_u128(family.ids()[0])
            && device.ConnectionStatus()? == BluetoothConnectionStatus::Connected
            && device.DeviceInformation()?.Pairing()?.IsPaired()?,
        "Bluetooth device is not paired and connected"
    );
    Ok(device)
}

// Several service paths can refer to one peripheral. Do this once when
// selecting the service, before any notification subscription or command.
fn single_service(service: &GattDeviceService, family: Family) -> Result<BluetoothLEDevice> {
    let device = active(service, family)?;
    let result = wait(|| device.GetGattServicesForUuidAsync(service.Uuid()?))?;
    ensure!(
        result.Status()? == GattCommunicationStatus::Success,
        "Bluetooth service inaccessible"
    );
    let list = result.Services()?;
    let handle = service.AttributeHandle()?;
    ensure!(
        list.Size()? == 1 && handle != 0 && list.GetAt(0)?.AttributeHandle()? == handle,
        "Ambiguous Bluetooth service"
    );
    Ok(device)
}

fn notifications(properties: GattCharacteristicProperties, mode: Ccc) -> Result<()> {
    ensure!(
        properties.contains(GattCharacteristicProperties::Notify),
        "Bluetooth notifications unavailable"
    );
    // An active subscription from another client has no request ownership.
    // Reuse our own live connection before attempting a second subscription.
    ensure!(mode == Ccc::None, "Bluetooth characteristic in use");
    Ok(())
}

fn subscription_mode(rx: &GattCharacteristic) -> Result<Ccc> {
    let state = wait(|| rx.ReadClientCharacteristicConfigurationDescriptorAsync())?;
    ensure!(
        state.Status()? == GattCommunicationStatus::Success,
        "Cannot check Bluetooth notifications"
    );
    Ok(state.ClientCharacteristicConfigurationDescriptor()?)
}

fn retained_notification(subscribed: &Cell<bool>, mode: Ccc) -> bool {
    // Only a successful subscription can grant ownership. A later Notify
    // value on the same host path might belong to another editor.
    if mode != Ccc::Notify {
        subscribed.set(false);
    }
    subscribed.get()
}

struct Inbox {
    queue: Receiver<Vec<u8>>,
    invalid: Arc<AtomicBool>,
}

impl Inbox {
    fn channel(
        family: Family,
        pid: u16,
    ) -> (Self, impl Fn(Option<Vec<u8>>) + Send + Sync + 'static) {
        let (sender, queue) = mpsc::sync_channel(16);
        let invalid = Arc::new(AtomicBool::new(false));
        let inbox = Self {
            queue,
            invalid: invalid.clone(),
        };
        let startup = protocol30::StartupStatus::default();
        startup.subscribe(pid);
        let receive = move |data: Option<Vec<u8>>| {
            if let Some(data) = data
                && (startup.consume(&data)
                    || is_headset_event(family, &data)
                    || sender.try_send(data).is_ok())
            {
                return;
            }
            // Never let the next packet stand in for a missing fragment.
            invalid.store(true, Ordering::Release);
            // Wake a reader even when the failure delivered no data. A
            // queued packet is rejected by the same validity check.
            let _ = sender.try_send(Vec::new());
        };
        (inbox, receive)
    }
    fn valid(&self) -> Result<()> {
        ensure!(
            !self.invalid.load(Ordering::Acquire),
            "Bluetooth notification stream interrupted. Scan again."
        );
        Ok(())
    }

    fn read(&self) -> Result<Vec<u8>> {
        self.valid()?;
        let data = self
            .queue
            .recv_timeout(deadline::remaining(Duration::from_millis(1500))?)
            .context("No Bluetooth reply")?;
        self.valid()?;
        Ok(data)
    }
}
pub(super) fn write_mode(
    family: Family,
    properties: GattCharacteristicProperties,
) -> Result<GattWriteOption> {
    // Kitty uses write commands. The rzDevice30 paths request
    // writes with a response. Negotiate once, before sending any packets.
    let request = properties.contains(GattCharacteristicProperties::Write);
    let command = properties.contains(GattCharacteristicProperties::WriteWithoutResponse);
    Ok(if family.command(request, command)? {
        GattWriteOption::WriteWithoutResponse
    } else {
        GattWriteOption::WriteWithResponse
    })
}

pub(super) struct Connection {
    stream: Stream,
    watch: Watch,
    id: HSTRING,
    family: Family,
    pub(super) service: GattDeviceService,
    tx: GattCharacteristic,
    write_mode: GattWriteOption,
    rx: GattCharacteristic,
    handle: i64,
    inbox: Inbox,
    subscribed: Cell<bool>,
    numbered: Option<numbered::Subscription>,
    pub(super) pid: u16,
}
impl Drop for Connection {
    fn drop(&mut self) {
        let _ = self.rx.RemoveValueChanged(self.handle);
        if self.owns_subscription()
            && let Ok(op) = self
                .rx
                .WriteClientCharacteristicConfigurationDescriptorAsync(Ccc::None)
        {
            // Release our subscription even if its last operation expired.
            let _ = winrt::wait(op);
        }
        let _ = self.service.Close();
    }
}
impl Channel for Connection {
    fn stream(&self) -> &Stream {
        &self.stream
    }

    fn transmit(&self, data: &[u8]) -> Result<()> {
        ensure!(
            self.owns_subscription(),
            "Bluetooth connection changed. Stop playback and scan again."
        );
        self.inbox.valid()?;
        ensure!(
            matches!(self.inbox.queue.try_recv(), Err(mpsc::TryRecvError::Empty)),
            "Unexpected pending Bluetooth notification"
        );
        let writer = DataWriter::new()?;
        writer.WriteBytes(data)?;
        ensure!(
            wait(|| {
                self.tx
                    .WriteValueWithOptionAsync(&writer.DetachBuffer()?, self.write_mode)
            })? == GattCommunicationStatus::Success,
            "Bluetooth command failed"
        );
        Ok(())
    }
    fn next_packet(&self) -> Result<Vec<u8>> {
        ensure!(self.owns_subscription(), "Bluetooth disconnected");
        let packet = self.inbox.read()?;
        ensure!(self.owns_subscription(), "Bluetooth disconnected");
        Ok(packet)
    }
}

impl Connection {
    fn owns_subscription(&self) -> bool {
        self.subscribed.get()
            && self.watch.current()
            && self
                .numbered
                .as_ref()
                .is_none_or(numbered::Subscription::current)
    }
    pub(super) fn subscribed(&self) -> Result<bool> {
        Ok(self.owns_subscription()
            && retained_notification(&self.subscribed, subscription_mode(&self.rx)?))
    }
    fn device(&self, family: Family) -> Result<BluetoothLEDevice> {
        ensure!(
            self.owns_subscription(),
            "Bluetooth connection changed. Stop playback and scan again."
        );
        self.inbox.valid()?;
        ensure!(self.family == family, "Bluetooth service changed");
        active(&self.service, family)
    }
    pub(super) fn product(&self, family: Family) -> Result<u16> {
        accessory_pid(&self.device(family)?, family)
    }

    fn connect(id: &HSTRING, family: Family) -> Result<Self> {
        let service = wait(|| GattDeviceService::FromIdAsync(id))?;
        let [_, out, input] = family.ids().map(GUID::from_u128);
        let device = single_service(&service, family)?;
        let mut pid = 0;
        if family != Family::Kitty {
            pid = accessory_pid(&device, family)?;
        }
        let tx = characteristic(&service, out)?;
        let write_mode = write_mode(family, tx.CharacteristicProperties()?)?;
        let rx = characteristic(&service, input)?;
        notifications(rx.CharacteristicProperties()?, subscription_mode(&rx)?)?;
        let (inbox, receive) = Inbox::channel(family, pid);
        let receive = Arc::new(receive);
        let wake = receive.clone();
        let watch = Watch::new(device, move || wake(None))?;
        let handle = rx.ValueChanged(&TypedEventHandler::<
            GattCharacteristic,
            GattValueChangedEventArgs,
        >::new(move |_, e| {
            receive(
                e.as_ref()
                    .and_then(|args| bytes(&args.CharacteristicValue().ok()?).ok()),
            );
            Ok(())
        }))?;
        let mut conn = Self {
            stream: Stream::default(),
            watch,
            id: id.clone(),
            family,
            service,
            tx,
            write_mode,
            rx,
            handle,
            inbox,
            subscribed: Cell::new(false),
            numbered: None,
            pid,
        };
        ensure!(
            wait(|| {
                conn.rx
                    .WriteClientCharacteristicConfigurationDescriptorAsync(Ccc::Notify)
            })? == GattCommunicationStatus::Success,
            "Bluetooth notifications unavailable"
        );
        conn.subscribed.set(true);
        ensure!(conn.watch.current(), "Bluetooth disconnected");
        if family == Family::Kitty {
            conn.pid = kitty_id(&conn)?;
        }
        Ok(conn)
    }
}
fn identity(pid: u16, id: &HSTRING) -> Unit {
    let path = id.to_string();
    if pid == crate::catalog::onboard::pod::PID
        && let Ok(container) = crate::catalog::devnode::interface_container(&path)
    {
        return Unit::paired(pid, &container);
    }
    Unit::paired(pid, path.as_bytes())
}

// A numbered editor subscribes on its own worker. Verify its live service,
// product and CCCD without registering for or writing any notifications.
fn numbered_device(id: &HSTRING, family: Family) -> Option<Result<(u16, BluetoothLEDevice)>> {
    let unit = DEVICES.with_borrow(|known| {
        known.entries.iter().find_map(|(unit, (path, _))| {
            (id == path && Family::of(unit.pid) == Some(family)).then_some(*unit)
        })
    })?;
    numbered::verified(unit, &id.to_string(), || {
        ensure!(identity(unit.pid, id) == unit, "Bluetooth product changed");
        let service = wait(|| GattDeviceService::FromIdAsync(id))?;
        let device = single_service(&service, family)?;
        if family != Family::Kitty {
            ensure!(
                accessory_pid(&device, family)? == unit.pid,
                "Bluetooth product changed"
            );
        }
        let rx = characteristic(&service, GUID::from_u128(family.ids()[2]))?;
        ensure!(
            subscription_mode(&rx)? == Ccc::Notify,
            "Bluetooth notifications unavailable"
        );
        Ok((unit.pid, device))
    })
}

fn identify(id: &HSTRING, family: Family) -> Result<(u16, BluetoothLEDevice)> {
    if let Some(entry) = numbered_device(id, family) {
        return entry;
    }
    let live = DEVICES.with_borrow(|known| {
        known
            .live
            .values()
            .filter_map(Weak::upgrade)
            .find(|io| &io.id == id)
    });
    let io = match live {
        Some(io) => {
            single_service(&io.service, family)?;
            io.recheck(family)?;
            io
        }
        None => Rc::new(Connection::connect(id, family)?),
    };
    Ok((io.pid, io.device(family)?))
}

fn disconnected(live: &mut BTreeMap<Unit, Weak<Connection>>, unit: Unit, id: &HSTRING) {
    // Never carry a subscription across a disconnect. A new subscriber
    // may own the same descriptor by the time the old editor is dropped.
    if let Some(io) = live.remove(&unit).and_then(|weak| weak.upgrade()) {
        io.subscribed.set(false);
    }
    numbered::disconnected(unit, &id.to_string());
}

pub fn scan_for(target: Option<u16>) -> Result<()> {
    let _limit = deadline::operation();
    DEVICES.with_borrow_mut(|known| -> Result<()> {
        if known.runtime.is_none() {
            known.runtime = Some(Runtime::enter()?);
        }
        Ok(())
    })?;
    let mut entries = BTreeMap::new();

    let mut last_error = None;
    let deadline = Instant::now() + Duration::from_secs(15);
    for family in [Family::Kitty, Family::Rz30, Family::Pod] {
        if target.is_some_and(|id| Family::of(id) != Some(family)) {
            continue;
        }
        let selector =
            GattDeviceService::GetDeviceSelectorFromUuid(GUID::from_u128(family.ids()[0]))?;
        let services = wait(|| DeviceInformation::FindAllAsyncAqsFilter(&selector))?;
        let size = services.Size()?;
        ensure!(
            size <= 32,
            "Too many Bluetooth devices. Connect one at a time."
        );
        for i in 0..size {
            ensure!(
                Instant::now() < deadline,
                "Bluetooth scan took too long. Scan again."
            );
            let item = services.GetAt(i)?;
            if !item.IsEnabled()? {
                continue;
            }
            let id = item.Id()?;
            if units::selected().is_some_and(|u| identity(u.pid, &id) != u) {
                continue;
            }
            let _access = service::Service::path(&id.to_string()).enter()?;
            match identify(&id, family) {
                Ok((pid, device)) => {
                    if target.is_some_and(|id| id != pid) {
                        continue;
                    }
                    ensure!(
                        entries.insert(identity(pid, &id), (id, device)).is_none(),
                        "Ambiguous Bluetooth service"
                    );
                }
                Err(e) => last_error = Some(e),
            }
        }
    }
    deadline::check()?;
    let empty = entries.is_empty();
    DEVICES.with_borrow_mut(|known| {
        let Devices {
            entries: before,
            live,
            ..
        } = &mut *known;
        for (&unit, (id, _)) in before.iter() {
            if entries.get(&unit).is_none_or(|(next, _)| next != id) {
                disconnected(live, unit, id);
            }
        }
        *before = entries;
    });
    if empty {
        if let Some(e) = last_error {
            return Err(e.context("No supported paired device responded"));
        }
        bail!("No supported paired Bluetooth device found. Connect it in Windows and scan again");
    }
    Ok(())
}

pub(super) fn current(io: &Rc<Connection>) -> Result<()> {
    DEVICES.with_borrow(|known| {
        let unit = unique(io.pid, known.entries.keys())?;
        ensure!(
            known.entries[&unit].0 == io.id
                && known
                    .live
                    .get(&unit)
                    .is_some_and(|live| live.ptr_eq(&Rc::downgrade(io))),
            "Bluetooth connection changed. Stop playback and scan again."
        );
        io.device(io.family)?;
        Ok(())
    })
}

pub(super) fn shared(pid: u16) -> Result<Shared> {
    let _limit = deadline::operation();
    let family = Family::of(pid).context("Unknown Bluetooth device")?;
    let (unit, id, live) = DEVICES.with_borrow_mut(|d| -> Result<_> {
        d.live.retain(|_, conn| conn.strong_count() > 0);
        let unit = unique(pid, d.entries.keys())?;
        Ok((
            unit,
            d.entries[&unit].0.clone(),
            d.live.get(&unit).and_then(Weak::upgrade),
        ))
    })?;
    let access = service::Service::path(&id.to_string()).enter()?;
    if let Some(io) = live {
        ensure!(
            io.pid == pid && io.id == id,
            "Bluetooth connection changed. Stop playback and scan again."
        );
        io.device(family)?;
        return Ok((io, access));
    }
    let mut io = Connection::connect(&id, family)?;
    ensure!(io.pid == pid, "Bluetooth product changed");
    io.stream.bind(unit)?;
    let lifetime = io.watch.lifetime();
    io.numbered =
        numbered::Subscription::new(unit, &id.to_string(), move || lifetime.current(true));
    let io = Rc::new(io);
    DEVICES.with_borrow_mut(|d| {
        d.live.insert(unit, Rc::downgrade(&io));
    });
    Ok((io, access))
}

impl Connection {
    pub(super) fn pod_identity(&self, _input: pod::InputId) -> Result<pod::InputId> {
        Ok(pod::InputId::Container(
            crate::catalog::devnode::interface_container(&self.service.DeviceId()?.to_string())?,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_new_async_operation_starts_after_the_budget_is_spent() {
        let _expired = deadline::until(Instant::now());
        assert!(wait::<u32>(|| panic!("would dispatch")).is_err());
    }

    #[test]
    fn require_a_notifiable_characteristic_and_a_free_subscription() {
        let notify = GattCharacteristicProperties::Notify;
        assert!(notifications(notify, Ccc::None).is_ok());
        assert!(notifications(notify, Ccc::Notify).is_err());
        assert!(notifications(notify, Ccc::Indicate).is_err());
        assert!(notifications(GattCharacteristicProperties::Read, Ccc::None).is_err());
    }

    #[test]
    fn a_lost_descriptor_cannot_reauthorize_an_old_editor() {
        for missing in [Ccc::None, Ccc::Indicate] {
            let subscribed = Cell::new(true);
            assert!(retained_notification(&subscribed, Ccc::Notify));
            assert!(!retained_notification(&subscribed, missing));
            assert!(!retained_notification(&subscribed, Ccc::Notify));
        }
    }

    #[test]
    fn losing_the_notification_stream_wakes_a_waiting_reader() {
        let (inbox, lost) = Inbox::channel(Family::Rz30, 0xe9);
        lost(None);
        assert!(inbox.queue.try_recv().unwrap().is_empty());
        assert!(inbox.valid().is_err());
    }

    #[test]
    fn an_incomplete_or_overflowed_stream_stays_invalid() {
        let (inbox, receive) = Inbox::channel(Family::Rz30, 0xe9);
        receive(Some(vec![1, 0, 0, 0, 0, 0, 0, 3]));
        receive(Some(vec![1]));
        assert_eq!(inbox.read().unwrap(), [1]);
        receive(None);
        receive(Some(vec![2]));
        assert!(inbox.read().is_err());
        assert!(inbox.valid().is_err());

        let (inbox, receive) = Inbox::channel(Family::Rz30, 0xe9);
        for _ in 0..16 {
            receive(Some(vec![9]));
        }
        assert!(inbox.valid().is_ok());
        receive(Some(vec![10]));
        assert!(inbox.read().is_err());
        assert!(inbox.valid().is_err());

        let (inbox, receive) = Inbox::channel(Family::Kitty, 0);
        for _ in 0..17 {
            receive(Some(vec![65, 2, 1, 8]));
        }
        receive(Some(vec![65, 1, 1, 9]));
        assert_eq!(inbox.read().unwrap(), [65, 1, 1, 9]);
    }
}
