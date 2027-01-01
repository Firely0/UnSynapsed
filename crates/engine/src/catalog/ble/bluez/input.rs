//! BlueZ supplies the adapter as UHID phys and the remote as uniq. Only
//! compare them in memory, after matching the same paired GATT device.
use super::*;

const ADAPTER: &str = "org.bluez.Adapter1";

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct InputPeer {
    pid: u16,
    pub(crate) vendor: u16,
    adapter: [u8; 6],
    device: [u8; 6],
}

// BlueZ copies the PnP vendor into the HID identity, even for a Bluetooth
// company ID. A missing optional Modalias must not widen the vendor match.
fn vendor(props: &Props, pid: u16) -> Option<u16> {
    if !props.contains_key("Modalias") {
        return Some(0x1532);
    }
    let (scheme, fields) = field(props, "Modalias")?.split_once(":v")?;
    let source = match scheme {
        "bluetooth" => 1,
        "usb" => 2,
        _ => return None,
    };
    let (id, tail) = fields.split_once('p')?;
    let version = tail.strip_prefix(&format!("{pid:04X}d"))?;
    if [id, version]
        .iter()
        .any(|s| s.len() != 4 || !s.bytes().all(|b| b.is_ascii_hexdigit()))
    {
        return None;
    }
    let vendor = u16::from_str_radix(id, 16).ok()?;
    super::super::razer_vendor(source, vendor, pid).then_some(vendor)
}

impl InputPeer {
    pub(crate) fn verified(unit: Unit) -> Result<Self> {
        ensure!(
            !crate::TEST_SUPPORT && unit.bluetooth && wayland_input(unit.pid),
            "Input device changed"
        );
        Self::resolve(&Tree::read(&system_bus()?)?, unit).context("Input device changed")
    }

    pub(super) fn resolve(tree: &Tree, unit: Unit) -> Option<Self> {
        if !unit.bluetooth || !wayland_input(unit.pid) {
            return None;
        }
        let (path, props) = tree
            .objects(DEVICE)
            .find(|(p, d)| Unit::paired(unit.pid, p.as_str().as_bytes()) == unit && usable(d))?;
        tree.child(path, SERVICE, Family::Rz30.ids()[0]).ok()?;
        let id = parent(props, "Adapter")?;
        let (_, adapter) = tree.objects(ADAPTER).find(|(p, _)| **p == id)?;
        let adapter = address_bytes(field(adapter, "Address")?)?;
        let device = address_bytes(field(props, "Address")?)?;
        (adapter != device).then_some(Self {
            pid: unit.pid,
            vendor: vendor(props, unit.pid)?,
            adapter,
            device,
        })
    }

    pub(crate) fn hid(self, path: &std::path::Path) -> Option<&std::path::Path> {
        let input = path.parent()?;
        let root = input.parent()?;
        if root.file_name()? != "input" {
            return None;
        }
        let device = root.parent()?;
        let prefix = format!("0005:{:04X}:{:04X}.", self.vendor, self.pid);
        let number = device.file_name()?.to_str()?.strip_prefix(&prefix)?;
        if number.len() < 4 || !number.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let adapter = std::fs::read_to_string(input.join("phys")).ok()?;
        let remote = std::fs::read_to_string(input.join("uniq")).ok()?;
        self.matches(&adapter, &remote).then_some(device)
    }

    pub(super) fn matches(self, phys: &str, uniq: &str) -> bool {
        address_bytes(phys.trim_end()) == Some(self.adapter)
            && address_bytes(uniq.trim_end()) == Some(self.device)
    }
}

#[test]
fn bluez_matches_the_same_pnp_sources_as_the_bluetooth_scan() {
    let mut tested = 0;
    for &pid in crate::catalog::PRODUCTS
        .keys()
        .filter(|&&pid| wayland_input(pid))
    {
        tested += 1;
        let [lo, hi] = pid.to_le_bytes();
        for (scheme, source) in [("usb", 2), ("bluetooth", 1)] {
            for vid in [0x1532u16, 0x068e, 0x1234] {
                let [vl, vh] = vid.to_le_bytes();
                let id = [source, vl, vh, lo, hi, 0, 1];
                let alias = format!("{scheme}:v{vid:04X}p{pid:04X}d0100");
                let value = OwnedVariant::try_from(Variant::from(alias)).unwrap();
                let props = Props::from([("Modalias".into(), value)]);
                assert_eq!(
                    vendor(&props, pid),
                    parse_pnp(&id, Family::Rz30).ok().map(|_| vid)
                );
            }
        }
    }
    assert_eq!(tested, 40);
}
