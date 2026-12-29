//! On Windows an internal USB controller can share the PC's container.
//! Never use that GUID as a device identity. Follow the PnP tree only for
//! laptop controllers, through at most a HID collection and a USB interface.
use super::{
    super::{PRODUCTS, usb_windows::product},
    Unit,
};

pub(super) fn usb_unit(
    pid: u16,
    instance: &str,
    container: Option<[u8; 16]>,
    arrival: u64,
    mut parent: impl FnMut() -> Option<String>,
) -> Option<Unit> {
    if let Some(guid) = container {
        return Some(Unit::new(pid, &guid, arrival));
    }
    if PRODUCTS.get(&pid)?.family != "Laptop" {
        return None;
    }
    let mut id = instance.to_ascii_uppercase();
    if id.starts_with(r"HID\") {
        id = parent()?.to_ascii_uppercase();
    }
    if product(&id, |_| true) == Some((pid, true)) {
        id = parent()?.to_ascii_uppercase();
    }
    // The same physical parent must appear in the current USB inventory.
    // Only its digest and the separate arrival time travel beyond discovery.
    (product(&id, |_| true) == Some((pid, false))).then(|| Unit::new(pid, id.as_bytes(), arrival))
}

#[cfg(test)]
mod tests {
    use super::*;
    const USB: &str = r"USB\VID_1532&PID_02B7\INTERNAL";
    const INTERFACE: &str = r"USB\VID_1532&PID_02B7&MI_03\COLLECTION";
    const HID: &str = r"HID\VID_1532&PID_02B7&MI_03\DEVICE";

    fn builtin(id: &str, parents: &[&str], arrival: u64) -> Option<Unit> {
        let mut path = parents.iter();
        usb_unit(0x02b7, id, None, arrival, || {
            path.next().map(|s| s.to_string())
        })
    }

    #[test]
    fn integrated_blade_matches_only_the_same_physical_usb_parent_and_arrival() {
        let root = builtin(USB, &[], 1).unwrap();
        for (id, parents) in [
            (HID, &[INTERFACE, USB][..]),
            (HID, &[USB]),
            (INTERFACE, &[USB]),
        ] {
            assert_eq!(builtin(id, parents, 1), Some(root));
        }
        assert_eq!(builtin(&USB.to_ascii_lowercase(), &[], 1), Some(root));
        let replugged = builtin(USB, &[], 2).unwrap();
        assert_ne!(replugged, root);
        assert_eq!(replugged.persistent(), root.persistent());
        assert_ne!(builtin(&format!("{USB}2"), &[], 1).unwrap(), root);
    }

    #[test]
    fn only_catalog_laptops_can_bind_to_their_internal_usb_parent() {
        for (&pid, product) in PRODUCTS.iter() {
            let id = format!(r"USB\VID_1532&PID_{pid:04X}\INTERNAL");
            assert_eq!(
                usb_unit(pid, &id, None, 1, || None).is_some(),
                product.family == "Laptop",
                "{pid:04X}"
            );
        }
    }

    #[test]
    fn missing_or_unrelated_usb_parents_never_enable_a_fallback() {
        let other = r"USB\VID_1532&PID_029F\INTERNAL";
        for path in [
            &[][..],
            &[INTERFACE],
            &[other, USB],
            &[INTERFACE, other],
            &[INTERFACE, INTERFACE, USB],
            &[r"PCI\UNRELATED", USB],
        ] {
            assert_eq!(builtin(HID, path, 1), None);
        }
        for pid in [0x00e8, 0x0f43, 0xffff] {
            let id = format!(r"USB\VID_1532&PID_{pid:04X}\EXTERNAL");
            assert_eq!(usb_unit(pid, &id, None, 1, || None), None);
            assert_eq!(
                usb_unit(pid, &id, Some([3; 16]), 1, || panic!()),
                Some(Unit::new(pid, &[3; 16], 1))
            );
        }
    }
}
