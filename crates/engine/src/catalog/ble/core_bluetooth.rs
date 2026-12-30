//! Core Bluetooth client, independent of the main window's run loop. UI
//! scans only query peripherals already connected at the system level.
//! Each connection owns a central with one peripheral, so a late callback
//! cannot enter another accessory's notification stream.
use super::{
    paired::{INFO, PNP, uuid},
    *,
};
use dispatch2::{DispatchQueue, DispatchQueueAttr};
use objc2::{
    AnyThread, DefinedClass, define_class, msg_send,
    rc::{Retained, autoreleasepool},
    runtime::ProtocolObject,
};
use objc2_core_bluetooth::{
    CBCentralManager, CBCentralManagerDelegate, CBCharacteristic,
    CBCharacteristicProperties as Props, CBCharacteristicWriteType as Write, CBManagerState,
    CBPeripheral, CBPeripheralDelegate, CBPeripheralState, CBService, CBUUID,
};
use objc2_foundation::{NSArray, NSData, NSError, NSObject, NSObjectProtocol, NSString};
use std::{
    cell::RefCell,
    collections::VecDeque,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, SyncSender},
    },
    time::{Duration, Instant},
};

#[path = "core_bluetooth/events.rs"]
mod events;
use events::{Delegate, Event};

fn ids(values: &[u128]) -> Retained<NSArray<CBUUID>> {
    let ids: Vec<_> = values
        .iter()
        .map(|&v| {
            // SAFETY: uuid() always returns a canonical, full-length UUID.
            unsafe { CBUUID::UUIDWithString(&NSString::from_str(&uuid(v))) }
        })
        .collect();
    NSArray::from_retained_slice(&ids)
}

const SERIAL: u128 = 0x00002a25_0000_1000_8000_00805f9b34fb;
fn expected(id: u128) -> String {
    // CB may return a 16-bit SIG UUID for a standard 128-bit service.
    if matches!(
        id,
        INFO | PNP | SERIAL | 0x0000fd65_0000_1000_8000_00805f9b34fb
    ) {
        format!("{:04x}", id >> 96)
    } else {
        uuid(id)
    }
}
fn identifier(id: &CBUUID) -> String {
    // SAFETY: UUIDString is an immutable NSString owned by Core Bluetooth.
    let s = unsafe { id.UUIDString().to_string() }.to_ascii_lowercase();
    if let Some(sig) = s
        .strip_prefix("0000")
        .and_then(|s| s.strip_suffix("-0000-1000-8000-00805f9b34fb"))
    {
        return sig.to_owned();
    }
    s
}

struct Central {
    manager: Retained<CBCentralManager>,
    delegate: Retained<Delegate>,
    events: Receiver<Event>,
}
impl Central {
    fn new(family: Option<Family>) -> Result<Self> {
        let (delegate, events) = Delegate::new_listener(family);
        let queue = DispatchQueue::new("UnSynapsed.ble", DispatchQueueAttr::SERIAL);
        // SAFETY: CBCentralManager retains its queue. We retain the delegate
        // through cancellation and transfer only owned event data between threads.
        let manager = unsafe {
            CBCentralManager::initWithDelegate_queue(
                CBCentralManager::alloc(),
                Some(ProtocolObject::from_ref(&*delegate)),
                Some(&queue),
            )
        };
        let central = Self {
            manager,
            delegate,
            events,
        };
        central.expect(Event::Ready)?;
        Ok(central)
    }
    fn next(&self) -> Result<Event> {
        self.next_within(Duration::from_secs(3))
    }
    fn next_within(&self, timeout: Duration) -> Result<Event> {
        self.delegate.valid()?;
        let event = self
            .events
            .recv_timeout(deadline::remaining(timeout)?)
            .context("No Core Bluetooth reply")?;
        self.delegate.valid()?;
        if let Event::Failure(message) = event {
            bail!("{message}")
        }
        Ok(event)
    }
    fn expect(&self, expected: Event) -> Result<()> {
        ensure!(
            self.next()? == expected,
            "Unexpected Core Bluetooth event. Scan again."
        );
        Ok(())
    }
    fn devices(&self, family: Family) -> Vec<(String, Retained<CBPeripheral>)> {
        // SAFETY: This central is initialized and the query has a nonempty
        // array of service UUIDs. Returned peers are retained by the caller.
        unsafe {
            if self.manager.state() != CBManagerState::PoweredOn {
                return Vec::new();
            }
            self.manager
                .retrieveConnectedPeripheralsWithServices(&ids(&[family.ids()[0]]))
                .iter()
                .map(|p| (p.identifier().UUIDString().to_string(), p))
                .collect()
        }
    }
}
impl Drop for Central {
    fn drop(&mut self) {
        // SAFETY: the central and its callback receiver both remain live.
        unsafe { self.manager.setDelegate(None) };
    }
}

pub(super) struct Target {
    pub(super) family: Family,
    pub(super) key: String,
    central: Rc<Central>,
}
impl Target {
    pub(super) fn numbered(&self, unit: Unit) -> Option<Result<()>> {
        // The owner has a dedicated central. Check the system's connected
        // peripheral list and its original delegate lifetime without opening
        // a second peer or altering its notifications. This can retain only
        // an existing dashboard entry, never authorize settings.
        numbered::verified(unit, &self.key, || {
            ensure!(self.active(), "Bluetooth disconnected");
            Ok(())
        })
    }

    pub(super) fn active(&self) -> bool {
        autoreleasepool(|_| {
            self.central
                .devices(self.family)
                .iter()
                .any(|(s, _)| *s == self.key)
        })
    }
}
pub(super) fn candidates(wanted: Option<Family>) -> Result<Vec<Target>> {
    autoreleasepool(|_| {
        let central = Rc::new(Central::new(None)?);
        let mut targets = Vec::new();
        for family in [Family::Kitty, Family::Pod, Family::Rz30] {
            if wanted.is_some_and(|v| v != family) {
                continue;
            }
            for (key, _) in central.devices(family) {
                targets.push(Target {
                    key,
                    family,
                    central: central.clone(),
                });
            }
        }
        Ok(targets)
    })
}
struct Peer {
    central: Central,
    device: Retained<CBPeripheral>,
}
impl Drop for Peer {
    fn drop(&mut self) {
        // SAFETY: cancel only this app's connection. Unpairing and system HID
        // services are outside the lifetime of this dedicated central.
        unsafe {
            self.device.setDelegate(None);
            self.central
                .manager
                .cancelPeripheralConnection(&self.device);
        }
    }
}
impl Peer {
    fn open(target: &Target) -> Result<Self> {
        let central = Central::new(Some(target.family))?;
        let device = central
            .devices(target.family)
            .into_iter()
            .find(|(id, _)| *id == target.key)
            .context("Bluetooth device disconnected. Connect it in System Settings.")?
            .1;
        let peer = Self { central, device };
        // SAFETY: Device came from this central and stays retained throughout
        // discovery. The dedicated serial queue never blocks on this worker.
        unsafe {
            peer.central
                .manager
                .connectPeripheral_options(&peer.device, None);
            peer.central.expect(Event::Connected)?;
            peer.device
                .setDelegate(Some(ProtocolObject::from_ref(&*peer.central.delegate)));
            let service = target.family.ids()[0];
            let list = if target.family == Family::Kitty {
                ids(&[service])
            } else {
                ids(&[service, INFO])
            };
            peer.device.discoverServices(Some(&list));
        }
        peer.central.expect(Event::Services)?;
        Ok(peer)
    }
    fn discover(&self, id: u128, wanted: &[u128]) -> Result<Vec<Retained<CBCharacteristic>>> {
        // SAFETY: Only use services and characteristics returned for the
        // retained device, sequentially, after their completion callbacks.
        unsafe {
            let services = self
                .device
                .services()
                .context("Missing Bluetooth services")?;
            let key = expected(id);
            let mut matches = services.iter().filter(|s| identifier(&s.UUID()) == key);
            let service = matches.next().context("Bluetooth service unavailable")?;
            ensure!(matches.next().is_none(), "Ambiguous Bluetooth service");
            self.device
                .discoverCharacteristics_forService(Some(&ids(wanted)), &service);
            self.central.expect(Event::Discovered(key))?;
            let values = service
                .characteristics()
                .context("Missing Bluetooth characteristics")?;
            wanted
                .iter()
                .map(|&id| {
                    let key = expected(id);
                    let mut entries = values.iter().filter(|c| identifier(&c.UUID()) == key);
                    let c = entries.next().context("Missing Bluetooth characteristic")?;
                    ensure!(
                        entries.next().is_none(),
                        "Ambiguous Bluetooth characteristic"
                    );
                    Ok(c)
                })
                .collect()
        }
    }
    fn pnp(&self, id: &CBCharacteristic, family: Family) -> Result<u16> {
        // SAFETY: ID is the Device Information characteristic on this peer.
        unsafe { self.device.readValueForCharacteristic(id) }
        let Event::Data(key, data) = self.central.next()? else {
            bail!("Missing Bluetooth PnP ID")
        };
        ensure!(
            key == expected(PNP),
            "Wrong Bluetooth identity characteristic"
        );
        parse_pnp(&data, family)
    }
}
pub(super) struct Connection {
    stream: Stream,
    numbered: Option<numbered::Subscription>,
    pub(super) pid: u16,
    peer: Peer,
    tx: Retained<CBCharacteristic>,
    rx: Retained<CBCharacteristic>,
    pnp: Option<Retained<CBCharacteristic>>,
    command: bool,
    family: Family,
    early: RefCell<VecDeque<Vec<u8>>>,
}
// The Naga V3 Pro emits a status and sometimes a second notification
// immediately after subscription. Neither can answer a command yet.
fn settle_naga(events: &Receiver<Event>, input: &str) -> Result<()> {
    for _ in 0..3 {
        match events.recv_timeout(deadline::remaining(Duration::from_millis(120))?) {
            Err(mpsc::RecvTimeoutError::Timeout) => return Ok(()),
            Ok(Event::Data(key, _)) if key == input => continue,
            Ok(Event::Failure(message)) => bail!("{message}"),
            _ => bail!("Unexpected Core Bluetooth event. Scan again."),
        }
    }
    bail!("Unexpected pending Bluetooth notification")
}

impl Connection {
    pub(super) fn connect(target: &Target) -> Result<Self> {
        autoreleasepool(|_| {
            let family = target.family;
            let peer = Peer::open(target)?;
            let [service, out, input] = family.ids();
            let [tx, rx]: [_; 2] = peer
                .discover(service, &[out, input])?
                .try_into()
                .map_err(|_| anyhow::anyhow!("Missing Bluetooth commands"))?;
            let (pid, pnp) = if family == Family::Kitty {
                (0, None)
            } else {
                let id = peer
                    .discover(INFO, &[PNP])?
                    .pop()
                    .context("Missing PnP ID")?;
                (peer.pnp(&id, family)?, Some(id))
            };
            // SAFETY: tx and rx were discovered on this peer. We own this
            // central's subscription and never alter an existing subscriber.
            let command = unsafe {
                let modes = tx.properties();
                let mode = family.command(
                    modes.contains(Props::Write),
                    modes.contains(Props::WriteWithoutResponse),
                )?;
                ensure!(
                    rx.properties().contains(Props::Notify) && !rx.isNotifying(),
                    "Bluetooth notifications unavailable"
                );
                peer.central.delegate.subscribing(pid);
                deadline::check()?;
                peer.device.setNotifyValue_forCharacteristic(true, &rx);
                peer.central.expect(Event::Subscribed(expected(input)))?;
                ensure!(
                    rx.isNotifying(),
                    "Could not subscribe to Bluetooth notifications"
                );
                mode
            };
            let mut io = Self {
                stream: Stream::default(),
                numbered: None,
                peer,
                tx,
                rx,
                command,
                pid,
                pnp,
                family,
                early: RefCell::default(),
            };
            if pid == 0x00e9 {
                settle_naga(&io.peer.central.events, &expected(input))?;
            }
            if family == Family::Kitty {
                io.pid = kitty_id(&io)?
            }
            Ok(io)
        })
    }
    pub(super) fn register(&mut self, unit: Unit, path: &str) -> Result<()> {
        ensure!(self.subscribed()?, "Bluetooth notifications unavailable");
        let lifetime = self.peer.central.delegate.lifetime().clone();
        self.numbered = numbered::Subscription::new(unit, path, move || lifetime.current(true));
        Ok(())
    }
    pub(super) fn unbroken(&self) -> bool {
        self.subscribed().unwrap_or(false)
    }
    pub(super) fn subscribed(&self) -> Result<bool> {
        self.peer.central.delegate.valid()?;
        // SAFETY: This connection retains its own peer and notification
        // characteristic. Reading their state does not change the delegate.
        let active = autoreleasepool(|_| unsafe {
            self.peer.device.state() == CBPeripheralState::Connected && self.rx.isNotifying()
        });
        Ok(self.peer.central.delegate.lifetime().current(active)
            && self
                .numbered
                .as_ref()
                .is_none_or(numbered::Subscription::current))
    }
    pub(super) fn product(&self, family: Family) -> Result<u16> {
        ensure!(family == self.family, "Bluetooth service changed");
        autoreleasepool(|_| {
            self.peer.pnp(
                self.pnp.as_ref().context("Missing accessory identity")?,
                family,
            )
        })
    }
    fn data(&self, key: String, data: Vec<u8>) -> Result<Vec<u8>> {
        ensure!(
            key == expected(self.family.ids()[2]),
            "Unexpected notification source"
        );
        Ok(data)
    }
}
#[cfg(test)]
#[test]
fn naga_setup_only_consumes_startup_notifications() {
    let (tx, rx) = mpsc::channel();
    tx.send(Event::Data("input".into(), vec![1, 0, 0, 0, 0, 0, 0, 1]))
        .unwrap();
    {
        let _expired = deadline::until(Instant::now());
        assert!(settle_naga(&rx, "input").is_err());
    }
    tx.send(Event::Data("input".into(), vec![5])).unwrap();
    settle_naga(&rx, "input").unwrap();
    tx.send(Event::Data("other".into(), vec![5])).unwrap();
    assert!(settle_naga(&rx, "input").is_err());
    for _ in 0..3 {
        tx.send(Event::Data("input".into(), vec![5])).unwrap();
    }
    assert!(settle_naga(&rx, "input").is_err());
    tx.send(Event::Failure("disconnected")).unwrap();
    assert_eq!(
        settle_naga(&rx, "input").unwrap_err().to_string(),
        "disconnected"
    );
}

// Core Bluetooth can deliver notifications before didWriteValueFor.
// Keep the whole response in order but release nothing until the write
// completes on this characteristic. The largest rzDevice30 reply has a
// header and up to 63 bytes in 20-byte notifications. The transaction and
// body lengths are still checked by each accessory protocol.
fn until_written(
    family: Family,
    mut next: impl FnMut() -> Result<Event>,
) -> Result<VecDeque<Vec<u8>>> {
    let [_, tx, rx] = family.ids().map(expected);
    let limit = if family == Family::Rz30 { 5 } else { 1 };
    let mut early = VecDeque::new();
    loop {
        match next()? {
            Event::Written(key) if key == tx => return Ok(early),
            Event::Data(key, data) => {
                ensure!(key == rx, "Unexpected notification source");
                ensure!(early.len() < limit, "Too many Bluetooth notifications");
                early.push_back(data);
            }
            _ => bail!("Bluetooth command not acknowledged"),
        }
    }
}

#[cfg(test)]
#[test]
fn early_notifications_wait_for_the_matching_write_and_keep_their_order() -> Result<()> {
    let family = Family::Rz30;
    let [_, tx, rx] = family.ids().map(expected);
    let parts = [vec![0, 36, 0, 0, 0, 0, 0, 2], vec![1; 20], vec![2; 16]];
    for prefix in 0..=parts.len() {
        let mut events: VecDeque<_> = parts
            .iter()
            .map(|p| Event::Data(rx.clone(), p.clone()))
            .collect();
        events.insert(prefix, Event::Written(tx.clone()));
        let buffered = until_written(family, || events.pop_front().context("Missing ack"))?;
        assert_eq!(buffered, &parts[..prefix]);
        assert_eq!(events.len(), parts.len() - prefix);
    }
    Ok(())
}

#[cfg(test)]
#[test]
fn incomplete_oversized_or_unrelated_notifications_do_not_complete_a_write() {
    for family in [Family::Rz30, Family::Pod, Family::Kitty] {
        let [_, tx, rx] = family.ids().map(expected);
        let data = || Event::Data(rx.clone(), vec![1]);
        let early = if family == Family::Rz30 { 5 } else { 1 };
        let mut overflow: Vec<_> = (0..=early).map(|_| data()).collect();
        overflow.push(Event::Written(tx.clone()));
        for scenario in [
            vec![data()],
            vec![data(), Event::Written(rx.clone())],
            vec![Event::Data(tx.clone(), vec![1]), Event::Written(tx.clone())],
            vec![data(), Event::Connected],
            overflow,
        ] {
            let mut events = scenario.into_iter();
            assert!(until_written(family, || events.next().context("Missing ack")).is_err());
        }
    }
}

impl Channel for Connection {
    fn stream(&self) -> &Stream {
        &self.stream
    }

    fn transmit(&self, data: &[u8]) -> Result<()> {
        ensure!(self.subscribed()?, "Bluetooth accessory disconnected");
        ensure!(
            self.early.borrow().is_empty()
                && matches!(
                    self.peer.central.events.try_recv(),
                    Err(mpsc::TryRecvError::Empty)
                ),
            "Unexpected pending Bluetooth notification"
        );
        autoreleasepool(|_| {
            let device = &self.peer.device;
            let kind = if self.command {
                Write::WithoutResponse
            } else {
                Write::WithResponse
            };
            // SAFETY: The worker serializes every operation, checks the Core
            // Bluetooth write limit, and retains the peer and characteristics.
            unsafe {
                ensure!(
                    device.state() == CBPeripheralState::Connected && self.rx.isNotifying(),
                    "Bluetooth accessory disconnected"
                );
                ensure!(
                    !data.is_empty() && data.len() <= device.maximumWriteValueLengthForType(kind),
                    "Bluetooth command too large"
                );
                ensure!(
                    !self.command || device.canSendWriteWithoutResponse(),
                    "Bluetooth accessory is busy"
                );
                deadline::check()?;
                device.writeValue_forCharacteristic_type(&NSData::with_bytes(data), &self.tx, kind);
            }
            if !self.command {
                let start = Instant::now();
                let reply = until_written(self.family, || {
                    let timeout = Duration::from_secs(3).saturating_sub(start.elapsed());
                    self.peer.central.next_within(timeout)
                })?;
                self.early.replace(reply);
            }
            Ok(())
        })
    }
    fn next_packet(&self) -> Result<Vec<u8>> {
        ensure!(self.subscribed()?, "Bluetooth accessory disconnected");
        if let Some(data) = self.early.borrow_mut().pop_front() {
            return Ok(data);
        }
        let Event::Data(key, data) = self.peer.central.next()? else {
            bail!("Missing Bluetooth response")
        };
        ensure!(self.subscribed()?, "Bluetooth accessory disconnected");
        self.data(key, data)
    }
}

impl Connection {
    pub(super) fn pod_identity(&self, input: pod::InputId) -> Result<pod::InputId> {
        autoreleasepool(|_| match input {
            pod::InputId::Container(_) => {
                // SAFETY: identifier belongs to the retained, connected peer.
                let id = unsafe { self.peer.device.identifier().UUIDString().to_string() };
                pod::InputId::serial(&id)
            }
            pod::InputId::Serial(_) => {
                let id = self
                    .peer
                    .discover(INFO, &[SERIAL, PNP])?
                    .into_iter()
                    .next()
                    .context("The Pod does not expose a Bluetooth serial number")?;
                // SAFETY: read only the SIG serial characteristic discovered
                // on this peer, and require an exact match with the HID serial.
                unsafe { self.peer.device.readValueForCharacteristic(&id) }
                let Event::Data(key, data) = self.peer.central.next()? else {
                    bail!("Missing Pod serial")
                };
                ensure!(key == expected(SERIAL), "Unexpected device information");
                pod::InputId::serial(std::str::from_utf8(&data)?.trim_end_matches('\0'))
            }
            #[cfg(test)]
            pod::InputId::Address(_) => bail!("No direct Bluetooth addresses on macOS"),
        })
    }
}
