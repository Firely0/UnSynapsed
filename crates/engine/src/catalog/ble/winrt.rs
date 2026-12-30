use super::*;
use crate::catalog::winrt::{Runtime, wait};
use std::{
    cell::RefCell,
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
    core::{GUID, HSTRING},
};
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
        known.entries.retain(|_, (_, dev)| {
            dev.ConnectionStatus()
                .is_ok_and(|s| s == BluetoothConnectionStatus::Connected)
        });
        known.entries.keys().copied().collect()
    })
}

fn characteristic(service: &GattDeviceService, id: GUID) -> Result<GattCharacteristic> {
    let result = wait(service.GetCharacteristicsForUuidAsync(id)?)?;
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
    let services = wait(
        device
            .GetGattServicesForUuidAsync(GUID::from_u128(0x0000180a_0000_1000_8000_00805f9b34fb))?,
    )?;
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
    let reply = wait(id.ReadValueWithCacheModeAsync(BluetoothCacheMode::Uncached)?)?;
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
    let result = wait(device.GetGattServicesForUuidAsync(service.Uuid()?)?)?;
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
            .recv_timeout(Duration::from_millis(1500))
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
    id: HSTRING,
    family: Family,
    pub(super) service: GattDeviceService,
    tx: GattCharacteristic,
    write_mode: GattWriteOption,
    rx: GattCharacteristic,
    handle: i64,
    inbox: Inbox,
    subscribed: bool,
    pub(super) pid: u16,
}
impl Drop for Connection {
    fn drop(&mut self) {
        let _ = self.rx.RemoveValueChanged(self.handle);
        if self.subscribed
            && let Ok(op) = self
                .rx
                .WriteClientCharacteristicConfigurationDescriptorAsync(Ccc::None)
        {
            let _ = wait(op);
        }
        let _ = self.service.Close();
    }
}
impl Channel for Connection {
    fn send(&self, data: &[u8]) -> Result<()> {
        self.inbox.valid()?;
        ensure!(
            matches!(self.inbox.queue.try_recv(), Err(mpsc::TryRecvError::Empty)),
            "Unexpected pending Bluetooth notification"
        );
        let writer = DataWriter::new()?;
        writer.WriteBytes(data)?;
        ensure!(
            wait(
                self.tx
                    .WriteValueWithOptionAsync(&writer.DetachBuffer()?, self.write_mode)?
            )? == GattCommunicationStatus::Success,
            "Bluetooth command failed"
        );
        Ok(())
    }
    fn receive(&self) -> Result<Vec<u8>> {
        self.inbox.read()
    }
}

impl Connection {
    fn device(&self, family: Family) -> Result<BluetoothLEDevice> {
        self.inbox.valid()?;
        ensure!(self.family == family, "Bluetooth service changed");
        active(&self.service, family)
    }
    pub(super) fn product(&self, family: Family) -> Result<u16> {
        accessory_pid(&self.device(family)?, family)
    }

    fn connect(id: &HSTRING, family: Family) -> Result<Self> {
        let service = wait(GattDeviceService::FromIdAsync(id)?)?;
        let [_, out, input] = family.ids().map(GUID::from_u128);
        let device = single_service(&service, family)?;
        let mut pid = 0;
        if family != Family::Kitty {
            pid = accessory_pid(&device, family)?;
        }
        let tx = characteristic(&service, out)?;
        let write_mode = write_mode(family, tx.CharacteristicProperties()?)?;
        let rx = characteristic(&service, input)?;
        let state = wait(rx.ReadClientCharacteristicConfigurationDescriptorAsync()?)?;
        ensure!(
            state.Status()? == GattCommunicationStatus::Success,
            "Cannot check Bluetooth notifications"
        );
        notifications(
            rx.CharacteristicProperties()?,
            state.ClientCharacteristicConfigurationDescriptor()?,
        )?;
        let (inbox, receive) = Inbox::channel(family, pid);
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
            id: id.clone(),
            family,
            service,
            tx,
            write_mode,
            rx,
            handle,
            inbox,
            subscribed: false,
            pid,
        };
        ensure!(
            wait(
                conn.rx
                    .WriteClientCharacteristicConfigurationDescriptorAsync(Ccc::Notify)?
            )? == GattCommunicationStatus::Success,
            "Bluetooth notifications unavailable"
        );
        conn.subscribed = true;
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

fn identify(id: &HSTRING, family: Family) -> Result<(u16, BluetoothLEDevice)> {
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
            let pid = if family == Family::Kitty {
                io.device(family)?;
                kitty_id(io.as_ref())?
            } else {
                io.product(family)?
            };
            ensure!(pid == io.pid, "Bluetooth product changed");
            io
        }
        None => Rc::new(Connection::connect(id, family)?),
    };
    Ok((io.pid, io.device(family)?))
}

pub fn scan_for(target: Option<u16>) -> Result<()> {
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
        let services = wait(DeviceInformation::FindAllAsyncAqsFilter(&selector)?)?;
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
    let empty = entries.is_empty();
    DEVICES.with_borrow_mut(|known| known.entries = entries);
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

pub(super) fn shared(pid: u16) -> Result<Rc<Connection>> {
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
    if let Some(io) = live {
        ensure!(
            io.pid == pid && io.id == id,
            "Bluetooth connection changed. Stop playback and scan again."
        );
        io.device(family)?;
        return Ok(io);
    }
    let io = Rc::new(Connection::connect(&id, family)?);
    ensure!(io.pid == pid, "Bluetooth product changed");
    DEVICES.with_borrow_mut(|d| {
        d.live.insert(unit, Rc::downgrade(&io));
    });
    Ok(io)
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
    fn require_a_notifiable_characteristic_and_a_free_subscription() {
        let notify = GattCharacteristicProperties::Notify;
        assert!(notifications(notify, Ccc::None).is_ok());
        assert!(notifications(notify, Ccc::Notify).is_err());
        assert!(notifications(notify, Ccc::Indicate).is_err());
        assert!(notifications(GattCharacteristicProperties::Read, Ccc::None).is_err());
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
