//! In-memory HID endpoint. These tests never enumerate a real USB bus.

#[cfg(test)]
mod assignment_macros;
#[cfg(test)]
mod lighting_power;
#[cfg(test)]
mod lighting_restore;
#[cfg(test)]
use crate::{bindings::*, device::Area};
use crate::{
    link::{Link, Transport},
    model::*,
};
use anyhow::{Result, bail};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

thread_local! {
    static CONTROL_LINKS: std::cell::RefCell<Option<std::vec::IntoIter<Link>>> = const {
        std::cell::RefCell::new(None)
    };
    static LIBRARY_ROOT: std::cell::RefCell<Option<PathBuf>> = const {
        std::cell::RefCell::new(None)
    };
}

/// Isolate both the main library and per-device copies on this thread.
pub fn with_library_root<T>(dir: &Path, run: impl FnOnce() -> T) -> T {
    struct Reset(Option<PathBuf>);
    impl Drop for Reset {
        fn drop(&mut self) {
            LIBRARY_ROOT.set(self.0.take());
        }
    }
    assert!(dir.is_absolute() && dir.is_dir());
    let _reset = Reset(LIBRARY_ROOT.replace(Some(dir.to_owned())));
    run()
}

pub(crate) fn library_root() -> Result<PathBuf> {
    LIBRARY_ROOT
        .with_borrow(Clone::clone)
        .map_or_else(crate::storage::directory, Ok)
}

/// Supply each direct catalog connection opened by a synchronous workflow.
/// An extra open must fail in the test before reaching the USB backend.
pub fn with_control_links<T>(links: Vec<Link>, run: impl FnOnce() -> T) -> T {
    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) {
            CONTROL_LINKS.set(None);
        }
    }
    CONTROL_LINKS.with_borrow_mut(|queue| {
        assert!(queue.is_none());
        *queue = Some(links.into_iter());
    });
    let _reset = Reset;
    let result = run();
    CONTROL_LINKS.with_borrow(|queue| assert_eq!(queue.as_ref().unwrap().len(), 0));
    result
}

pub(crate) fn next_control_link(pid: u16) -> Option<Link> {
    CONTROL_LINKS.with_borrow_mut(|queue| {
        let link = queue.as_mut()?.next().expect("Unexpected catalog open");
        assert_eq!(link.pid, pid);
        Some(link)
    })
}

type Record = (u8, u8, u8, Vec<u8>);
#[derive(Default)]
struct Image {
    header: Vec<u8>,
    data: Vec<u8>,
}
#[derive(Default)]
struct Mouse {
    values: BTreeMap<Record, Vec<u8>>,
    reply: Vec<u8>,
    keys: BTreeMap<(u8, u8, u8), Vec<u8>>,
    fail_once: bool,
    flash: BTreeMap<u16, Image>,
    paired: u16,
    slots: Option<[u8; 7]>,
}
fn checksum(d: &[u8]) -> u8 {
    d[2..88].iter().fold(0, |x, y| x ^ y)
}
impl Transport for Mouse {
    fn send(&mut self, d: &[u8; 90]) -> Result<()> {
        assert_eq!(d[88], checksum(d));
        let [tx, c, op] = [d[1], d[6], d[7]];
        let data = &d[8..8 + d[5] as usize];
        let get = op >= 128;
        let cmd = op & 127;
        let result = match (c, op) {
            (0, 191) => {
                assert_eq!(tx, BASE);
                let [a, b] = self.paired.to_be_bytes();
                self.slots.map_or_else(|| vec![1, 1, a, b], |s| s.to_vec())
            }
            (5, 132) => vec![1],
            (2, 132) => vec![3, 1, 64, 65],
            (2, 140) | (2, 12) => {
                let k = (data[0], data[1], data[2]);
                if !get {
                    if self.fail_once && k.1 == 65 {
                        self.fail_once = false;
                        bail!("simulated transfer failure")
                    }
                    self.keys.insert(k, data[3..10].to_vec());
                }
                let mut reply = vec![data[0], k.1, 0]; // Firmware does not echo the requested layer.
                reply.extend(
                    self.keys
                        .entry(k)
                        .or_insert(vec![2, 2, 0, 30, 0, 0, 0])
                        .iter(),
                );
                reply
            }
            (6, 142) => vec![0, 100, 0, 1, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0],
            (6, 128) => (self.flash.len() as u16).to_be_bytes().to_vec(),
            (6, 139) => {
                let offset = u16::from_be_bytes([data[0], data[1]]) as usize;
                let mut result = data[..2].to_vec();
                result.extend((((data.len() - 4) / 2) as u16).to_be_bytes());
                for &id in self.flash.keys().skip(offset).take((data.len() - 4) / 2) {
                    result.extend(id.to_be_bytes());
                }
                result
            }
            (6, 8) => {
                let id = u16::from_be_bytes([data[0], data[1]]);
                let image = Image {
                    header: vec![0; 250],
                    data: vec![0; u32::from_be_bytes(data[2..6].try_into()?) as usize],
                };
                assert!(self.flash.insert(id, image).is_none());
                data.to_vec()
            }
            (6, 136) => {
                let id = u16::from_be_bytes([data[0], data[1]]);
                let mut v = data[..2].to_vec();
                v.extend((self.flash[&id].data.len() as u32).to_be_bytes());
                v
            }
            (6, 3) => {
                assert!(
                    self.flash
                        .remove(&u16::from_be_bytes([data[0], data[1]]))
                        .is_some()
                );
                data.to_vec()
            }
            (6, 9 | 137 | 12 | 140) => {
                let id = u16::from_be_bytes([data[0], data[1]]);
                let image = self.flash.get_mut(&id).unwrap();
                let (v, off, prefix) = if cmd == 9 {
                    (
                        &mut image.data,
                        u32::from_be_bytes(data[2..6].try_into()?) as usize,
                        7,
                    )
                } else {
                    (
                        &mut image.header,
                        u16::from_be_bytes(data[2..4].try_into()?) as usize,
                        6,
                    )
                };
                let mut out = data.to_vec();
                let range = off..off + data.len() - prefix;
                if get {
                    out[prefix..].copy_from_slice(&v[range])
                } else {
                    v[range].copy_from_slice(&data[prefix..])
                }
                out
            }
            _ => {
                let key = if c == 15 {
                    assert_eq!(tx, if data[1] == 15 { BASE } else { MOUSE });
                    data[..2].to_vec()
                } else if (c, cmd) == (0, 64) {
                    vec![data[0]]
                } else {
                    vec![]
                };
                let v = self
                    .values
                    .entry((tx, c, cmd, key))
                    .or_insert_with(|| match (c, cmd) {
                        (0, 64) => vec![data[0], 8],
                        (4, 5) => vec![0, 3, 32, 3, 32, 0, 0],
                        (4, 6) => vec![1, 1, 1, 1, 3, 32, 3, 32, 0, 0],
                        (21, 11) => vec![0, 7],
                        (7, 3) => vec![1, 44],
                        (7, 1) => vec![13],
                        (7, 0x13) => vec![1, 1, 1],
                        (0, 14) => vec![1, 1],
                        (15, 4) => vec![data[0], data[1], 100],
                        (15, 2) => vec![data[0], data[1], 0, 0, 0, 0],
                        _ => vec![0, 0],
                    });
                if !get {
                    *v = data.to_vec();
                    if c == 4 && cmd == 5 {
                        v[0] = 0
                    }
                }
                v.clone()
            }
        };
        let mut result = result;
        if (c, op) == (15, 0x82) {
            result[0] = 0;
        } else if (c, op) == (4, 0x85) {
            result[0] = data[0];
        }
        self.reply = response(d, &result);
        Ok(())
    }
    fn recv(&mut self) -> Result<[u8; 90]> {
        Ok(self.reply.as_slice().try_into()?)
    }
}
fn response(d: &[u8; 90], data: &[u8]) -> Vec<u8> {
    let mut reply = vec![0; 90];
    reply[0] = 2;
    reply[1] = d[1];
    reply[5] = data.len() as u8;
    reply[6..8].copy_from_slice(&d[6..8]);
    reply[8..8 + data.len()].copy_from_slice(data);
    reply[88] = checksum(&reply);
    reply
}

#[cfg(test)]
pub(crate) fn named_bank(id: u8) -> Slot {
    Slot {
        id,
        label: "Work".into(),
        identity: Some([id; 16]),
    }
}

pub(crate) fn header_page(d: &[u8; 90], slot: &Slot) -> Vec<u8> {
    assert_eq!(d[8], slot.id);
    let mut page = d[8..8 + usize::from(d[5])].to_vec();
    if d[9..11] == [0, 0] {
        page[5..21].copy_from_slice(&slot.identity.unwrap());
        page[21..21 + slot.label.len()].copy_from_slice(slot.label.as_bytes());
    }
    page
}

/// A Basilisk V3 Pro 35K reports the profile header as part of
/// reading its native Smart Dimming setting, even on a panel refresh.
pub fn dimming_mouse(
    key: Slot,
    mut enabled: bool,
    mut observe: impl FnMut(&[u8; 90]) + 'static,
) -> Link {
    let mut link = intercept(move |endpoint, d| {
        assert_eq!(d[88], checksum(d));
        observe(d);
        let data = match (d[6], d[7]) {
            (5, 0x84) => vec![key.id],
            (5, 0x88) => header_page(d, &key),
            (4, 0x85) if d[8] == 0 => vec![0, 3, 32, 3, 32, 0, 0], // 800 DPI
            (7, 0x93) => vec![key.id, u8::from(enabled), 1],
            (7, 0x13) => {
                assert_eq!([d[1], d[8], d[10]], [0x1f, key.id, 1]);
                enabled = d[9] != 0;
                d[8..11].to_vec()
            }
            (_, op) if op >= 128 => vec![],
            _ => panic!("Unexpected mouse write"),
        };
        endpoint.reply = response(d, &data);
        Ok(())
    });
    link.pid = 0xcd;
    link
}

/// BlackWidow Elite. Selector zero keeps reporting 100% independently
/// of the adjustable backlight in the active profile.
pub fn keyboard(slot: u8, level: u8, observe: impl FnMut(&[u8; 90]) + 'static) -> Link {
    keyboard_level(slot, slot, level, observe)
}

/// Same keyboard and bank, with selector zero for global live brightness.
pub fn live_keyboard(slot: u8, level: u8, observe: impl FnMut(&[u8; 90]) + 'static) -> Link {
    keyboard_level(slot, 0, level, observe)
}

fn keyboard_level(
    slot: u8,
    selector: u8,
    mut level: u8,
    mut observe: impl FnMut(&[u8; 90]) + 'static,
) -> Link {
    let key = Slot {
        id: slot,
        label: "Work".into(),
        identity: Some([slot; 16]),
    };
    let mut link = intercept(move |endpoint, d| {
        assert_eq!(d[88], checksum(d));
        observe(d);
        let data = match (d[6], d[7]) {
            (5, 0x84) => vec![slot],
            (5, 0x88) => header_page(d, &key),
            (0, 0x84) => vec![0, 0],
            (3, 0x80) => vec![d[8], d[9], 0],
            (15, 0x80) => vec![5, 0, 3, 6, 22],
            (15, 0x84) => vec![d[8], d[9], if d[8] == selector { level } else { 255 }],
            (15, 4) => {
                assert_eq!([d[1], d[8], d[9]], [0x1f, selector, 5]);
                level = d[10];
                d[8..11].to_vec()
            }
            (_, op) if op >= 128 => vec![],
            _ => panic!("Unexpected keyboard write"),
        };
        endpoint.reply = response(d, &data);
        Ok(())
    });
    link.pid = 0x0228;
    link
}

/// The Blade power rule darkens the live selector, never the stored one.
pub fn blade_backlight(live: u8, mut observe: impl FnMut(&[u8; 90]) + 'static) -> Link {
    blade_levels(live, 127, move |d| {
        if d[6..8] == [3, 3] {
            assert_eq!(
                d[8], 0,
                "idle rule attempted to change the stored brightness"
            );
        }
        observe(d);
    })
}

/// A deliberate key press changes the stored value independently of idle.
pub fn blade_levels(live: u8, stored: u8, mut observe: impl FnMut(&[u8; 90]) + 'static) -> Link {
    let mut levels = [live, stored];
    let mut link = intercept(move |endpoint, d| {
        assert_eq!(d[88], checksum(d));
        observe(d);
        let data = match (d[6], d[7]) {
            (3, 0x83) if d[9] == 5 => vec![d[8], 5, levels[usize::from(d[8])]],
            (3, 3) => {
                assert_eq!([d[1], d[9]], [0x1f, 5]);
                levels[usize::from(d[8])] = d[10];
                d[8..11].to_vec()
            }
            (_, op) if op >= 128 => vec![],
            _ => panic!("Unexpected laptop write"),
        };
        endpoint.reply = response(d, &data);
        Ok(())
    });
    link.pid = 0x02c7;
    link
}

pub fn mock(fail: bool) -> Link {
    Link {
        pid: DOCK,
        io: Box::new(Mouse {
            paired: DONGLE,
            fail_once: fail,
            ..Default::default()
        }),
    }
}

/// Two changing receiver slots and a selected onboard profile, backed by
/// the ordinary live registers. Tests can inspect every attempted report.
pub fn game_dock(mut before: impl FnMut(&[u8; 90]) -> ([u8; 7], Slot) + 'static) -> Result<Link> {
    let mut lit = crate::live_effects::LiveEffects::lit_mock()?;
    Ok(intercept(move |endpoint, d| {
        assert_eq!(d[88], checksum(d));
        let (slots, slot) = before(d);
        endpoint.reply = match (d[6], d[7]) {
            (0, 0xbf) => response(d, &slots),
            (5, 0x84) => response(d, &[slot.id]),
            (5, 0x88) => response(d, &header_page(d, &slot)),
            _ => {
                lit.io.send(d)?;
                lit.io.recv()?.to_vec()
            }
        };
        Ok(())
    }))
}

pub fn receiver(pid: u16, slots: [u8; 7]) -> Link {
    if crate::pairing::original::host(pid) {
        let class = if crate::pairing::keyboard(pid) { 2 } else { 1 };
        let [hi, lo] = pid.to_be_bytes();
        let mut link = intercept(move |endpoint, d| {
            assert_eq!(d[1] & 0xe0, if class == 2 { 0x80 } else { 0 });
            endpoint.reply = match (d[6], d[7]) {
                (0, 0xbf) => response(d, &slots),
                (0, 0xc5) => response(d, &[class, hi, lo]),
                _ => panic!("Unexpected bundled receiver command"),
            };
            Ok(())
        });
        link.pid = pid;
        return link;
    }
    if pid != crate::pairing::HYPERPOLLING {
        return Link { pid, ..dock(slots) };
    }
    let keyboard = slots[1..]
        .chunks_exact(3)
        .any(|s| crate::pairing::keyboard(u16::from_be_bytes([s[1], s[2]])));
    let major = if keyboard { 3 } else { 2 };
    let mut link = intercept(move |endpoint, d| {
        assert_eq!(d[1], BASE);
        endpoint.reply = match (d[6], d[7]) {
            (0, 0xbf) => response(d, &slots),
            (0, 0x87) => response(d, &[major, 1, 0, 0, major, 1, 0, 0]),
            _ => panic!("Unexpected HyperPolling command"),
        };
        Ok(())
    });
    link.pid = pid;
    link
}

pub fn dock(slots: [u8; 7]) -> Link {
    Link {
        pid: DOCK,
        io: Box::new(Mouse {
            slots: Some(slots),
            ..Default::default()
        }),
    }
}
#[test]
fn full_threshold_range_and_local_cap_are_independent() {
    let mut link = mock(false);
    let mut p = Profile {
        low: 25,
        eco: true,
        ..Profile::default()
    };
    link.apply(Area::Power, &p).unwrap();
    assert_eq!(link.get(7, 1, 1, &[]).unwrap(), [64]);
    for low in (5..=100).step_by(5) {
        p.low = low;
        link.apply(Area::Power, &p).unwrap();
        let data = link.get(7, 1, 1, &[]).unwrap();
        assert_eq!(u16::from(data[0]) * 100 / 255, u16::from(low));
    }
    p.low = 85;
    link.apply(Area::Power, &p).unwrap();
    assert_eq!(link.snapshot(false).unwrap().profile.low, 85);
    assert_eq!(
        p.desired(Some(80), crate::catalog::Charge::Known(false), false, ""),
        Some(125)
    );
    assert_eq!(
        p.desired(Some(80), crate::catalog::Charge::Known(true), false, ""),
        Some(p.hz)
    );
    assert_eq!(
        p.desired(Some(90), crate::catalog::Charge::Known(false), false, ""),
        Some(p.hz)
    );
    p.low = 101;
    assert!(link.apply(Area::Power, &p).is_err());
}
#[test]
fn profile_write_and_readback() {
    let mut l = mock(false);
    let mut p = Profile {
        reel: true,
        sensitivity: 3,
        mode: 2,
        enabled: 6,
        hz: 8000,
        accel: true,
        sleep: 600,
        low: 20,
        ..Profile::default()
    };
    p.stages[2] = [30000, 50000];
    p.lights.insert(4, Light::default());
    p.lights.insert(
        15,
        Light {
            effect: 6,
            ..Light::default()
        },
    );
    p.maps.insert(320, Binding::new(ActionKind::HyperShift));
    l.apply(Area::All, &p).unwrap();
    let state = l.snapshot(true).unwrap();
    assert_eq!(state.hz, Some(8000));
    assert_eq!(state.dpi, [30000, 50000]);
    assert_eq!(state.profile.stages, p.stages);
    assert_eq!(state.profile.mode, 2);
    assert!(state.profile.reel && state.profile.accel);
    assert_eq!(state.profile.low, 20);
    assert_eq!(state.profile.sleep, 600);
    assert_eq!(state.profile.lights[&15], p.lights[&15]);
    assert_eq!(state.profile.lights[&4], p.lights[&4]);
    assert_eq!(
        state.bindings[&320],
        Binding::new(ActionKind::HyperShift).encode().unwrap()
    );
    assert_ne!(state.bindings[&320], state.bindings[&64]);
}
#[test]
fn rollback_after_failed_button_write() {
    let mut l = mock(true);
    let mut p = Profile::default();
    let baseline = l.snapshot(true).unwrap().bindings;
    for k in [64, 65] {
        p.maps.insert(k, Binding::new(ActionKind::DoubleClick));
    }
    assert!(l.apply(Area::Keys, &p).is_err());
    assert_eq!(l.snapshot(true).unwrap().bindings, baseline);
}

#[test]
fn top_button_profile_cycle_uses_ten_bytes_and_survives_a_lost_ack() {
    for pid in [DOCK, WIRED, DONGLE] {
        let mut wrote = false;
        let mut l = intercept(move |m, d| {
            if d[6] == 2 && d[7] & 0x7f == 12 {
                assert_eq!(d[5], 10);
                assert_eq!(d[8..11], [0, 128, 0]);
                m.keys.entry((0, 128, 0)).or_insert_with(|| vec![0; 7]);
            }
            full_inventory(m, d)?;
            if d[6..8] == [2, 12] {
                assert!(!wrote, "Retried a SET without a matching reply");
                wrote = true;
                assert_eq!(d[11..18], [7, 1, 4, 0, 0, 0, 0]);
                m.reply.fill(0); // The mouse accepted the command, the receiver lost the ACK.
            }
            Ok(())
        });
        l.pid = pid;
        let mut p = Profile::default();
        let mut cycle = Binding::new(ActionKind::Profile);
        cycle.value = 4;
        p.maps.insert(128, cycle);
        l.apply(Area::Keys, &p).unwrap();
        assert_eq!(l.key(0, 128).unwrap(), [7, 1, 4, 0, 0, 0, 0]);
    }
}

#[test]
fn rejected_button_cannot_claim_a_matching_change_by_another_editor() -> Result<()> {
    for status in [3, 4, 5] {
        let mut l = intercept(move |m, d| {
            full_inventory(m, d)?;
            if d[6..8] == [2, 12] {
                // A different editor applied the same binding. Only a
                // genuine timeout allows our command to use that readback.
                m.reply[0] = status;
            }
            Ok(())
        });
        let mut p = Profile::default();
        p.maps.insert(64, Binding::new(ActionKind::DoubleClick));
        assert_eq!(
            l.apply(Area::Keys, &p).is_ok(),
            status == 4,
            "status {status}"
        );
        assert_eq!(l.key(0, 64)?, p.maps[&64].encode()?);
    }
    Ok(())
}

#[test]
fn unconfirmed_assignment_does_not_trigger_a_second_write() {
    let mut attempted = false;
    let mut l = intercept(move |m, d| {
        if d[6..8] == [2, 12] {
            assert!(!attempted, "An unconfirmed button was overwritten");
            attempted = true;
            bail!("No matching reply to 1F 02/0C");
        }
        m.send(d)
    });
    let mut p = Profile::default();
    p.maps.insert(64, Binding::new(ActionKind::DoubleClick));
    let error = l.apply(Area::Keys, &p).unwrap_err().to_string();
    assert!(error.contains("No matching reply"), "{error}");
    assert!(error.contains("previous assignment"), "{error}");
}

#[test]
fn assignment_rollback_skips_external_changes_and_switched_profiles() {
    for switched in [false, true] {
        let mut wrote = false;
        let mut interrupted = false;
        let mut l = intercept(move |m, d| {
            if d[6..8] == [2, 12] {
                assert!(!wrote, "Unexpected rollback or stale assignment");
                assert_eq!(d[9], 64);
                wrote = true;
            }
            if wrote && d[6..8] == [2, 140] && d[9] == 65 {
                interrupted = true;
                if !switched {
                    m.keys.insert((0, 64, 0), vec![1, 1, 5, 0, 0, 0, 0]);
                }
                bail!("Second button changed");
            }
            m.send(d)?;
            if interrupted && switched && d[6..8] == [5, 132] {
                m.reply[8] = 2;
                m.reply[88] = checksum(&m.reply);
            }
            Ok(())
        });
        let mut p = Profile::default();
        for key in [64, 65] {
            p.maps.insert(key, Binding::new(ActionKind::DoubleClick));
        }
        let error = l.apply(Area::Keys, &p).unwrap_err().to_string();
        assert!(error.contains("Could not restore button 64"), "{error}");
    }
}

#[test]
fn macro_pages_round_trip() {
    let mut l = intercept(full_inventory);
    let mut seq = Sequence::default();
    for _ in 0..40 {
        seq.steps
            .extend([Step::Down(4), Step::Delay(300), Step::Up(4)]);
    }
    let id = l.upload(&seq).unwrap();
    assert_eq!(l.macro_ids().unwrap(), vec![id]);
    assert_eq!(l.read_macro(id).unwrap(), seq);
    let ticket = l.prepare_delete(id).unwrap();
    l.delete_macro(&ticket).unwrap();
    assert!(l.macro_ids().unwrap().is_empty())
}
#[test]
fn no_writes_to_another_mouse() {
    let mut l = Link {
        pid: DOCK,
        io: Box::new(Mouse {
            paired: 0x00a8,
            ..Default::default()
        }),
    };
    let rate = l.polling().unwrap();
    assert!(l.set_rate(rate, 500).is_err());
    assert_eq!(l.polling().unwrap().hz, 1000);
}

#[test]
fn dock_polling_requires_a_complete_live_reply_before_changing_rates() -> Result<()> {
    // The V2 dock capture returns [0, 1] at 8 kHz. An equally valid
    // divisor from another selector is not a live report.
    for (len, echo) in [(1, 0), (2, 1), (3, 0)] {
        let mut first = true;
        let mut l = intercept(move |m, d| {
            assert!(d[7] >= 128, "Unexpected polling write");
            m.send(d)?;
            if d[6..8] == [0, 0xc0] {
                assert_eq!(d[5..10], [2, 0, 0xc0, 0, 0]);
                if !first {
                    m.reply[5] = len;
                    m.reply[8] = echo;
                }
                m.reply[9] = 1;
                m.reply[88] = checksum(&m.reply);
                first = false;
            }
            Ok(())
        });
        let before = l.polling()?;
        assert_eq!(before.hz, 8000);
        assert!(l.set_rate(before, 1000).is_err());
    }
    Ok(())
}

#[test]
fn dock_desktop_rate_survives_reload_and_temporary_overrides() -> Result<()> {
    use crate::device::{EditTarget, Fields};
    use std::{cell::RefCell, rc::Rc};

    // 00F1 with two occupied slots. The live selector reported 8 kHz after
    // reconnect even though both slots still returned a divisor of eight.
    for (live, saved, expected) in [
        (1, 8, vec![[2, 1], [0, 8], [0, 1]]),
        (8, 8, vec![[0, 1], [2, 1]]),
        (8, 1, vec![[0, 1]]),
        (1, 1, vec![]),
    ] {
        let writes = Rc::new(RefCell::new(Vec::new()));
        let sent = writes.clone();
        let mut link = intercept(move |m, d| {
            for (id, divisor) in [(0, live), (2, saved)] {
                m.values
                    .entry((MOUSE, 0, 64, vec![id]))
                    .or_insert(vec![id, divisor]);
            }
            if d[7] < 128 {
                assert_eq!((d[1], d[5], d[6], d[7]), (MOUSE, 2, 0, 0x40));
                sent.borrow_mut().push([d[8], d[9]]);
            }
            m.send(d)?;
            if d[6] != 5 {
                return Ok(());
            }
            m.reply[5] = 1;
            match (d[6], d[7]) {
                (5, 0x84) => m.reply[8] = 2,
                (5, 0x8a) => m.reply[8] = 5,
                (5, 0x80) => m.reply[8] = 2,
                (5, 0x81) => {
                    m.reply[5] = 3;
                    m.reply[8..11].copy_from_slice(&[5, 1, 2]);
                }
                (5, 0x88) => {
                    m.reply[5] = d[5];
                    m.reply[8..11].copy_from_slice(&d[8..11]);
                    if d[10] == 0 {
                        m.reply[13] = 23;
                        m.reply[29..33].copy_from_slice(b"Work");
                    }
                }
                _ => panic!("Unexpected profile query {:?}", d[7]),
            }
            m.reply[88] = checksum(&m.reply);
            Ok(())
        });
        let s = link.snapshot(false)?;
        assert_eq!(s.hz, Some(8000 / u16::from(live)));
        assert_eq!(s.stored_hz, Some(8000 / u16::from(saved)));
        let target = EditTarget::Stored(s.active_key().unwrap());
        let p = Profile {
            hz: 8000,
            ..Profile::default()
        };
        let fields = Fields {
            rate: true,
            stored_hz: s.stored_hz,
            ..Fields::default()
        };
        for baseline in [None, Some(4000)] {
            let changed = Fields {
                stored_hz: baseline,
                ..fields
            };
            assert!(
                link.prepare_edit(Area::Sensor, &p, changed, DOCK, &target)
                    .is_err()
            );
        }
        let check = link.prepare_edit(Area::Sensor, &p, fields, DOCK, &target)?;
        assert!(writes.borrow().is_empty());
        link.apply_prepared(check, &p)?;
        assert_eq!(*writes.borrow(), expected);
        let s = link.snapshot(false)?;
        assert_eq!((s.hz, s.stored_hz), (Some(8000), Some(8000)));
        let rate = link.polling()?;
        let key = s.active_key().unwrap();
        let mut stale = key.clone();
        stale.id = 1;
        writes.borrow_mut().clear();
        assert!(link.restart_receiver(rate, &stale).is_err());
        assert!(writes.borrow().is_empty());
        assert_eq!(link.restart_receiver(rate, &key)?, rate);
        assert_eq!(*writes.borrow(), [[0, 8], [0, 1]]);
        link.set_rate(rate, 500)?;
        assert!(link.restart_receiver(rate, &key).is_err());
        assert_eq!(writes.borrow().len(), 3);
        let s = link.snapshot(false)?;
        assert_eq!((s.hz, s.stored_hz), (Some(500), Some(8000)));
        assert_eq!(link.get(0, 0x40, 2, &[1])?, [1, 8]);
        assert_eq!(writes.borrow().last(), Some(&[0, 16]));
    }
    Ok(())
}

#[test]
fn receiver_restart_never_retries_either_step_or_changes_a_profile_after_lost_ack() -> Result<()> {
    use std::{cell::RefCell, rc::Rc};
    for failed in [8, 1] {
        for accepted in [false, true] {
            let writes = Rc::new(RefCell::new(Vec::new()));
            let sent = writes.clone();
            let mut link = intercept(move |m, d| {
                for key in [0, 1] {
                    m.values
                        .entry((MOUSE, 0, 64, vec![key]))
                        .or_insert(vec![key, 1]);
                }
                if d[7] < 128 {
                    assert_eq!(d[6..9], [0, 64, 0]);
                    sent.borrow_mut().push(d[9]);
                    if d[9] == failed {
                        if accepted {
                            m.send(d)?;
                        }
                        bail!("Lost polling reply");
                    }
                }
                m.send(d)
            });
            let before = link.polling()?;
            let key = link.mouse_key(1)?;
            let error = link.restart_receiver(before, &key).unwrap_err();
            let hz = if (failed == 8) == accepted {
                1000
            } else {
                8000
            };
            assert!(format!("{error:#}").contains(&format!("now reads {hz} Hz")));
            assert_eq!(link.polling()?.hz, hz);
            assert_eq!(link.snapshot(false)?.stored_hz, Some(8000));
            assert_eq!(
                *writes.borrow(),
                if failed == 8 { vec![8] } else { vec![8, 1] }
            );
        }
    }
    Ok(())
}
#[test]
fn dedicated_polling_lost_ack_checks_once_without_another_set() -> Result<()> {
    for pid in [WIRED, DONGLE, DOCK] {
        let mut sent = false;
        let mut l = intercept(move |m, d| {
            m.send(d)?;
            if d[6..8] == [0, 0x40] || d[6..8] == [0, 0x0e] {
                assert!(!sent);
                sent = true;
                bail!("Simulated lost acknowledgment")
            }
            Ok(())
        });
        l.pid = pid;
        let before = l.polling()?;
        let error = l.set_rate(before, 500).unwrap_err();
        assert!(error.to_string().contains("now reads 500 Hz"));
    }
    Ok(())
}
#[test]
fn truncated_saved_dpi_blocks_even_the_stage_write() {
    let mut link = intercept(|m, d| {
        assert!(
            d[7] >= 128,
            "Changed stages without verifying the saved DPI"
        );
        m.send(d)?;
        if d[6..9] == [4, 0x85, 1] {
            m.reply[5] = 5;
            m.reply[88] = checksum(&m.reply);
        }
        Ok(())
    });
    let error = link.apply(Area::Sensor, &Profile::default()).unwrap_err();
    assert!(error.to_string().contains("Invalid onboard DPI response"));
}

#[test]
fn invalid_current_dpi_never_triggers_a_live_write() {
    for invalid in [
        vec![0],
        vec![0, 3, 32, 0],
        vec![0, 3, 32, 0, 0],
        vec![0, 255, 255, 3, 32],
    ] {
        let mut stages_read = false;
        let mut l = intercept(move |m, d| {
            assert!(d[7] >= 128, "Unexpected write after a malformed DPI read");
            m.send(d)?;
            if d[6..8] == [4, 0x86] {
                stages_read = true;
            } else if stages_read && d[6..8] == [4, 0x85] {
                m.reply[5] = invalid.len() as u8;
                m.reply[8..8 + invalid.len()].copy_from_slice(&invalid);
                m.reply[88] = checksum(&m.reply);
            }
            Ok(())
        });
        let p = Profile {
            stages: vec![[800; 2]],
            active: 0,
            ..Profile::default()
        };
        let err = l.apply(Area::Sensor, &p).unwrap_err().to_string();
        assert!(
            err.contains("Short device reply") || err.contains("Invalid sensor DPI"),
            "{err}"
        );
    }
}

#[test]
fn delete_rechecks_known_references_after_the_confirmation_prompt() {
    use std::{cell::Cell, rc::Rc};
    let fail = Rc::new(Cell::new(false));
    let fault = fail.clone();
    let mut l = intercept(move |m, d| {
        assert_ne!(d[6..8], [6, 3], "Unconfirmed delete");
        if d[6..8] == [2, 140] && fault.get() {
            bail!("Assignment no longer readable");
        }
        full_inventory(m, d)
    });
    let seq = example_macro();
    let id = l.upload(&seq).unwrap();
    let ticket = l.prepare_delete(id).unwrap();
    assert_eq!(ticket.references, Some(0));
    fail.set(true);
    assert!(l.delete_macro(&ticket).is_err());
    fail.set(false);
    let mut p = Profile::default();
    let mut bind = Binding::new(ActionKind::MacroRepeat);
    bind.value = id;
    p.maps.insert(64, bind);
    p.macro_names.insert(64, seq.name.clone());
    l.apply(Area::Keys, &p).unwrap();
    assert!(l.delete_macro(&ticket).is_err());
    assert_eq!(l.read_macro(id).unwrap(), seq);
}

#[test]
fn macro_storage_separates_recyclable_bytes_and_pins_dependencies_without_writing() -> Result<()> {
    let mut l = intercept(|m, d| {
        assert!(d[7] >= 128);
        if d[6] == 6 {
            assert!(matches!(d[7], 128 | 139 | 142));
        }
        full_inventory(m, d)?;
        match (d[6], d[7]) {
            (6, 142) => {
                m.reply[14..18].copy_from_slice(&512u32.to_be_bytes());
                m.reply[18..22].copy_from_slice(&2048u32.to_be_bytes());
            }
            (2, 140) if matches!(d[8], 0 | 2 | 5) && d[9] == 64 && d[10] == 1 => {
                m.reply[11..18].copy_from_slice(&[3, 3, 0, 1, 1, 0, 0]);
            }
            _ => (),
        }
        m.reply[88] = checksum(&m.reply);
        Ok(())
    });
    let report = l.macro_storage()?;
    assert_eq!(report.memory.available, 512);
    assert_eq!(report.memory.recyclable, Some(2048));
    assert!(report.ids.is_empty());
    assert_eq!(report.free_ids(), Some(99));
    assert_eq!(report.references, Ok([(1, [0, 2, 5].into())].into()));
    Ok(())
}

#[test]
fn macro_storage_refuses_changed_capacity() {
    let mut bytes = 512u32;
    let mut l = intercept(move |m, d| {
        assert!(d[7] >= 128);
        full_inventory(m, d)?;
        if d[6..8] == [6, 142] {
            m.reply[14..18].copy_from_slice(&bytes.to_be_bytes());
            bytes += 256;
            m.reply[88] = checksum(&m.reply);
        }
        Ok(())
    });
    assert!(
        l.macro_storage()
            .unwrap_err()
            .to_string()
            .contains("inventory changed")
    );
}

#[test]
fn deleted_macro_is_not_reused_while_any_button_still_references_it() {
    let mut l = intercept(full_inventory);
    let seq = Sequence {
        name: "Named action · a name long enough for the second metadata page".into(),
        steps: vec![Step::Down(4), Step::Delay(2), Step::Up(4)],
    };
    let id = l.upload(&seq).unwrap();
    let mut p = Profile::default();
    let mut bind = Binding::new(ActionKind::MacroRepeat);
    bind.value = id;
    p.maps.insert(64, bind);
    p.macro_names.insert(64, seq.name.clone());
    l.apply(Area::Keys, &p).unwrap();
    let state = l.snapshot(true).unwrap();
    assert_eq!(state.macro_label(id), seq.name);
    assert!(describe(&state.bindings[&64], |v| state.macro_label(v)).starts_with(&seq.name));
    let ticket = l.prepare_delete(id).unwrap();
    assert_eq!(ticket.references, Some(1));
    l.delete_macro(&ticket).unwrap();
    assert_ne!(
        id,
        l.upload(&Sequence {
            name: "Other".into(),
            ..seq
        })
        .unwrap()
    );
    assert!(
        l.apply(Area::Keys, &p)
            .unwrap_err()
            .to_string()
            .contains("missing from the mouse")
    );
}

#[test]
fn local_profile_resolves_by_name_and_contents_before_writing() {
    let mut device = intercept(full_inventory);
    let seq = Sequence {
        name: "A".into(),
        steps: vec![Step::Down(4), Step::Up(4)],
    };
    let mut p = Profile::default();
    p.maps.insert(
        64,
        Binding {
            kind: ActionKind::MacroRepeat,
            value: 0,
            ..Binding::default()
        },
    );
    p.macro_names.insert(64, seq.name.clone());
    assert!(device.apply(Area::All, &p).is_err());
    assert!(device.resolve_macros(&mut p, &[]).is_err());
    assert!(device.macro_ids().unwrap().is_empty());
    let mut first = p.clone();
    device
        .resolve_macros(&mut first, std::slice::from_ref(&seq))
        .unwrap();
    device.apply(Area::Keys, &first).unwrap();
    assert_eq!(first.maps[&64].value, 1);
    let mut conflict = seq.clone();
    conflict.steps.push(Step::Delay(10));
    assert!(device.resolve_macros(&mut p, &[conflict]).is_err());
    assert_eq!(p.maps[&64].value, 0);
    device.resolve_macros(&mut p, &[seq]).unwrap();
    assert_eq!(device.macro_ids().unwrap(), vec![1]);
    assert_eq!(p, first);
}
#[test]
fn v2_preview_cannot_write_and_dock_only_writes_zone_15() {
    let mut l = mock(false);
    let mut p = Profile {
        target: Target::V2,
        ..Default::default()
    };
    assert!(l.apply(Area::All, &p).is_err());
    p.target = Target::Dock;
    p.lights.insert(15, Light::default());
    assert!(l.apply(Area::All, &p).is_err());
    l.apply(Area::Lights, &p).unwrap();
    p.lights.insert(4, Light::default());
    assert!(l.apply(Area::Lights, &p).is_err());
}

#[test]
fn native_dimming_and_breathing_round_trip() {
    let mut l = mock(false);
    let mut p = Profile::default();
    for (dim, percent) in [(true, 0), (true, 1), (true, 2), (false, 2)] {
        p.options.dim = dim;
        p.options.percent = percent;
        let a = Light {
            disabled: !dim,
            effect: 2,
            random: true,
            ..Default::default()
        };
        p.lights.insert(4, a);
        l.apply(Area::Lights, &p).unwrap();
        let s = l.snapshot(false).unwrap();
        assert_eq!(s.native_dim, Some((dim, percent)));
        assert!(a.matches_device(&s.profile.lights[&4]));
        assert_eq!(
            l.get(7, 0x13, 3, &[1]).unwrap(),
            [1, u8::from(dim), 2 - percent as u8]
        );
    }
}
#[test]
fn wired_profile_uses_its_own_rates() {
    let mut p = Profile {
        hz: 2000,
        game_hz: 8000,
        smart: true,
        wired_rates: Some([500, 1000]),
        ..Profile::default()
    };
    assert!(p.validate(route(WIRED)).is_ok());
    *p.edit_rate(WIRED, false) = 125;
    assert_eq!(p.rates(DOCK), [2000, 8000]);
    let mut l = mock(false);
    l.pid = WIRED;
    l.apply(Area::Sensor, &p).unwrap();
    assert_eq!(l.polling().unwrap().hz, 125);
}
#[test]
fn tracking_switch_remembers_both_modes() {
    let mut p = Profile::default();
    p.tracking.lift = 100;
    p.switch_tracking(true);
    assert_eq!(p.tracking.label(), "Lift-off 13 · Landing 12");
    p.tracking.land = 25;
    p.switch_tracking(false);
    assert_eq!(p.tracking.label(), "High");
    p.switch_tracking(true);
    assert_eq!(p.tracking.land, 25);
}

#[test]
fn dedicated_control_reads_are_scoped_and_skip_assignments() -> Result<()> {
    for r in ROUTES {
        let mut link = intercept(|mouse, d| {
            assert!(d[7] >= 0x80, "Unexpected SET");
            assert!(
                !matches!(d[6], 2 | 6),
                "Unexpected assignment or macro read"
            );
            mouse.reply = match (d[6], d[7]) {
                (11, 0x80) => response(d, &[1, 4]),
                (11, 0x83) => response(d, &[0, 4, 1]),
                (11, 0x8b) => response(d, &[0, 4, 1, 2]),
                _ => return mouse.send(d),
            };
            Ok(())
        });
        link.pid = r.id;
        let result = link.mouse_diagnostic()?;
        for value in ["Active slot  1", "DPI  800 x 800", "Smart Tracking  High"] {
            assert!(result.contains(value), "{result}");
        }
    }

    assert!(dock([1, 0, 0, 0, 0, 0, 0]).mouse_diagnostic().is_err());
    let mut checked = false;
    let link = intercept(move |mouse, d| {
        if (d[6], d[7]) == (5, 0x84) && std::mem::replace(&mut checked, true) {
            mouse.reply = response(d, &[2]);
            return Ok(());
        }
        mouse.send(d)
    });
    assert!(link.mouse_diagnostic().is_err());
    Ok(())
}

#[test]
fn only_one_declared_slot_byte_can_authorize_a_mouse_edit() {
    for route in ROUTES {
        for (payload, expected) in [
            (&[1][..], Some(1)),
            (&[5], Some(5)),
            (&[], None),
            (&[0], None),
            (&[6], None),
            (&[1, 2], None),
            (&[1, 0], None),
            (&[5; 80], None),
        ] {
            let mut link = intercept(move |m, d| {
                assert!(d[7] >= 0x80, "Unexpected SET during preflight");
                if (d[6], d[7]) == (5, 0x84) {
                    assert_eq!((d[1], d[5]), (MOUSE, 1));
                    m.reply = response(d, payload);
                    if payload.len() == 1 {
                        // Legacy HID padding outside the declared field is irrelevant.
                        m.reply[9] = 0xff;
                        m.reply[88] = checksum(&m.reply);
                    }
                    return Ok(());
                }
                m.send(d)
            });
            link.pid = route.id;
            let prepared = link.prepare_apply(Area::Keys, &Profile::default());
            if expected.is_some() {
                assert_eq!(prepared.unwrap().slot, expected, "{:04X}", route.id);
            } else {
                assert!(prepared.is_err(), "{:04X} {payload:?}", route.id);
            }
        }
    }
}

// Intercept a simulated transfer at either side of the write, including
// a missing acknowledgement after firmware has applied a command.
fn intercept<F: FnMut(&mut Mouse, &[u8; 90]) -> Result<()> + 'static>(hook: F) -> Link {
    struct Endpoint<F>(Mouse, F);
    impl<F: FnMut(&mut Mouse, &[u8; 90]) -> Result<()>> Transport for Endpoint<F> {
        fn send(&mut self, d: &[u8; 90]) -> Result<()> {
            self.1(&mut self.0, d)
        }
        fn recv(&mut self) -> Result<[u8; 90]> {
            self.0.recv()
        }
    }
    Link {
        pid: DOCK,
        io: Box::new(Endpoint(
            Mouse {
                paired: DONGLE,
                ..Default::default()
            },
            hook,
        )),
    }
}

/// Allow live brightness only. Check the base and child addresses even
/// when both devices are in the same physical dock.
#[cfg(test)]
pub(crate) fn lighting_dock(
    state: impl Fn() -> (bool, bool, u8) + 'static,
    written: impl FnMut(u8, u8) -> Result<()> + 'static,
) -> Link {
    charging_dock(
        move || {
            let (awake, contact, slot) = state();
            (awake, contact, contact.into(), slot)
        },
        false,
        written,
    )
}

#[cfg(test)]
pub(crate) fn charging_dock(
    state: impl Fn() -> (bool, bool, u8, u8) + 'static,
    idle_sensor: bool,
    mut written: impl FnMut(u8, u8) -> Result<()> + 'static,
) -> Link {
    intercept(move |mouse, d| {
        let (awake, contact, charge, slot) = state();
        let [hi, lo] = DONGLE.to_be_bytes();
        mouse.slots = Some([2, u8::from(awake), hi, lo, 0, 255, 255]);
        mouse.send(d)?;
        match (d[6], d[7]) {
            (0, 0xbb) => mouse.reply = response(d, &[contact.into()]),
            (7, 0x84) => {
                assert_eq!((d[1], d[5], d[8]), (MOUSE, 2, 0));
                mouse.reply = response(d, &[0, charge])
            }
            (4, 0x85) => {
                assert!(awake && !contact, "The sensor is asleep");
                if idle_sensor {
                    mouse.reply = response(d, &[0; 7]);
                }
            }
            (5, 0x84) => {
                assert!(
                    awake || contact || matches!(charge, 1 | 4 | 5),
                    "No mouse profile available"
                );
                mouse.reply = response(d, &[slot]);
            }
            (15, 4) => {
                assert_eq!(d[8], 0, "Stored brightness changed");
                assert_eq!(d[1], if d[9] == DOCK_ZONE { BASE } else { MOUSE });
                written(d[9], d[10])?;
            }
            _ => assert!(d[7] >= 0x80, "Unexpected write"),
        }
        Ok(())
    })
}

#[test]
fn charging_sleep_blanks_only_a_verified_live_mouse_effect_and_yields_on_wake() -> Result<()> {
    use crate::lighting::{Lighting, PowerEvent};
    use std::{
        cell::{Cell, RefCell},
        rc::Rc,
    };
    let blue = Light {
        effect: 1,
        rgb: [0, 0, 252],
        ..Light::default()
    };
    let before = crate::device::effect_data(0, 4, blue);
    let off = vec![0, 4, 0, 0, 0, 0];
    for case in [
        "charging",
        "contact delayed",
        "charge lost",
        "charge unknown",
        "lost ack",
        "refused",
        "refused restore",
        "changed",
        "external",
        "slot",
        "reused slot",
        "unplugged",
        "unknown",
        "no contact",
    ] {
        let writes = Rc::new(RefCell::new(Vec::new()));
        let observed = writes.clone();
        let wake = Rc::new(Cell::new(false));
        let awake = wake.clone();
        let mut initial = Some(match case {
            "unknown" => vec![0, 4, 8, 0, 0, 0],
            "changed" => vec![0, 4, 1, 0, 0, 1, 5, 5, 5],
            _ => before.clone(),
        });
        let mut charge_reads = 0;
        let mut l = intercept(move |mouse, d| {
            if let Some(effect) = initial.take() {
                mouse.values.insert((MOUSE, 15, 2, vec![0, 4]), effect);
            }
            if awake.get() && case == "external" {
                mouse
                    .values
                    .insert((MOUSE, 15, 2, vec![0, 4]), vec![0, 4, 1, 0, 0, 1, 8, 9, 10]);
            }
            let contact = match case {
                "no contact" | "contact delayed" | "charge lost" | "charge unknown" => false,
                "unplugged" => !awake.get(),
                _ => true,
            };
            if (case == "refused" || case == "refused restore" && awake.get()) && d[6..8] == [15, 2]
            {
                observed
                    .borrow_mut()
                    .push(d[8..8 + usize::from(d[5])].to_vec());
                bail!("Effect unavailable while charging")
            }
            mouse.send(d)?;
            match (d[6], d[7]) {
                (0, 0xbb) => mouse.reply = response(d, &[contact.into()]),
                (7, 0x84) => {
                    charge_reads += 1;
                    let charge = match case {
                        "contact delayed" => 1,
                        "charge lost" => u8::from(charge_reads == 1),
                        "charge unknown" => 255,
                        _ => contact.into(),
                    };
                    mouse.reply = response(d, &[0, charge]);
                }
                (5, 0x84) if case == "slot" && awake.get() => mouse.reply = response(d, &[2]),
                (5, 0x84) if case == "reused slot" => mouse.reply = response(d, &[2]),
                (5, 0x88) if case == "reused slot" => {
                    let key = Slot {
                        id: 2,
                        label: "Work".into(),
                        identity: Some([if awake.get() { 5 } else { 3 }; 16]),
                    };
                    mouse.reply = response(d, &header_page(d, &key));
                }
                (15, 4 | 2) => {
                    assert!(
                        !awake.get() || !matches!(case, "reused slot" | "slot"),
                        "new profile received a SET"
                    );
                    assert_eq!((d[1], d[8]), (MOUSE, 0));
                    assert!(d[9] == 4 || (d[9] == 5 && d[7] == 4));
                    if d[7] == 2 {
                        observed
                            .borrow_mut()
                            .push(d[8..8 + usize::from(d[5])].to_vec());
                        if case == "lost ack" {
                            bail!("Missing reply")
                        }
                    }
                }
                _ => assert!(d[7] >= 128),
            }
            Ok(())
        });
        let mut rules = Lighting::default();
        rules.enable(
            &mut l,
            &Profile {
                target: Target::Mouse,
                options: LightOptions {
                    sleep_off: true,
                    ..Default::default()
                },
                // The thumb grid has no charging override. Its brightness
                // must still recover if the logo's effect changes.
                lights: [(4, blue), (5, Light { effect: 0, ..blue })].into(),
                ..Default::default()
            },
        )?;
        for attempt in 0..2 {
            rules.power_event(&mut l, PowerEvent::Sleep, |_, _| Ok(()))?;
            if attempt == 0 {
                let check = rules.before_sleep().unwrap();
                assert_eq!(check.zero_levels, Some(2), "{case}");
                assert_eq!(
                    check.charging,
                    !matches!(case, "no contact" | "charge unknown" | "charge lost"),
                    "{case}"
                );
                let sent = !matches!(
                    case,
                    "unknown" | "changed" | "no contact" | "charge unknown" | "charge lost"
                );
                assert_eq!(check.attempted, usize::from(sent), "{case}");
                assert_eq!(
                    check.confirmed,
                    usize::from(sent && case != "refused"),
                    "{case}"
                );
            }
            assert_eq!(
                crate::link::commands::BRIGHTNESS.read_on(&mut l, MOUSE, 3, &[0, 4])?,
                [0, 4, 0]
            );
        }
        let covers = !matches!(
            case,
            "unknown" | "changed" | "no contact" | "charge unknown" | "charge lost"
        );
        if covers {
            assert_eq!(&*writes.borrow(), std::slice::from_ref(&off), "{case}");
        } else {
            assert!(writes.borrow().is_empty(), "{case}");
        }
        wake.set(true);
        let result = rules.power_event(&mut l, PowerEvent::Wake, |_, _| Ok(()));
        assert_eq!(rules.before_sleep(), None);
        assert_eq!(
            crate::link::commands::BRIGHTNESS.read_on(&mut l, MOUSE, 3, &[0, 5])?,
            [
                0,
                5,
                if matches!(case, "slot" | "reused slot") {
                    0
                } else {
                    100
                }
            ],
            "{case}"
        );
        if matches!(
            case,
            "slot" | "reused slot" | "external" | "refused restore"
        ) {
            assert!(result.is_err());
            // stop() must not brighten an effect it no longer owns or
            // retry a restore whose outcome could not be established.
            assert_eq!(
                crate::link::commands::BRIGHTNESS.read_on(&mut l, MOUSE, 3, &[0, 4])?,
                [0, 4, 0],
                "{case}"
            );
            if case == "refused restore" {
                assert_eq!(&*writes.borrow(), &[off.clone(), before.clone()]);
            } else {
                assert_eq!(&*writes.borrow(), std::slice::from_ref(&off));
            }
            continue;
        } else {
            result?;
        }
        if covers && case != "refused" {
            assert_eq!(&*writes.borrow(), &[off.clone(), before.clone()], "{case}");
            let (current, raw) = l.read_light_raw(4, 0)?;
            assert!(blue.matches_effect(&current));
            assert_eq!(raw, 100);
        } else {
            assert_eq!(writes.borrow().len(), usize::from(covers), "{case}");
            assert_eq!(
                crate::link::commands::BRIGHTNESS.read_on(&mut l, MOUSE, 3, &[0, 4])?,
                [0, 4, 100]
            );
        }
    }
    Ok(())
}

/// Simulate the paired mouse reports independently of each other. Reject
/// writes and reads addressed to the base instead of the mouse.
pub fn power_reports(read: impl Fn() -> (u8, u8, u8) + 'static) -> Link {
    intercept(move |mouse, d| {
        assert!(d[7] & 0x80 != 0);
        mouse.send(d)?;
        let (level, charge, contact) = read();
        match (d[6], d[7]) {
            (0, 0xbb) => {
                assert_eq!(d[5], 1);
                mouse.reply[5] = 1;
                mouse.reply[8] = contact;
            }
            (7, 0x80 | 0x84) => {
                assert_eq!((d[5], d[8]), (2, 0));
                mouse.reply[9] = if d[7] == 0x80 { level } else { charge };
            }
            _ => return Ok(()),
        }
        assert_eq!(d[1], MOUSE);
        mouse.reply[88] = checksum(&mouse.reply);
        Ok(())
    })
}

#[test]
fn catalog_mouse_battery_preserves_levels_and_distinguishes_missing_status() {
    use crate::catalog::{Charge, Control, PRODUCTS, Session};
    for p in PRODUCTS
        .values()
        .filter(|p| p.family == "Mouse" && matches!(p.variant, "Main" | "Receiver"))
    {
        let Some(&Control::Battery(tx @ (0x1f | 0x3f | 0xff))) = p.battery_control() else {
            continue;
        };
        let sample = move |raw, status: Option<u8>| {
            let mut link = intercept(move |mouse, d| {
                assert_eq!(d[1], tx);
                assert_eq!(d[5..7], [2, 7]);
                assert_eq!(d[8..10], [0, 0]);
                let value = match d[7] {
                    0x80 => raw,
                    0x84 => {
                        status.ok_or_else(|| anyhow::anyhow!("Charge temporarily unavailable"))?
                    }
                    _ => panic!("unexpected battery command"),
                };
                mouse.reply = response(d, &[0, value]);
                Ok(())
            });
            link.pid = p.pid;
            with_control_links(vec![link], || {
                Session::default().battery(p.pid, &Default::default())
            })
            .unwrap()
        };
        let (level, charge) = sample(26, None);
        assert_eq!(level, 10, "{:04X}", p.pid);
        if charge == Charge::LevelOnly {
            assert_eq!(sample(254, Some(1)), (99, Charge::LevelOnly));
        } else {
            assert_eq!(charge, Charge::Unavailable);
            assert_eq!(sample(254, Some(4)), (99, Charge::Fast));
            assert_eq!(sample(255, Some(0)), (100, Charge::Known(false)));
        }
    }
}

#[test]
fn full_scale_and_charge_status_are_independent() {
    for (raw, status, expected) in [
        (255, 0, (100, false)),
        (255, 1, (100, true)),
        (254, 0, (99, false)),
        (128, 2, (50, false)),
        (128, 3, (50, false)),
        (128, 4, (50, true)),
        (128, 5, (50, true)),
        (128, 6, (50, false)),
        (0, 1, (0, true)),
    ] {
        let mut link = power_reports(move || (raw, status, 1));
        let (level, charge) = link.power().unwrap();
        assert_eq!((level, charge.active()), (expected.0, Some(expected.1)));
    }
    let mut invalid = power_reports(|| (255, 255, 2));
    assert_eq!(
        invalid.power().unwrap(),
        (100, crate::catalog::Charge::Unavailable)
    );
    assert!(invalid.charging().is_err());
    assert_eq!(invalid.on_dock(), None);
}

// A charging mouse that accepts one write. Vary the confirmation reads
// independently of preflight, counting from the first read after the write.
#[cfg(test)]
fn wheel_replies(op: u8, reply: impl Fn(usize, u8) -> Result<u8> + 'static) -> Link {
    let mut wrote = false;
    let mut reads = 0;
    intercept(move |mouse, d| {
        if d[7] < 128 {
            assert_eq!(d[6..8], [2, op]);
            assert!(!wrote, "Only confirmation reads should be retried");
            wrote = true;
        }
        mouse.send(d)?;
        if d[6..8] == [7, 0x84] {
            mouse.reply[9] = 1;
        } else if wrote && d[6..8] == [2, op | 128] {
            reads += 1;
            mouse.reply[9] = reply(reads, mouse.reply[9])?;
        } else {
            return Ok(());
        }
        mouse.reply[88] = checksum(&mouse.reply);
        Ok(())
    })
}

#[test]
fn dock_mode_mismatch_reports_both_modes_and_wake_hint() {
    let mut l = wheel_replies(0x30, |_, _| Ok(0));
    let p = Profile {
        mode: 1,
        ..Profile::default()
    };
    let reason = l.apply(Area::Wheel, &p).unwrap_err().to_string();
    for term in [
        "Requested Free-Spin",
        "reported Tactile",
        "charging pad",
        "wake",
    ] {
        assert!(reason.contains(term), "{reason}");
    }
}

#[test]
fn wired_mode_mismatch_omits_pad_hint() {
    let mut l = wheel_replies(0x30, |_, _| Ok(0));
    l.pid = WIRED;
    let p = Profile {
        mode: 2,
        ..Profile::default()
    };
    let reason = l.apply(Area::Wheel, &p).unwrap_err().to_string();
    assert!(reason.contains("Precision Tactile"), "{reason}");
    assert!(!reason.contains("charging pad"));
}

#[test]
fn dock_sensitivity_mismatch_identifies_the_setting_without_pad_hint() {
    let mut l = wheel_replies(0x23, |_, _| Ok(0));
    let reason = l
        .apply(Area::Wheel, &Profile::default())
        .unwrap_err()
        .to_string();
    assert!(reason.contains("Smart-Reel sensitivity"), "{reason}");
    assert!(reason.contains("level 3") && reason.contains("level 1"));
    assert!(!reason.contains("charging pad"));
}

#[test]
fn charging_mouse_can_confirm_free_spin_after_a_transient_read_failure() {
    let mut l = wheel_replies(0x30, |read, value| {
        if read == 1 {
            bail!("simulated transient read failure")
        }
        Ok(value)
    });
    let p = Profile {
        mode: 1,
        sensitivity: 0,
        speed: 0,
        ..Profile::default()
    };
    assert_eq!(l.power().unwrap().1.active(), Some(true));
    l.apply(Area::Wheel, &p).unwrap();
    assert_eq!(l.get(2, 0x30, 2, &[0]).unwrap(), [0, 1]);
}

#[test]
fn final_wheel_read_error_is_distinct_from_an_earlier_mismatch() {
    let mut l = wheel_replies(0x30, |read, _| {
        if read == 1 {
            return Ok(0);
        }
        bail!("simulated HID read failure")
    });
    let p = Profile {
        mode: 1,
        ..Profile::default()
    };
    let err = l.apply(Area::Wheel, &p).unwrap_err();
    let reason = format!("{err:#}");
    assert!(reason.contains("Could not read wheel mode"), "{reason}");
    assert!(reason.contains("simulated HID read failure"), "{reason}");
    assert!(!reason.contains("charging pad") && !reason.contains("reported Tactile"));
}

#[test]
fn failed_zone_read_blocks_every_stored_light_write() {
    for fault in [
        vec![],                 // transport failed
        vec![2, 4, 3, 0, 0, 0], // another slot
        vec![1, 5, 3, 0, 0, 0], // another zone
        vec![1, 4, 1, 0, 0, 0], // malformed known effect
        vec![1, 4, 9, 0, 0, 2], // missing both external colors
        vec![1, 4, 9, 0, 0, 3], // impossible color count
    ] {
        let mut l = intercept(move |mouse, d| {
            assert!(d[7] >= 128, "Unexpected write during preflight");
            mouse.send(d)?;
            if d[6..8] == [15, 0x82] && d[9] == 4 {
                if fault.is_empty() {
                    bail!("Lost HID connection")
                }
                mouse.reply[5] = fault.len() as u8;
                mouse.reply[8..8 + fault.len()].copy_from_slice(&fault);
                mouse.reply[88] = checksum(&mouse.reply);
            }
            Ok(())
        });
        let mut p = Profile::default();
        p.options.dim = false;
        p.lights.insert(1, Light::default());
        p.lights.insert(4, Light::default());
        assert!(l.apply(Area::Lights, &p).is_err());
    }
}

#[test]
fn external_lighting_requires_explicit_replacement_and_cannot_be_a_live_backup() {
    let mut l = mock(false);
    let mut p = l.snapshot(false).unwrap().profile;
    let next = Light::default();
    p.lights.clear();
    p.lights.insert(4, next);
    l.request(MOUSE, 15, 2, 6, &[1, 4, 9, 0, 0, 0]).unwrap();
    let err = l.apply(Area::All, &p).unwrap_err();
    assert!(err.to_string().contains("external effect"), "{err:#}");
    assert!(l.read_light(4, 1).is_err());
    l.apply(Area::Lights, &p).unwrap();
    assert!(next.matches_device(&l.read_light(4, 1).unwrap()));

    l.request(BASE, 15, 2, 6, &[0, 15, 9, 0, 0, 0]).unwrap();
    p.lights.clear();
    p.target = Target::Dock;
    p.lights.insert(
        15,
        Light {
            effect: 7,
            ..Light::default()
        },
    );
    let mut live = crate::live_effects::LiveEffects::default();
    assert!(live.start(&mut l, &p, Some(55)).is_err());
    assert!(l.read_light(15, 0).is_err());
}

#[test]
fn color_frame_checks_ownership_and_only_reads_back_changed_register() {
    use std::{cell::RefCell, rc::Rc};
    let seen = Rc::new(RefCell::new(vec![]));
    let trace = seen.clone();
    let mut l = intercept(move |mouse, d| {
        trace.borrow_mut().push((d[6], d[7]));
        mouse.send(d)
    });
    let mut p = Profile {
        target: Target::Dock,
        ..Default::default()
    };
    p.lights.insert(
        15,
        Light {
            effect: 7,
            level: 39,
            ..Light::default()
        },
    );
    let mut live = crate::live_effects::LiveEffects::default();
    live.start(&mut l, &p, Some(2)).unwrap();
    // A command or inventory change invalidates both identity reads.
    live.invalidate();
    seen.borrow_mut().clear();
    live.tick(&mut l, Some(99), &Default::default()).unwrap();
    assert_eq!(
        *seen.borrow(),
        [
            (0, 0xbf),
            (4, 0x85),
            (5, 0x84),
            (15, 0x84),
            (15, 0x82),
            (15, 2),
            (15, 0x82)
        ]
    );
    // A frame on the same session still checks the physical slot and both
    // live registers. The previous frame's identity reads are reusable.
    seen.borrow_mut().clear();
    live.tick(&mut l, Some(44), &Default::default()).unwrap();
    assert_eq!(
        *seen.borrow(),
        [(5, 0x84), (15, 0x84), (15, 0x82), (15, 2), (15, 0x82)]
    );
    // A different controller sets the same rounded percentage (39%).
    l.request(BASE, 15, 4, 3, &[0, 15, 99]).unwrap();
    seen.borrow_mut().clear();
    assert!(live.tick(&mut l, Some(2), &Default::default()).is_err());
    assert!(seen.borrow().iter().all(|&(_, op)| op >= 128));
    assert_eq!(l.read_light_raw(15, 0).unwrap().1, 99);
}

#[cfg(test)]
fn example_macro() -> Sequence {
    Sequence {
        name: "Hold".into(),
        steps: vec![Step::Down(4), Step::Up(4)],
    }
}

#[test]
fn uncertain_allocation_never_deletes_and_reports_its_id() {
    let mut l = intercept(|m, d| {
        assert_ne!(d[6..8], [6, 3]);
        full_inventory(m, d)?;
        if d[6..8] == [6, 8] {
            bail!("Allocation reply lost")
        }
        Ok(())
    });
    let err = l.upload(&example_macro()).unwrap_err();
    assert!(err.to_string().contains("slot 1"));
    assert_eq!(l.macro_ids().unwrap(), [1]);
}

#[test]
fn lost_last_ack_recovers_exact_upload_and_assignment_uses_one_inventory() {
    use std::{cell::Cell, rc::Rc};
    let count = Rc::new(Cell::new(0));
    let n = count.clone();
    let mut l = intercept(move |m, d| {
        assert_ne!(d[6..8], [6, 3]);
        if d[6..8] == [6, 128] {
            n.set(n.get() + 1)
        }
        full_inventory(m, d)?;
        if d[6..8] == [6, 9] {
            bail!("Lost data acknowledgement")
        }
        Ok(())
    });
    let mut seq = example_macro();
    seq.name = "Test name spanning both pages of the metadata header".into();
    let id = l.upload(&seq).unwrap();
    assert_eq!(l.read_macro(id).unwrap(), seq);
    let mut p = Profile::default();
    for key in [64, 65] {
        p.maps.insert(
            key,
            Binding {
                value: id,
                ..Binding::new(ActionKind::MacroRepeat)
            },
        );
        p.macro_names.insert(key, seq.name.clone());
    }
    count.set(0);
    l.apply(Area::Keys, &p).unwrap();
    assert_eq!(count.get(), 1);
}

#[test]
fn rejected_macro_pages_do_not_own_matching_bytes_from_another_writer() {
    // The second page is followed by an empty tail in the first case and
    // completes the macro in the second. Neither permits cleanup or success.
    for steps in [96, 64] {
        let mut l = intercept(|m, d| {
            full_inventory(m, d)?;
            if d[6..8] == [6, 9] && d[13] == 64 {
                // Model the same bytes supplied independently of our refusal.
                m.reply[0] = 3;
                m.reply[88] = checksum(&m.reply);
            }
            Ok(())
        });
        let mut seq = example_macro();
        seq.steps = seq.steps.iter().cycle().take(steps).cloned().collect();
        let err = l.upload(&seq).unwrap_err();
        assert_eq!(l.macro_ids().unwrap(), [1], "{err:#}");
        let status = err.downcast_ref::<crate::link::DeviceStatus>().unwrap();
        assert_eq!(status.code_for(DOCK), Some(3));
    }
}

#[test]
fn recovery_does_not_claim_refused_macro_metadata() {
    for offset in [0, 64] {
        let mut l = intercept(move |m, d| {
            full_inventory(m, d)?;
            if d[6..8] == [6, 12] && d[11] == offset {
                m.reply[0] = 3;
                m.reply[88] = checksum(&m.reply);
            }
            Ok(())
        });
        let mut seq = example_macro();
        seq.name = "A name long enough to span a second metadata page".into();
        let err = l.upload(&seq).unwrap_err();
        assert_eq!(l.macro_ids().unwrap(), [1], "{err:#}");
        let status = err.downcast_ref::<crate::link::DeviceStatus>().unwrap();
        assert_eq!(status.code_for(DOCK), Some(3));
    }
}

#[test]
fn macro_recovery_distinguishes_a_timeout_from_a_refusal_with_an_empty_tail() {
    for timeout in [false, true] {
        let mut l = intercept(move |m, d| {
            if d[6..8] != [6, 9] || d[13] != 64 {
                return full_inventory(m, d);
            }
            if timeout {
                full_inventory(m, d)?;
                m.reply[0] = 4;
            } else {
                // The last page was refused. Only our first page is present.
                m.reply = response(d, &[]);
                m.reply[0] = 3;
            }
            m.reply[88] = checksum(&m.reply);
            Ok(())
        });
        let mut seq = example_macro();
        seq.steps = seq.steps.iter().cycle().take(48).cloned().collect();
        let result = l.upload(&seq);
        if timeout {
            assert_eq!(l.read_macro(result.unwrap()).unwrap(), seq);
        } else {
            let err = result.unwrap_err();
            assert!(l.macro_ids().unwrap().is_empty(), "{err:#}");
            let status = err.downcast_ref::<crate::link::DeviceStatus>().unwrap();
            assert_eq!(status.code_for(DOCK), Some(3));
        }
    }
}

#[test]
fn partial_upload_preserves_changed_metadata_data_and_uncertain_bindings() {
    for fault in 0..4 {
        let mut l = intercept(move |m, d| {
            assert_ne!(d[6..8], [6, 3]);
            if d[6..8] == [6, 9] {
                let image = m.flash.get_mut(&1).unwrap();
                match fault {
                    0 => image.header[0] ^= 1,
                    1 => image.header[20] ^= 1,
                    2 => image.data[0] = 0x55,
                    _ => (),
                }
                bail!("Interrupted");
            }
            if fault == 3 && !m.flash.is_empty() {
                return m.send(d); // Incomplete inventory after the interruption
            }
            full_inventory(m, d)
        });
        let err = l.upload(&example_macro()).unwrap_err();
        assert!(err.to_string().contains("slot 1"));
        assert_eq!(l.macro_ids().unwrap(), [1]);
    }
}

// Model a receiver that exposes every saved button and echoes the selected layer.
fn full_inventory(m: &mut Mouse, d: &[u8; 90]) -> Result<()> {
    m.send(d)?;
    if d[6..8] == [2, 132] {
        let model = route(DOCK).model;
        let mut keys: Vec<_> = model.buttons.iter().map(|k| k.0).collect();
        for &(start, n) in model.plates {
            keys.extend(start..start + n);
        }
        m.reply[5] = keys.len() as u8 + 1;
        m.reply[8] = keys.len() as u8;
        m.reply[9..9 + keys.len()].copy_from_slice(&keys);
    } else if d[6..8] == [2, 140] {
        m.reply[10] = d[10];
    }
    m.reply[88] = checksum(&m.reply);
    Ok(())
}

pub fn mock_with_inventory() -> Link {
    intercept(|m, d| {
        full_inventory(m, d)?;
        // This device has a complete button list and just its factory slot.
        match (d[6], d[7]) {
            (5, 0x8a) => {
                m.reply[5] = 1;
                m.reply[8] = 5;
            }
            (5, 0x80) => {
                m.reply[5] = 1;
                m.reply[8] = 1;
            }
            (5, 0x81) => {
                m.reply[5] = 2;
                m.reply[8..10].copy_from_slice(&[5, 1]);
            }
            (2, 0xb0 | 0xa2 | 0xa3 | 0x97 | 0x96) | (0x15, 0x8b) => {
                // The active slot and live wheel queries echo their own selectors.
                m.reply[8] = d[8];
            }
            _ => return Ok(()),
        }
        m.reply[88] = checksum(&m.reply);
        Ok(())
    })
}

/// The user can switch onboard profiles or change a rate independently
/// of the worker. Direct mouse reports address the rate by profile number.
#[derive(Clone)]
pub struct PollingProfiles {
    pub slot: std::rc::Rc<std::cell::Cell<u8>>,
    pub rates: std::rc::Rc<std::cell::Cell<[u16; 2]>>,
}
impl PollingProfiles {
    pub fn new(rates: [u16; 2]) -> Self {
        Self {
            slot: std::cell::Cell::new(1).into(),
            rates: std::cell::Cell::new(rates).into(),
        }
    }
    pub fn link(&self, pid: u16) -> Link {
        let state = self.clone();
        let mut l = intercept(move |m, d| {
            m.send(d)?;
            match (d[6], d[7]) {
                (5, 0x84) => m.reply[8] = state.slot.get(),
                (0, 0x8e | 0x0e) => {
                    let mut rates = state.rates.get();
                    let idx = usize::from(d[8] - 1);
                    if d[7] == 0x0e {
                        rates[idx] = 1000 / u16::from(d[9]);
                        state.rates.set(rates);
                    }
                    m.reply[8] = d[8];
                    m.reply[9] = (1000 / rates[idx]) as u8;
                }
                _ => (),
            }
            m.reply[88] = checksum(&m.reply);
            Ok(())
        });
        l.pid = pid;
        l
    }
}

#[test]
fn unknown_action_identifies_requested_layer_and_plate_before_allocating() {
    let mut l = intercept(|m, d| {
        assert!(d[7] >= 128, "Unexpected write during the macro safety scan");
        full_inventory(m, d)?;
        if d[6..8] == [2, 140] && d[8..11] == [3, 66, 1] {
            m.reply[10] = 0; // Stale echo of Standard on a Hypershift request
            m.reply[11] = 0xF3;
            m.reply[88] = checksum(&m.reply);
        }
        Ok(())
    });
    let err = l.upload(&example_macro()).unwrap_err();
    let reason = format!("{err:#}");
    for term in [
        "profile 3",
        "Hypershift",
        "12-button plate",
        "button 3 (ID 66)",
        "0xF3",
        "macro slot",
    ] {
        assert!(reason.contains(term), "{reason}");
    }
    assert!(l.macro_ids().unwrap().is_empty());
}

#[test]
fn partial_upload_never_deletes_a_referenced_slot_or_guesses_a_layer() {
    for ambiguous in [false, true] {
        let mut l = intercept(move |m, d| {
            assert_ne!(d[6..8], [6, 3]);
            if d[6..8] == [6, 9] {
                if !ambiguous {
                    m.keys.insert(
                        (0, 2, 1),
                        Binding::new(ActionKind::MacroRepeat).encode()?.to_vec(),
                    );
                }
                bail!("Interrupted")
            }
            if ambiguous && !m.flash.is_empty() && d[6..8] == [2, 140] {
                return m.send(d);
            }
            full_inventory(m, d)
        });
        let err = l.upload(&example_macro()).unwrap_err();
        assert!(
            err.to_string()
                .contains(if ambiguous { "layer" } else { "references" }),
            "{err:#}"
        );
        assert_eq!(l.macro_ids().unwrap(), [1]);
    }
}

#[test]
fn cleanup_removes_only_a_confirmed_partial_upload_after_full_button_scan() {
    let mut l = intercept(|m, d| {
        if d[6..8] == [6, 9] && d[13] == 64 {
            bail!("Interrupted after one confirmed data page")
        }
        full_inventory(m, d)
    });
    let mut seq = example_macro();
    seq.steps = seq.steps.iter().cycle().take(48).cloned().collect();
    let err = l.upload(&seq).unwrap_err();
    assert!(
        err.to_string()
            .contains("Removed the incomplete macro in slot 1"),
        "{err:#}"
    );
    assert!(l.macro_ids().unwrap().is_empty());
}

#[cfg(test)]
fn local_macro_pair() -> (Profile, [Sequence; 2]) {
    let mut p = Profile::default();
    let mut second = example_macro();
    second.name = "Other".into();
    let seqs = [example_macro(), second];
    for (key, seq) in [64, 65].into_iter().zip(&seqs) {
        p.maps.insert(
            key,
            Binding {
                value: 0,
                ..Binding::new(ActionKind::MacroRepeat)
            },
        );
        p.macro_names.insert(key, seq.name.clone());
    }
    (p, seqs)
}

#[test]
fn one_batch_skips_referenced_slots_across_all_profiles_layers_and_plates() {
    use std::{cell::Cell, rc::Rc};
    let reads = Rc::new(Cell::new(0));
    let seen = reads.clone();
    let mut l = intercept(move |m, d| {
        if d[6..8] == [2, 140] {
            if d[8..11] == [5, 75, 1] {
                seen.set(seen.get() + 1);
            }
            // As on V3, the length and layer echoes can describe an older
            // write. Even a transient reference must reserve that slot.
            let id = match &d[8..11] {
                [0, 4, 0] => 1,
                [1, 80, 1] => 2,
                [2, 64, 0] => 3,
                [3, 5, 1] => 4,
                [4, 85, 0] => 5,
                [5, 75, 1] => 6,
                [5, 75, 0] if seen.get() == 0 => 7,
                _ => 0,
            };
            m.send(d)?;
            if id != 0 {
                m.reply[11..18].copy_from_slice(&[3 + (id % 3), 1, 0, id, 1, 0, 0]);
                m.reply[88] = checksum(&m.reply);
            }
            return Ok(());
        }
        full_inventory(m, d)
    });
    let (mut p, seqs) = local_macro_pair();
    l.resolve_macros(&mut p, &seqs).unwrap();
    assert_eq!(reads.get(), 2);
    assert_eq!(l.macro_ids().unwrap(), [8, 9]);
    assert_eq!(l.read_macro(p.maps[&64].value).unwrap(), seqs[0]);
    assert_eq!(l.read_macro(p.maps[&65].value).unwrap(), seqs[1]);
}

#[test]
fn batch_rejects_unknown_assignments_insufficient_space_and_missing_references_before_writing() {
    for fault in 0..5 {
        let mut l = intercept(move |m, d| {
            assert!(d[7] >= 128, "Unexpected write for fault {fault}");
            full_inventory(m, d)?;
            match (fault, d[6], d[7]) {
                (0, 6, 142) => m.reply[14..18].copy_from_slice(&512u32.to_be_bytes()),
                (1, 6, 142) => m.reply[8..10].copy_from_slice(&1u16.to_be_bytes()),
                (2, 2, 140) if d[9] == 1 => m.reply[11] = 99,
                (4, 2, 140) if d[8] != 0 => m.reply[11..18].copy_from_slice(&[3, 3, 0, 1, 1, 0, 0]),
                _ => (),
            }
            m.reply[88] = checksum(&m.reply);
            Ok(())
        });
        let (mut p, seqs) = local_macro_pair();
        if fault == 3 {
            p.maps.insert(66, Binding::new(ActionKind::MacroHeld));
        }
        if fault == 4 {
            p.maps.insert(66, Binding::new(ActionKind::SavedSetting));
        }
        let before = p.clone();
        let err = l.resolve_macros(&mut p, &seqs).unwrap_err();
        if fault == 2 {
            let reason = format!("{err:#}");
            for term in ["live profile (slot 0)", "Standard", "Left click", "0x63"] {
                assert!(reason.contains(term), "{reason}");
            }
        }
        assert_eq!(p, before);
    }
}

#[test]
fn stale_assignment_and_delete_confirmation_reject_a_replaced_slot() {
    use std::{cell::Cell, rc::Rc};
    let fault = Rc::new(Cell::new(0));
    let active = fault.clone();
    let mut l = intercept(move |m, d| {
        assert!(d[7] >= 128, "Unexpected write after macro replacement");
        if d[6..8] == [6, 128] {
            let mut image = Image {
                header: vec![0; 250],
                data: example_macro().encode()?,
            };
            image.header[20..24].copy_from_slice(b"Hold");
            match active.get() {
                1 => image.header[0] = 1,
                2 => image.data[1] = 5,
                3 => image.header[20..24].copy_from_slice(b"Edit"),
                _ => (),
            }
            m.flash.insert(1, image);
        }
        m.send(d)
    });
    let ticket = l.prepare_delete(1).unwrap();
    assert_eq!(ticket.name, "Hold");
    assert_eq!(ticket.references, None);
    for mode in 1..=3 {
        fault.set(mode);
        assert!(
            l.delete_macro(&ticket)
                .unwrap_err()
                .to_string()
                .contains("changed")
        );
    }
    let mut p = Profile::default();
    p.maps.insert(64, Binding::new(ActionKind::MacroToggle));
    p.macro_names.insert(64, ticket.name);
    assert!(
        l.apply(Area::Keys, &p)
            .unwrap_err()
            .to_string()
            .contains("has changed")
    );
}

#[test]
fn cleanup_allows_one_exact_unacknowledged_chunk_but_never_torn_or_unexpected_bytes() {
    let mut seq = example_macro();
    seq.steps = seq.steps.iter().cycle().take(96).cloned().collect();
    for fault in 0..3 {
        let mut l = intercept(move |m, d| {
            if fault != 0 {
                assert_ne!(d[6..8], [6, 3], "An ambiguous upload must be retained");
            }
            full_inventory(m, d)?;
            if d[6..8] == [6, 9] && d[13] == 64 {
                let data = &mut m.flash.get_mut(&1).unwrap().data;
                match fault {
                    1 => data[80..128].fill(0),
                    2 => data[128] = 1,
                    _ => (),
                }
                bail!("Second chunk lost its acknowledgement");
            }
            Ok(())
        });
        let err = l.upload(&seq).unwrap_err();
        if fault == 0 {
            assert!(err.to_string().contains("Removed the incomplete macro"));
            assert!(l.macro_ids().unwrap().is_empty());
        } else {
            assert!(err.to_string().contains("Unexpected macro contents"));
            assert_eq!(l.macro_ids().unwrap(), [1]);
        }
    }
}

#[test]
fn naga_shared_dock_requires_live_2k_and_current_mouse_firmware() -> Result<()> {
    use std::{cell::Cell, rc::Rc};

    let firmware = Rc::new(Cell::new([1, 2, 0, 0]));
    let peer = Rc::new(Cell::new(0x90));
    let writes = Rc::new(Cell::new(0));
    let mut l = intercept({
        let firmware = firmware.clone();
        let peer = peer.clone();
        let writes = writes.clone();
        move |m, d| {
            match (d[6], d[7]) {
                (0, 0xbf) => {
                    assert_eq!(d[1], BASE);
                    m.reply = response(d, &[2, 1, 0, 0xe8, 0, 2, peer.get()]);
                }
                (0, 0x87) => {
                    assert_eq!((d[1], d[5]), (MOUSE, 4));
                    m.reply = response(d, &firmware.get());
                }
                (0, 0x40) => {
                    assert_eq!((d[1], d[5], d[8], d[9]), (MOUSE, 2, 0, 4));
                    writes.set(writes.get() + 1);
                    m.send(d)?;
                }
                _ => {
                    assert!(d[7] >= 128);
                    m.send(d)?;
                }
            }
            Ok(())
        }
    });
    let before = l.polling()?;
    let snapshot = l.snapshot(true)?;
    assert_eq!(snapshot.shared_2k_peer, Some(0x290));
    assert_eq!(l.polling_limit()?, 2000);
    for v in [[1, 1, 99, 0], [0, 2, 0, 0], [2, 255, 0, 0], [255; 4]] {
        firmware.set(v);
        assert_eq!(l.polling_limit()?, 1000);
        assert!(l.set_rate(before, 2000).is_err());
    }
    firmware.set([1, 2, 0, 0]);
    assert!(l.set_rate(before, 4000).is_err());
    assert!(l.set_rate(before, 8000).is_err());
    assert!(
        l.set_rate_guarded(before, 2000, |_| {
            peer.set(0x5c);
            Ok(())
        })
        .is_err()
    );
    assert_eq!(writes.get(), 0);
    assert_eq!(l.set_rate(before, 2000)?.hz, 2000);
    assert_eq!(writes.get(), 1);
    let live = l.snapshot(true)?;
    assert_eq!(
        (live.shared_2k_peer, live.hz, live.stored_hz),
        (Some(0x25c), Some(2000), Some(1000))
    );
    Ok(())
}

#[test]
fn shared_dock_standard_report_is_an_observation_never_a_write_token() -> Result<()> {
    use crate::device::{Polling, PollingReading, Unavailable};
    #[derive(Clone, Copy, PartialEq)]
    enum Reply {
        Confirmed,
        Alone,
        Stale,
        Rejected,
        Corrupt,
        Malformed,
        RefusedOtherSlot,
        RefusedMalformed,
        WrongEcho,
        ChangedSlot,
        LostKeyboard,
        ReplacedKeyboard,
        SleepingMouse,
        UnknownKeyboard,
        RepeatedMouse,
        StoredOnly,
    }
    fn dock(case: Reply, divisor: u8) -> Link {
        let mut standard = false;
        intercept(move |m, packet| {
            assert!(packet[7] >= 128, "a write escaped the shared read path");
            m.send(packet)?;
            match (packet[6], packet[7]) {
                (0, 0xbf) if case != Reply::Alone && !(case == Reply::LostKeyboard && standard) => {
                    m.reply[5] = 7;
                    m.reply[8..15].copy_from_slice(&[2, 1, 0, 0xe8, 1, 2, 0x90]);
                    match case {
                        Reply::ReplacedKeyboard if standard => m.reply[14] = 0x5c,
                        Reply::SleepingMouse => m.reply[9] = 0,
                        Reply::UnknownKeyboard => m.reply[14] = 0xff,
                        Reply::RepeatedMouse => m.reply[13..15].copy_from_slice(&[0, DONGLE as u8]),
                        _ => {}
                    }
                }
                (0, 0xc0) if case == Reply::StoredOnly && packet[8] != 0 => return Ok(()),
                (0, 0xc0) => {
                    m.reply[0] = 5;
                    match case {
                        Reply::Rejected => m.reply[0] = 3,
                        Reply::RefusedOtherSlot => m.reply[8] = 1,
                        Reply::RefusedMalformed => m.reply[5] = 1,
                        Reply::Stale => m.reply[1] ^= 1,
                        Reply::Corrupt => {
                            m.reply[88] ^= 1;
                            return Ok(());
                        }
                        Reply::Malformed => {
                            m.reply[0] = 2;
                            m.reply[9] = 0;
                        }
                        _ => {}
                    }
                }
                (0, 0x8e) => {
                    assert!(matches!(
                        case,
                        Reply::Confirmed
                            | Reply::WrongEcho
                            | Reply::ChangedSlot
                            | Reply::LostKeyboard
                            | Reply::ReplacedKeyboard
                    ));
                    assert_eq!(packet[1], MOUSE);
                    assert_eq!(packet[5..10], [2, 0, 0x8e, 0, 0]);
                    standard = true;
                    m.reply[8] = u8::from(case == Reply::WrongEcho);
                    m.reply[9] = divisor;
                }
                (5, 0x84) if standard && case == Reply::ChangedSlot => m.reply[8] = 2,
                _ => return Ok(()),
            }
            m.reply[88] = checksum(&m.reply);
            Ok(())
        })
    }
    let mut l = dock(Reply::Confirmed, 1);
    let mut s = l.snapshot(false)?;
    assert_eq!((s.shared_hz, s.hz, s.stored_hz), (Some(1000), None, None));
    assert!(
        !s.unavailable
            .iter()
            .any(|x| matches!(x, Unavailable::Polling))
    );
    assert_eq!(Polling::from_snapshot(l.polling_route(), &s), None);
    let old = mock(false).polling()?;
    assert!(l.set_rate(old, 500).is_err());
    let mut stored_only = dock(Reply::StoredOnly, 1);
    assert_eq!(stored_only.request(MOUSE, 0, 0xc0, 2, &[1])?, [1, 8]);
    assert!(stored_only.check_polling_link(500).is_err());
    s.update_polling(dock(Reply::Confirmed, 2).observe_polling(1).ok());
    assert_eq!(s.shared_hz, Some(500));
    s.update_polling(Some(PollingReading::Live(old)));
    assert_eq!((s.shared_hz, s.hz), (None, Some(old.hz)));
    for case in [
        Reply::Alone,
        Reply::Stale,
        Reply::Rejected,
        Reply::Corrupt,
        Reply::Malformed,
        Reply::RefusedOtherSlot,
        Reply::RefusedMalformed,
        Reply::WrongEcho,
        Reply::ChangedSlot,
        Reply::LostKeyboard,
        Reply::ReplacedKeyboard,
        Reply::SleepingMouse,
        Reply::UnknownKeyboard,
        Reply::RepeatedMouse,
    ] {
        assert!(dock(case, 1).observe_polling(1).is_err());
    }
    for divisor in [0, 3, 16] {
        assert!(dock(Reply::Confirmed, divisor).observe_polling(1).is_err());
    }
    Ok(())
}
