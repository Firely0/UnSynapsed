//! BlueZ GATT for already paired peripherals. AcquireNotify gives this
//! worker a bounded packet stream and releases it when the channel closes.
//! We never start discovery, pair a device, or claim the system HID driver.
use super::{
    paired::{INFO, PNP, uuid},
    *,
};
use std::{
    collections::HashMap,
    os::{
        fd::{AsRawFd, OwnedFd},
        unix::net::UnixDatagram,
    },
    time::{Duration, Instant},
};
use zbus::{
    Connection as Bus, OwnedObjectPath as Path, OwnedVariant, Proxy, Variant, fdo::ManagedObjects,
};

const BLUEZ: &str = "org.bluez";
const DEVICE: &str = "org.bluez.Device1";
const SERVICE: &str = "org.bluez.GattService1";
const CHARACTERISTIC: &str = "org.bluez.GattCharacteristic1";
#[path = "bluez/input.rs"]
mod input;
pub(crate) use input::InputPeer;
type Props = HashMap<String, OwnedVariant>;
pub(super) struct Tree(ManagedObjects);
fn flag(p: &Props, name: &str) -> bool {
    p.get(name).and_then(|v| bool::try_from(v).ok()) == Some(true)
}
fn field<'a>(p: &'a Props, name: &str) -> Option<&'a str> {
    p.get(name).and_then(|v| <&str>::try_from(v).ok())
}
fn parent(p: &Props, name: &str) -> Option<Path> {
    p.get(name)?.try_clone().ok()?.try_into().ok()
}
fn usable(p: &Props) -> bool {
    flag(p, "Paired") && flag(p, "Connected") && flag(p, "ServicesResolved") && !flag(p, "Blocked")
}

impl Tree {
    fn read(bus: &Bus) -> Result<Self> {
        deadline::check()?;
        zbus::block_on(async {
            let manager = Proxy::new(bus, BLUEZ, "/", "org.freedesktop.DBus.ObjectManager").await?;
            Ok(Self(manager.call("GetManagedObjects", &()).await?))
        })
    }
    fn objects<'a>(&'a self, kind: &'static str) -> impl Iterator<Item = (&'a Path, &'a Props)> {
        self.0.iter().filter_map(move |(path, interfaces)| {
            let props = interfaces.iter().find(|(k, _)| k.as_str() == kind)?.1;
            Some((path, props))
        })
    }
    fn routes(&self, wanted: Option<Family>) -> Vec<(Family, Path)> {
        let mut out = Vec::new();
        for family in [Family::Kitty, Family::Pod, Family::Rz30] {
            if wanted.is_some_and(|w| w != family) {
                continue;
            }
            let wanted_id = uuid(family.ids()[0]);
            for (device, props) in self.objects(DEVICE) {
                if usable(props)
                    && self.objects(SERVICE).any(|(_, service)| {
                        parent(service, "Device").as_ref() == Some(device)
                            && field(service, "UUID")
                                .is_some_and(|s| s.eq_ignore_ascii_case(&wanted_id))
                    })
                {
                    out.push((family, device.clone()))
                }
            }
        }
        out
    }

    pub(super) fn active(&self, key: &Path, family: Family) -> bool {
        self.objects(DEVICE)
            .any(|(device, props)| device == key && usable(props))
            && self.child(key, SERVICE, family.ids()[0]).is_ok()
    }
    fn child<'a>(
        &'a self,
        path: &Path,
        kind: &'static str,
        id: u128,
    ) -> Result<(&'a Path, &'a Props)> {
        let key = if kind == SERVICE { "Device" } else { "Service" };
        let expected = uuid(id);
        let mut items = self.objects(kind).filter(|(_, p)| {
            parent(p, key).as_ref() == Some(path)
                && field(p, "UUID").is_some_and(|s| s.eq_ignore_ascii_case(&expected))
        });
        let item = items
            .next()
            .context("Required Bluetooth service or characteristic not found")?;
        ensure!(
            items.next().is_none(),
            "Ambiguous Bluetooth service or characteristic"
        );
        Ok(item)
    }

    fn acquired(&self, key: &Path, family: Family) -> Result<bool> {
        let [service, _, rx] = family.ids();
        let (path, _) = self.child(key, SERVICE, service)?;
        let (_, props) = self.child(path, CHARACTERISTIC, rx)?;
        Ok(flag(props, "NotifyAcquired"))
    }
}

pub(super) struct Target {
    pub(super) family: Family,
    pub(super) key: Path,
    bus: Bus,
}
impl Target {
    // Known peers share one BlueZ bus. Keep one property read for a lone
    // device and one bounded object query for all peers on the dashboard.
    pub(super) fn presence(&self, multiple: bool) -> Result<impl Fn(&Self) -> bool + use<>> {
        let tree = multiple.then(|| Tree::read(&self.bus)).transpose()?;
        let single = !multiple && self.status()?;
        Ok(move |target: &Self| {
            tree.as_ref()
                .map_or(single, |t| t.active(&target.key, target.family))
        })
    }

    // Another editor may have acquired this exact notification stream.
    // Inspect the current peer without consuming any of its packets.
    pub(super) fn numbered(&self, unit: Unit) -> Option<Result<()>> {
        numbered::verified(unit, self.key.as_str(), || {
            let tree = Tree::read(&self.bus)?;
            ensure!(
                tree.acquired(&self.key, self.family)?,
                "Bluetooth notifications unavailable"
            );
            if self.family != Family::Kitty {
                let (info, _) = tree.child(&self.key, SERVICE, INFO)?;
                let (pnp, _) = tree.child(info, CHARACTERISTIC, PNP)?;
                ensure!(
                    identity(&self.bus, pnp, self.family)? == unit.pid,
                    "Bluetooth product changed"
                );
            }
            ensure!(self.active(), "Bluetooth disconnected");
            Ok(())
        })
    }

    pub(super) fn active(&self) -> bool {
        self.status().unwrap_or(false)
    }

    fn status(&self) -> Result<bool> {
        deadline::check()?;
        let reply = zbus::block_on(async {
            let p = Proxy::new(
                &self.bus,
                BLUEZ,
                self.key.as_str(),
                "org.freedesktop.DBus.Properties",
            )
            .await?;
            p.call::<_, _, Props>("GetAll", &(DEVICE,)).await
        });
        match reply {
            Ok(props) => Ok(usable(&props)),
            // A removed BlueZ object can no longer implement GetAll.
            Err(zbus::Error::FDO(err))
                if matches!(
                    *err,
                    zbus::fdo::Error::UnknownObject(_) | zbus::fdo::Error::UnknownMethod(_)
                ) =>
            {
                Ok(false)
            }
            Err(e) => Err(e.into()),
        }
    }
}

fn system_bus() -> Result<Bus> {
    zbus::block_on(crate::dbus::connect(
        zbus::connection::Builder::address("unix:path=/run/dbus/system_bus_socket"),
        Duration::from_secs(3),
    ))
    .context("Open the system bus for Bluetooth")
}
pub(super) fn candidates(wanted: Option<Family>) -> Result<Vec<Target>> {
    let bus = system_bus()?;
    let tree = Tree::read(&bus).context("Check that BlueZ is running")?;
    Ok(tree
        .routes(wanted)
        .into_iter()
        .map(|(family, key)| Target {
            family,
            key,
            bus: bus.clone(),
        })
        .collect())
}
fn flags(props: &Props) -> Result<Vec<String>> {
    Ok(props
        .get("Flags")
        .context("Missing GATT flags")?
        .try_clone()?
        .try_into()?)
}
fn has(flags: &[String], property: &str) -> bool {
    flags.iter().any(|f| f == property)
}
fn characteristic<
    B: serde::Serialize + zbus::DynamicType,
    R: serde::de::DeserializeOwned + zbus::Type,
>(
    bus: &Bus,
    key: &Path,
    method: &str,
    body: &B,
) -> zbus::Result<R> {
    zbus::block_on(async {
        let proxy = Proxy::new(bus, BLUEZ, key.as_str(), CHARACTERISTIC).await?;
        proxy.call(method, body).await
    })
}
fn options() -> HashMap<&'static str, Variant<'static>> {
    HashMap::new()
}
fn identity(bus: &Bus, pnp: &Path, family: Family) -> Result<u16> {
    deadline::check()?;
    let b: Vec<u8> = characteristic(bus, pnp, "ReadValue", &(options(),))?;
    parse_pnp(&b, family)
}

pub(super) struct Connection {
    stream: Stream,
    bus: Bus,
    family: Family,
    tx: Path,
    device: Path,
    pnp: Option<Path>,
    command: bool,
    rx: UnixDatagram,
    numbered: Option<numbered::Subscription>,
    startup: protocol30::StartupStatus,
    mtu: u16,
    pub(super) pid: u16,
}
impl Connection {
    pub(super) fn connect(target: &Target) -> Result<Self> {
        ensure!(
            target.active(),
            "Bluetooth accessory is offline or no longer paired"
        );
        let family = target.family;
        let bus = &target.bus;
        let tree = Tree::read(bus)?;
        let [service, out, input] = family.ids();
        let device = &target.key;
        let svc = tree.child(device, SERVICE, service)?.0;
        let (tx, send) = tree.child(svc, CHARACTERISTIC, out)?;
        let (rx, recv) = tree.child(svc, CHARACTERISTIC, input)?;
        let modes = flags(send)?;
        let command =
            family.command(has(&modes, "write"), has(&modes, "write-without-response"))?;
        ensure!(
            has(&flags(recv)?, "notify")
                && !flag(recv, "NotifyAcquired")
                && !flag(recv, "Notifying"),
            "Bluetooth notifications unavailable or in use. Close other controllers and scan again."
        );
        let (pid, pnp) = if family == Family::Kitty {
            (0, None)
        } else {
            let info = tree.child(device, SERVICE, INFO)?.0;
            let pn = tree.child(info, CHARACTERISTIC, PNP)?.0;
            (identity(bus, pn, family)?, Some(pn.clone()))
        };
        deadline::check()?;
        let (fd, mtu): (zbus::OwnedFd, u16) =
            characteristic(bus, rx, "AcquireNotify", &(options(),))
                .context("Could not open a private BlueZ notification stream")?;
        ensure!(mtu >= 23, "Invalid Bluetooth MTU");
        let rx = UnixDatagram::from(OwnedFd::from(fd));
        // D-Bus may pass a nonblocking SOCK_SEQPACKET descriptor. Poll it
        // explicitly so both descriptor modes use the same bounded wait.
        rx.set_nonblocking(true)?;
        let mut io = Self {
            stream: Stream::default(),
            bus: bus.clone(),
            device: device.clone(),
            family,
            tx: tx.clone(),
            command,
            pnp,
            rx,
            numbered: None,
            mtu,
            pid,
            startup: Default::default(),
        };
        io.startup.subscribe(pid);
        if family == Family::Kitty {
            io.pid = kitty_id(&io)?
        }
        Ok(io)
    }
    pub(super) fn register(&mut self, unit: Unit, path: &str) -> Result<()> {
        // The duplicate is used only for a zero-time poll. It never reads
        // notifications, and the ownership map has just a weak reference.
        let observer = self.rx.try_clone()?;
        pending(&observer)?;
        self.numbered = numbered::Subscription::new(unit, path, move || pending(&observer).is_ok());
        Ok(())
    }

    pub(super) fn unbroken(&self) -> bool {
        // POLLHUP on our own fd still rules out reuse when the peer has
        // reappeared at the same path with somebody else's subscription.
        self.numbered.as_ref().map_or_else(
            || pending(&self.rx).is_ok(),
            numbered::Subscription::current,
        )
    }
    pub(super) fn subscribed(&self) -> Result<bool> {
        Ok(self.unbroken() && Tree::read(&self.bus)?.acquired(&self.device, self.family)?)
    }
    pub(super) fn product(&self, family: Family) -> Result<u16> {
        ensure!(family == self.family, "Bluetooth service changed");
        identity(
            &self.bus,
            self.pnp.as_ref().context("Missing device identity")?,
            family,
        )
    }
}
fn pending(rx: &impl AsRawFd) -> Result<bool> {
    readable(rx, Duration::ZERO)
}

fn readable(rx: &impl AsRawFd, timeout: Duration) -> Result<bool> {
    let mut p = libc::pollfd {
        fd: rx.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    // SAFETY: a single initialized pollfd borrowing a live packet socket.
    let n = unsafe { libc::poll(&mut p, 1, timeout.as_millis().min(i32::MAX as u128) as i32) };
    if n < 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    ensure!(
        p.revents & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL) == 0,
        "Bluetooth disconnected"
    );
    Ok(n > 0 && p.revents & libc::POLLIN != 0)
}
fn next(
    rx: &UnixDatagram,
    family: Family,
    startup: &protocol30::StartupStatus,
    waiting: bool,
) -> Result<Option<Vec<u8>>> {
    let end = Instant::now() + deadline::remaining(Duration::from_millis(1500))?;
    for _ in 0..32 {
        let left = end
            .checked_duration_since(Instant::now())
            .context("Bluetooth timeout")?;
        if !readable(rx, if waiting { left } else { Duration::ZERO })? {
            ensure!(!waiting, "No Bluetooth reply");
            return Ok(None);
        }
        let mut data = [0; 513];
        let n = rx.recv(&mut data).context("No Bluetooth reply")?;
        ensure!((1..=512).contains(&n), "Invalid Bluetooth packet length");
        if !startup.consume(&data[..n]) && !is_headset_event(family, &data[..n]) {
            return Ok(Some(data[..n].to_vec()));
        }
    }
    bail!("Too many Bluetooth notifications")
}
impl Channel for Connection {
    fn stream(&self) -> &Stream {
        &self.stream
    }

    fn transmit(&self, data: &[u8]) -> Result<()> {
        ensure!(
            self.numbered
                .as_ref()
                .is_none_or(numbered::Subscription::current),
            "Bluetooth connection changed. Stop playback and scan again."
        );
        ensure!(
            !data.is_empty() && data.len() <= usize::from(self.mtu - 3),
            "Bluetooth packet exceeds the link limit"
        );
        ensure!(
            next(&self.rx, self.family, &self.startup, false)?.is_none(),
            "Unexpected pending Bluetooth notification"
        );
        let mode = if self.command { "command" } else { "request" };
        let opts = HashMap::from([("type", Variant::from(mode))]);
        deadline::check()?;
        characteristic::<_, ()>(&self.bus, &self.tx, "WriteValue", &(data, opts))?;
        Ok(())
    }
    fn next_packet(&self) -> Result<Vec<u8>> {
        let packet =
            next(&self.rx, self.family, &self.startup, true)?.context("Missing Bluetooth reply")?;
        ensure!(self.unbroken(), "Bluetooth disconnected");
        Ok(packet)
    }
}
impl Connection {
    pub(super) fn pod_identity(&self, _input: pod::InputId) -> Result<pod::InputId> {
        let address = zbus::block_on(async {
            let dev = Proxy::new(&self.bus, BLUEZ, self.device.as_str(), DEVICE).await?;
            crate::dbus::property::<String>(&dev, "Address").await
        })?;
        pod::InputId::address(&address)
    }
}

#[cfg(test)]
#[path = "bluez/tests.rs"]
mod tests;
