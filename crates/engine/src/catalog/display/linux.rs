//! Use only the DDC adapter linked by a live DRM connector with a matching
//! EDID. Never enumerate unrelated buses or override a kernel driver.
use super::*;
use crate::catalog::units::Unit;
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    os::{
        fd::AsRawFd,
        unix::fs::{FileTypeExt, OpenOptionsExt},
    },
    path::{Path, PathBuf},
    time::Duration,
};

fn model(data: &[u8]) -> Option<u16> {
    let block = data.get(..128)?;
    let vendor = u16::from_be_bytes([block[8], block[9]]);
    let product = u16::from_le_bytes([block[10], block[11]]);
    if block[..8] != [0, 255, 255, 255, 255, 255, 255, 0]
        || vendor != (18 << 10 | 26 << 5 | 18)
        || block.iter().copied().fold(0u8, u8::wrapping_add) != 0
    {
        return None;
    }
    series(product).map(|_| product)
}

#[derive(PartialEq, Eq)]
pub(super) struct Endpoint {
    pub product: u16,
    path: PathBuf,
    adapter: Option<u32>,
    edid: Vec<u8>,
}
impl Endpoint {
    #[cfg(test)]
    pub(super) fn sample(product: u16) -> Self {
        Self {
            product,
            path: "/private/card1-DP-1".into(),
            adapter: None,
            edid: vec![],
        }
    }
    pub(super) fn output(&self) -> Option<String> {
        super::session::display_name(self.path.file_name()?.to_str()?)
    }

    pub(super) fn serial(&self) -> Option<PanelId> {
        panel_id(&self.edid)
    }
}
// On AMDGPU the ddc symlink may point to a hardware I2C controller
// while DisplayPort DDC is carried by the connector's own AUX adapter.
fn adapter_for(path: &Path) -> Option<u32> {
    let bus = |name: &str| name.strip_prefix("i2c-")?.parse::<u32>().ok();
    let mut aux = false;
    let mut direct = None;
    for entry in fs::read_dir(path).ok()? {
        let entry = entry.ok()?;
        if !entry.file_type().ok()?.is_dir() {
            continue;
        }
        let name = entry.file_name();
        let name = name.to_str()?;
        aux |= name.starts_with("drm_dp_aux");
        if let Some(id) = bus(name) {
            if direct.is_some() {
                return None;
            }
            direct = Some(id);
        }
    }
    if aux && direct.is_some() {
        return direct;
    }
    let linked = fs::canonicalize(path.join("ddc")).ok()?;
    bus(linked.file_name()?.to_str()?)
}

fn identify(path: &Path) -> Option<Endpoint> {
    let edid = fs::read(path.join("edid")).ok()?;
    let product = model(&edid)?;
    if fs::read_to_string(path.join("enabled")).ok()?.trim() != "enabled" {
        return None;
    }
    let adapter = adapter_for(path);
    Some(Endpoint {
        product,
        path: path.to_owned(),
        adapter,
        edid,
    })
}
#[derive(Default, Clone, Debug, PartialEq, Eq)]
pub struct Ports {
    pub usb: Vec<Target>,
    pub panels: usize,
}
impl Ports {
    fn game_target(
        &self,
        active: Option<&Target>,
        port: Option<&std::ffi::OsStr>,
    ) -> Option<&Target> {
        if let Some(target) = active {
            return self.usb.iter().find(|&t| t == target);
        }
        let Some(port) = port else {
            return match self.usb.as_slice() {
                [only] => Some(only),
                _ => None,
            };
        };
        self.usb
            .iter()
            .find(|t| std::ffi::OsStr::new(&t.usb) == port)
    }

    /// Multiple stands share one editor. Resolve only its explicit choice,
    /// never whichever USB arrival happened to be enumerated last.
    pub fn lighting_arrival(&self, active: Option<&Target>) -> Option<Unit> {
        self.game_target(active, std::env::var_os("UNSYNAPSED_RAPTOR_USB").as_deref())
            .map(|t| t.unit)
    }

    pub fn selected_arrival(&self) -> Option<Unit> {
        TARGET.with_borrow(|selection| self.lighting_arrival(selection.as_ref().map(|(t, _)| t)))
    }

    pub fn lost_stand(&self) -> bool {
        self.usb.iter().any(|target| !target.current())
    }
    pub fn invalidate_missing(&self, previous: &Self) -> bool {
        TARGET.with_borrow_mut(|selection| {
            let lost = selection.as_ref().map_or_else(
                || previous.usb != self.usb,
                |(target, _)| !self.usb.contains(target),
            );
            // Leave a stale port blocked until an explicit selection. With no
            // stands, a fresh session may still use the video-only controls.
            if self.usb.is_empty() {
                *selection = None;
            }
            lost
        })
    }
    fn usb_ports() -> Vec<Target> {
        let mut ports = fs::read_dir(USB)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|entry| Target::at(&entry.path()))
            .collect::<Vec<_>>();
        ports.sort_by(|a, b| a.usb.cmp(&b.usb));
        ports
    }
    pub fn scan(connected: &[u16]) -> Self {
        if !connected.contains(&FAST) {
            return Self::default();
        }
        let panels = all_displays()
            .unwrap_or_default()
            .into_iter()
            .filter(|d| series(d.product) == Some(FAST))
            .count();
        Self {
            usb: Self::usb_ports(),
            panels,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    pub usb: String,
    // A port can immediately be reused by another unit of the same model.
    unit: Unit,
}
const USB: &str = "/sys/bus/usb/devices";
impl Target {
    fn at(path: &Path) -> Option<Self> {
        let unit = crate::catalog::units::linux_usb(path)?;
        if unit.pid != FAST {
            return None;
        }
        Some(Self {
            usb: path.file_name()?.to_str()?.into(),
            unit,
        })
    }
    fn current(&self) -> bool {
        Self::at(&Path::new(USB).join(&self.usb)).as_ref() == Some(self)
    }
}
#[cfg(any(test, feature = "test-support"))]
impl From<&str> for Target {
    fn from(usb: &str) -> Self {
        Self {
            usb: usb.into(),
            unit: Unit::new(FAST, usb.as_bytes(), 0),
        }
    }
}

fn unique_id(wanted: Option<PanelId>, stands: &[Option<PanelId>]) -> Option<PanelId> {
    let id = wanted?;
    (stands.iter().all(Option::is_some) && stands.iter().filter(|s| **s == wanted).count() == 1)
        .then_some(id)
}

// Keep identities on the serialized hardware worker. They never enter the
// profile library, inventory, UI or logs. Diagnostics use their own thread.
thread_local! {
    static TARGET: std::cell::RefCell<Option<(Target, Option<PanelId>)>> = const { std::cell::RefCell::new(None) };
}
impl Target {
    pub fn activate(&self) -> Result<()> {
        let ports = Ports::usb_ports();
        ensure!(
            ports.contains(self),
            "The selected Raptor stand disconnected. Refresh devices."
        );
        let mut wanted = None;
        let mut ids = Vec::new();
        let prior = TARGET.take();
        for port in &ports {
            TARGET.set(Some((port.clone(), None)));
            let id = crate::catalog::PRODUCTS[&FAST]
                .open_controls()
                .and_then(|mut link| link.request(0x1f, 0, 0x82, 22, &[]))
                .ok()
                .and_then(|raw| stand_id(&raw));
            if port == self {
                wanted = id;
            }
            ids.push(id);
        }
        if Ports::usb_ports() != ports {
            TARGET.set(prior);
            bail!("Raptor connections changed. Refresh devices.");
        }
        TARGET.set(Some((self.clone(), unique_id(wanted, &ids))));
        Ok(())
    }
}

fn selected(wanted: Option<&std::ffi::OsStr>, actual: Option<&std::ffi::OsStr>) -> bool {
    wanted.is_none() || wanted == actual
}

// A stand's USB topology and a panel's DRM connector are independent.
// Never pair by enumeration order or substitute another port after unplug.
pub(crate) fn selected_stand(pid: u16, path: &std::ffi::CStr) -> bool {
    let desktop =
        TARGET.with_borrow(|t| t.as_ref().filter(|_| pid == FAST).map(|(t, _)| t.clone()));
    if desktop.as_ref().is_some_and(|t| !t.current()) {
        return false;
    }
    let Some(port) = desktop
        .map(|t| std::ffi::OsString::from(t.usb))
        .or_else(|| std::env::var_os("UNSYNAPSED_RAPTOR_USB"))
    else {
        return true;
    };
    let Ok(node) = path.to_str() else {
        return false;
    };
    let Some(name) = Path::new(node).file_name() else {
        return false;
    };
    let Ok(device) = fs::canonicalize(Path::new("/sys/class/hidraw").join(name).join("device"))
    else {
        return false;
    };
    let usb = device
        .parent()
        .and_then(Path::parent)
        .and_then(Path::file_name);
    selected(Some(&port), usb)
}
pub(super) fn displays() -> Result<Vec<Endpoint>> {
    let mut list = all_displays()?;
    TARGET.with_borrow(|current| {
        let connector = std::env::var_os("UNSYNAPSED_RAPTOR_DRM");
        list.retain(|d| {
            if let Some((target, id)) = current
                && series(d.product) == Some(FAST)
            {
                return target.current() && id.is_some() && panel_id(&d.edid) == *id;
            }
            selected(connector.as_deref(), d.path.file_name())
        });
    });
    Ok(list)
}
pub(super) fn all_displays() -> Result<Vec<Endpoint>> {
    Ok(fs::read_dir("/sys/class/drm")?
        .flatten()
        .filter(|f| {
            let n = f.file_name();
            let name = n.to_string_lossy();
            name.starts_with("card") && name.contains('-')
        })
        .filter_map(|f| identify(&f.path()))
        .collect())
}

// The desktop backend still works when the DDC adapter is unavailable.
// Return the exact output identity. Never substitute another monitor.
pub(crate) fn active_monitor(pid: u16) -> Result<(String, [u8; 128])> {
    let mut candidates = displays()?
        .into_iter()
        .filter(|d| series(d.product) == Some(pid));
    let d = candidates
        .next()
        .context("The selected monitor is inactive")?;
    ensure!(
        candidates.next().is_none(),
        "Connect one matching monitor at a time"
    );
    let path = d
        .path
        .file_name()
        .and_then(|n| n.to_str())
        .context("Missing display connector")?;
    let (_, port) = path.split_once('-').context("Missing display connector")?;
    Ok((
        port.into(),
        d.edid
            .get(..128)
            .context("Missing display identity")?
            .try_into()?,
    ))
}

pub(super) struct Monitor<'a>(&'a Endpoint, File);
impl Endpoint {
    pub(super) fn open(&self) -> Result<Monitor<'_>> {
        let id = self
            .adapter
            .context("The DRM display has no linked DDC adapter")?;
        let dev = format!("/dev/i2c-{id}");
        let f = OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(libc::O_NOFOLLOW)
            .open(&dev)
            .with_context(|| {
                format!("Cannot open {dev}. Check i2c-dev and access to the display's DDC adapter.")
            })?;
        ensure!(
            f.metadata()?.file_type().is_char_device(),
            "Invalid I²C device"
        );
        // SAFETY: I2C_SLAVE takes the 7-bit device address by value.
        // Unlike I2C_SLAVE_FORCE this respects the kernel's ownership.
        ensure!(
            unsafe { libc::ioctl(f.as_raw_fd(), 0x0703, 0x37 as libc::c_ulong) } == 0,
            "Cannot select DDC/CI on {dev}"
        );
        Ok(Monitor(self, f))
    }
}
fn checksum(seed: u8, data: &[u8]) -> u8 {
    data.iter().fold(seed, |x, b| x ^ b)
}
fn reply(code: u8, bytes: [u8; 11]) -> Result<u8> {
    ensure!(
        bytes[..6] == [0x6e, 0x88, 0x02, 0, code, 0] && checksum(0x50, &bytes) == 0,
        "Invalid or unsupported display reply to {code:02X}"
    );
    let number = |index| u32::from(u16::from_be_bytes([bytes[index], bytes[index + 1]]));
    io::checked(code, number(8), number(6))
}
impl Monitor<'_> {
    fn send(&mut self, data: &mut [u8]) -> Result<()> {
        ensure!(
            identify(&self.0.path).as_ref() == Some(self.0),
            "Display connector changed"
        );
        let len = data.len();
        data[len - 1] = checksum(0x6e, &data[..len - 1]);
        ensure!(self.1.write(data)? == len, "Incomplete DDC packet");
        std::thread::sleep(Duration::from_millis(60));
        Ok(())
    }
}
impl Bus for Monitor<'_> {
    fn get(&mut self, code: u8) -> Result<u8> {
        self.send(&mut [0x51, 0x82, 1, code, 0])?;
        let mut bytes = [0; 11];
        let n = self.1.read(&mut bytes)?;
        std::thread::sleep(Duration::from_millis(32));
        ensure!(n == bytes.len(), "Incomplete monitor reply");
        reply(code, bytes)
    }
    fn set(&mut self, code: u8, value: u8) -> Result<()> {
        self.send(&mut [0x51, 0x84, 3, code, 0, value, 0])
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn strict_edid_and_vcp_reply() {
        let mut edid = [0u8; 128];
        edid[..12].copy_from_slice(&[0, 255, 255, 255, 255, 255, 255, 0, 0x4b, 0x52, 6, 0x14]);
        edid[127] = 0u8.wrapping_sub(edid.iter().copied().fold(0, u8::wrapping_add));
        assert_eq!(model(&edid), Some(0x1406));
        edid[77] ^= 1;
        assert_eq!(model(&edid), None);
        let mut packet = [0x6e, 0x88, 2, 0, 0x10, 0, 0, 100, 0, 42, 0];
        packet[10] = checksum(0x50, &packet[..10]);
        assert_eq!(reply(0x10, packet).unwrap(), 42);
        assert!(reply(0x12, packet).is_err());
        packet[9] ^= 1;
        assert!(reply(0x10, packet).is_err());
        packet[3] = 1;
        packet[10] = checksum(0x50, &packet[..10]);
        assert!(reply(0x10, packet).is_err());
    }
    #[test]
    fn prefer_unique_connector_aux_over_ddc_link() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path();
        let mut edid = [0u8; 128];
        edid[..12].copy_from_slice(&[0, 255, 255, 255, 255, 255, 255, 0, 0x4b, 0x52, 7, 0x14]);
        edid[127] = 0u8.wrapping_sub(edid.iter().copied().fold(0, u8::wrapping_add));
        fs::write(path.join("edid"), edid).unwrap();
        fs::write(path.join("enabled"), "enabled").unwrap();
        let bus = root.path().join("gpu/i2c-14");
        fs::create_dir_all(&bus).unwrap();
        std::os::unix::fs::symlink(bus, path.join("ddc")).unwrap();
        assert_eq!(identify(path).unwrap().adapter, Some(14));
        fs::create_dir(path.join("drm_dp_aux2")).unwrap();
        fs::create_dir(path.join("i2c-16")).unwrap();
        assert_eq!(identify(path).unwrap().adapter, Some(16));
        fs::create_dir(path.join("i2c-17")).unwrap();
        assert_eq!(identify(path).unwrap().adapter, None);
    }

    #[test]
    fn game_lighting_never_guesses_between_raptor_stands() {
        use std::ffi::OsStr;
        let first = Target::from("1-2");
        let other = Target::from("1-3");
        let ports = Ports {
            usb: vec![first.clone(), other.clone()],
            panels: 2,
        };
        assert_eq!(ports.game_target(None, None), None);
        let configured = Some(OsStr::new("1-3"));
        assert_eq!(ports.game_target(None, configured), Some(&other));
        assert_eq!(ports.game_target(Some(&first), configured), Some(&first));
        let mut stale = first.clone();
        stale.unit = Unit::new(FAST, first.usb.as_bytes(), 1);
        assert_eq!(ports.game_target(Some(&stale), configured), None);
        let remaining = Ports {
            usb: vec![other.clone()],
            panels: 1,
        };
        assert_eq!(remaining.game_target(None, None), Some(&other));
        assert_eq!(remaining.game_target(Some(&first), None), None);
        assert_eq!(remaining.game_target(None, Some(OsStr::new("1-2"))), None);
    }

    #[test]
    fn raptor_selection_requires_exact_port_and_never_falls_back() {
        let ports = ["1-2.1.3", "1-2.3.3"];
        let matching = |wanted: Option<&str>| {
            ports
                .into_iter()
                .filter(|p| selected(wanted.map(AsRef::as_ref), Some((*p).as_ref())))
                .collect::<Vec<_>>()
        };
        assert_eq!(matching(None), ports);
        assert_eq!(matching(Some("1-2.3.3")), ["1-2.3.3"]);
        assert!(matching(Some("1-2")).is_empty());
        assert!(!selected(
            Some("card1-DP-3".as_ref()),
            Some("card1-DP-4".as_ref())
        ));
        assert!(!selected(Some("card1-DP-3".as_ref()), None));
    }
}

#[test]
fn match_fast_stands_by_serial_without_using_port_order() {
    let a = stand_id(b"123456A12345678\0\0").unwrap();
    let b = stand_id(b"127890A98765432").unwrap();
    assert_eq!(a, *b"12A12345678");
    assert_ne!(a, b);
    let mut edid = [0u8; 128];
    edid[54..59].copy_from_slice(&[0, 0, 0, 255, 0]);
    edid[59..70].copy_from_slice(&b);
    edid[70..72].copy_from_slice(b"\n ");
    assert_eq!(panel_id(&edid), Some(b));
    assert_eq!(unique_id(Some(b), &[Some(a), Some(b)]), Some(b));
    assert_eq!(unique_id(Some(b), &[Some(b), Some(b)]), None);
    assert_eq!(unique_id(Some(b), &[Some(b), None]), None);
    assert!(stand_id(b"123456A1234").is_none());
    assert!(stand_id(b"123456!12345678").is_none());
    assert!(panel_id(&edid[..66]).is_none());
}

#[test]
fn a_reused_usb_port_invalidates_the_panel_and_history_target() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path();
    fs::write(path.join("idVendor"), "1532").unwrap();
    fs::write(path.join("idProduct"), "0f28").unwrap();
    fs::write(path.join("devnum"), "3").unwrap();
    let first = Target::at(path).unwrap();
    fs::write(path.join("devnum"), "5").unwrap();
    let second = Target::at(path).unwrap();
    assert_eq!(first.usb, second.usb);
    assert_ne!(first, second);
    let previous = Ports {
        usb: vec![first.clone()],
        panels: 2,
    };
    TARGET.set(Some((first, Some(*b"12A12345678"))));
    let next = Ports {
        usb: vec![second],
        panels: 2,
    };
    assert!(next.invalidate_missing(&previous));
    assert!(
        Ports {
            usb: vec![],
            panels: 1
        }
        .invalidate_missing(&next)
    );
    assert!(TARGET.take().is_none());
}
