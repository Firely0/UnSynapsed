//! The 2023 and 2024 Blade 16 accept a normal Static preset without showing
//! the selected color. Use their volatile 6×16 standard matrix for this action.
use super::{Control, Link, Value};
use anyhow::{Context, Result, ensure};

pub const PID: u16 = 0x02b7;
pub(in crate::catalog) const PID_2023: u16 = 0x029f;

/// Transaction ID and declared row length. Both must come from a keyboard
/// that visibly changed color.
fn format(pid: u16) -> Option<(u8, u8)> {
    match pid {
        // This firmware requires a 70-byte payload, padded after column 15.
        PID => Some((0xff, 70)),
        PID_2023 => Some((0x1f, 52)),
        _ => None,
    }
}
pub fn supported(pid: u16) -> bool {
    format(pid).is_some()
}
const BACKLIGHT: Control = Control::Zone { tx: 31, zone: 5 };

// A virtual lighting edition for Blade 16 (2023). The vendor's N (131)
// and M (129) markers are meaningful at SystemSKU position 12 only.
// LightingEffectConversion maps editor effect 16 to static #FF2300.
// Send its RGB value through the existing temporary keyboard frame.
const ORANGE: [u8; 3] = [0xff, 0x23, 0];

pub fn edition_candidate(pid: u16) -> bool {
    pid == PID_2023 && cfg!(any(windows, target_os = "linux"))
}
fn edition_sku(sku: &str) -> bool {
    super::panel::part(sku).is_some_and(|part| {
        matches!(
            part.as_bytes(),
            [b'0', b'4', b'8', b'3', b'R'..=b'U', _, b'N', _]
        )
    })
}
pub(in crate::catalog) fn edition_backlight(link: &mut Link, tx: u8, zone: u8) -> bool {
    BACKLIGHT == Control::Zone { tx, zone }
        && edition_matches(link, super::panel::system_sku).unwrap_or(false)
}

fn edition_matches(link: &mut Link, sku: impl FnOnce() -> Option<String>) -> Result<bool> {
    // DeviceManifest_671_131 lists only US layout 1. Require the same
    // 00/86 layout used by Studio before offering and again before sending.
    // A virtual SKU can still report the base hardware edition (0).
    Ok(edition_candidate(link.pid)
        && sku().is_some_and(|s| edition_sku(&s))
        && matches!(
            link.request(31, 0, 0x86, 3, &[])?.as_slice(),
            [1 | 0x81, 0 | 131, _]
        ))
}

/// An individual Static edit on the backlight uses the same hardware path
/// as the keyboard part of a linked edit. The lid remains a normal preset.
pub fn keyboard_static(pid: u16, control: Control, next: Value) -> bool {
    supported(pid)
        && matches!(
            control,
            Control::Effect {
                tx: 31,
                zone: 5,
                ..
            }
        )
        && matches!(next, Value::Effect(1, _))
}

pub(in crate::catalog) struct Frame {
    pid: u16,
    guard: (Control, Value),
    pub(in crate::catalog) color: [u8; 3],
    edition: bool,
}

// A readable keyboard endpoint is required even if effect discovery failed.
// A logo, stored profile or another laptop's lighting cannot unlock a frame.
fn keyboard(pid: u16, rows: &[(Control, Value)]) -> Option<(Control, Value)> {
    format(pid)?;
    for control in [BACKLIGHT, Control::BladeBrightness] {
        let mut matches = rows.iter().filter(|(c, _)| *c == control);
        if let Some(&row) = matches.next() {
            return (matches.next().is_none() && matches!(row.1, Value::Brightness(_)))
                .then_some(row);
        }
    }
    None
}

pub fn available(pid: u16, rows: &[(Control, Value)]) -> bool {
    keyboard(pid, rows).is_some()
}

impl Frame {
    pub(in crate::catalog) fn prepare(
        pid: u16,
        rows: &[(Control, Value)],
        color: [u8; 3],
    ) -> Result<Self> {
        let guard = keyboard(pid, rows).context("Read the keyboard brightness first.")?;
        Ok(Self {
            pid,
            guard,
            color,
            edition: false,
        })
    }
    pub(in crate::catalog) fn orange(pid: u16, rows: &[(Control, Value)]) -> Option<Self> {
        let mut frame = Self::prepare(pid, rows, ORANGE).ok()?;
        if !edition_candidate(pid) || frame.guard.0 != BACKLIGHT {
            return None;
        }
        frame.edition = true;
        Some(frame)
    }

    pub(in crate::catalog) fn confirmation(&self) -> String {
        let [r, g, b] = self.color;
        format!(
            "\nSend #{r:02X}{g:02X}{b:02X} to the entire keyboard? This replaces the current live effect. The color cannot be read back or restored automatically and may reset on sleep or reconnect. Brightness and onboard profiles stay unchanged."
        )
    }

    pub(in crate::catalog) fn check(
        &self,
        link: &mut Link,
        allowed: &[(Control, Value)],
    ) -> Result<()> {
        let (control, before) = self.guard;
        ensure!(
            link.pid == self.pid && allowed.contains(&self.guard) && control.read(link)? == before,
            "Keyboard lighting changed. Read controls again."
        );
        Ok(())
    }

    pub(in crate::catalog) fn apply(
        &self,
        link: &mut Link,
        allowed: &[(Control, Value)],
    ) -> Result<()> {
        self.apply_with(link, allowed, super::panel::system_sku)
    }

    fn apply_with(
        &self,
        link: &mut Link,
        allowed: &[(Control, Value)],
        sku: impl FnOnce() -> Option<String>,
    ) -> Result<()> {
        self.check(link, allowed)?;
        if self.edition {
            ensure!(
                edition_matches(link, sku)?,
                "Keyboard lighting changed. Read controls again."
            );
        }
        let (tx, length) = format(link.pid).context("This keyboard has no known color format")?;
        let mut data = [0u8; 4 + 16 * 3];
        data[0] = 0xff;
        data[3] = 15;
        for key in data[4..].chunks_exact_mut(3) {
            key.copy_from_slice(&self.color);
        }
        for row in 0..6 {
            data[1] = row;
            link.request(tx, 3, 11, length, &data)
                .with_context(|| format!("Keyboard row {} was not acknowledged", row + 1))?;
        }
        link.request(tx, 3, 10, 2, &[5, 0])
            .context("Keyboard did not confirm frame activation")?;
        Ok(())
    }
}

// Only these volatile, idempotent packets may be resent on an explicit BUSY.
pub(crate) fn retry_busy(pid: u16, cmd: &[u8; 90]) -> bool {
    pid == PID
        && cmd[1] == 0xff
        && matches!(
            &cmd[5..],
            [70, 3, 11, 0xff, 0..=5, 0, 15, ..] | [2, 3, 10, 5, 0, ..]
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        catalog::{Session, quick_lighting::Plan},
        link::Transport,
    };
    use std::{cell::RefCell, rc::Rc};

    const COLOR: [u8; 3] = [5, 91, 213];
    struct Keyboard {
        writes: Rc<RefCell<Vec<[u8; 90]>>>,
        reply: [u8; 90],
        level: u8,
        fail: Option<u8>,
    }
    impl Transport for Keyboard {
        fn send(&mut self, data: &[u8; 90]) -> Result<()> {
            let mut reply = *data;
            reply[0] = 2;
            match &data[1..] {
                [31, _, _, _, 3, 3, 0x83, 1, 5, ..] | [31, _, _, _, 3, 15, 0x84, 0, 5, ..] => {
                    reply[10] = self.level
                }
                [0xff, _, _, _, 70, 3, 11, 0xff, row, 0, 15, ..] => {
                    let mut writes = self.writes.borrow_mut();
                    if *row == 1 {
                        reply[0] = self.fail.unwrap_or(if writes.len() == 1 { 1 } else { 2 });
                    }
                    writes.push(*data);
                }
                [0xff, _, _, _, 2, 3, 10, 5, 0, ..] => self.writes.borrow_mut().push(*data),
                _ => panic!("Unexpected keyboard command"),
            }
            reply[88] = reply[2..88].iter().fold(0, |v, x| v ^ x);
            self.reply = reply;
            Ok(())
        }
        fn recv(&mut self) -> Result<[u8; 90]> {
            Ok(self.reply)
        }
    }

    fn send(guard: Control, level: u8, fail: Option<u8>, success: bool) -> Vec<[u8; 90]> {
        let rows = vec![(guard, Value::Brightness(120))];
        let plan = Plan::build(PID, &rows, None, Some(Value::Effect(1, COLOR))).unwrap();
        assert!(plan.external());
        assert!(plan.confirmation().contains("#055BD5"));
        let writes = Rc::new(RefCell::new(Vec::new()));
        let link = Link {
            pid: PID,
            io: Box::new(Keyboard {
                writes: writes.clone(),
                reply: [0; 90],
                level,
                fail,
            }),
        };
        let mut session = Session::from_controls(link, rows, None);
        assert_eq!(session.apply_quick_lighting(plan).is_ok(), success);
        writes.take()
    }

    #[test]
    fn static_frame_is_padded_and_activated_only_after_six_acknowledged_rows() {
        for guard in [Control::BladeBrightness, BACKLIGHT] {
            let writes = send(guard, 120, None, true);
            assert_eq!(writes.len(), 8);
            assert_eq!(writes[1], writes[2]); // row 1 was busy once
            for (packet, row) in writes.iter().zip([0, 1, 1, 2, 3, 4, 5]) {
                assert_eq!(packet[9], row);
                assert!(packet[12..60].chunks_exact(3).all(|v| v == COLOR));
                assert!(packet[60..88].iter().all(|v| *v == 0));
            }
            assert_eq!(&writes[7][5..10], &[2, 3, 10, 5, 0]);
            assert!(!retry_busy(0x29f, &writes[0]));
        }
    }

    #[test]
    fn stale_brightness_or_partial_frames_do_not_activate() {
        assert!(!available(0x29e, &[(BACKLIGHT, Value::Brightness(120))]));
        assert!(!available(
            PID,
            &[(Control::Zone { tx: 31, zone: 4 }, Value::Brightness(120))]
        ));
        assert!(send(BACKLIGHT, 50, None, false).is_empty());
        for (fail, count) in [(5, 2), (1, 4), (0, 2)] {
            let writes = send(BACKLIGHT, 120, Some(fail), false);
            assert_eq!(writes.len(), count);
            assert!(writes.iter().all(|packet| packet[7] == 11));
        }
    }

    /// Accepts only the reports known to light the 2023 Blade 16.
    struct Blade2023 {
        writes: Rc<RefCell<Vec<[u8; 90]>>>,
        reply: [u8; 90],
        refuse: Option<u8>,
        edition: Option<Vec<u8>>,
    }
    impl Transport for Blade2023 {
        fn send(&mut self, data: &[u8; 90]) -> Result<()> {
            self.reply = *data;
            self.reply[0] = 2;
            assert_eq!(data[1], 0x1f);
            if data[6..8] == [0, 0x86] {
                assert_eq!(data[5], 3);
                let reply = self.edition.as_ref().expect("Unexpected edition check");
                self.reply[5] = reply.len() as u8;
                self.reply[8..8 + reply.len()].copy_from_slice(reply);
            } else if data[7] >= 0x80 {
                assert_eq!(data[6], 15);
                let reply = match data[7] {
                    0x80 => vec![5, 0x19, 3, 6, 16, 4, 0x19, 5, 1, 1, 0],
                    0x81 => vec![data[8], 0, 1, 2, 3, 8],
                    0x82 if data[9] == 4 => self
                        .writes
                        .borrow()
                        .iter()
                        .rev()
                        .find(|b| b[6..8] == [15, 2])
                        .map(|b| b[8..17].to_vec())
                        .unwrap_or_else(|| vec![0, 4, 1, 0, 0, 1, 0, 255, 0]),
                    0x82 if data[9] == 5 => vec![0, 5, 3, 0, 0, 0],
                    0x84 => vec![0, data[9], 120],
                    _ => panic!("Unexpected lighting read {:?}", &data[5..10]),
                };
                self.reply[5] = reply.len() as u8;
                self.reply[8..8 + reply.len()].copy_from_slice(&reply);
            } else {
                if data[6] == 15 {
                    assert_eq!(data[5..11], [9, 15, 2, 0, 4, 1]);
                } else {
                    assert_eq!(data[6], 3);
                }
                self.writes.borrow_mut().push(*data);
                if data[7] == 11 && self.refuse == Some(data[9]) {
                    self.reply[0] = 3;
                }
            }
            self.reply[88] = self.reply[2..88].iter().fold(0, |v, x| v ^ x);
            Ok(())
        }
        fn recv(&mut self) -> Result<[u8; 90]> {
            Ok(self.reply)
        }
    }

    #[test]
    fn the_2023_model_gets_its_own_exact_bytes() {
        for refuse in [None, Some(2)] {
            // Its zone also reports an effect, unlike the 2024 fixture.
            let effect = Control::Effect {
                tx: 31,
                zone: 5,
                mask: 0x10f,
            };
            let rows = vec![
                (BACKLIGHT, Value::Brightness(120)),
                (effect, Value::Effect(3, [0; 3])),
            ];
            let plan = Plan::build(PID_2023, &rows, None, Some(Value::Effect(1, COLOR))).unwrap();
            assert!(plan.external());
            let writes = Rc::new(RefCell::new(Vec::new()));
            let link = Link {
                pid: PID_2023,
                io: Box::new(Blade2023 {
                    writes: writes.clone(),
                    reply: [0; 90],
                    edition: None,
                    refuse,
                }),
            };
            let mut session = Session::from_controls(link, rows, None);
            assert_eq!(session.apply_quick_lighting(plan).is_ok(), refuse.is_none());
            let writes = writes.take();
            // A refused row is the last thing sent, so nothing is shown.
            assert_eq!(writes.len(), if refuse.is_some() { 3 } else { 7 });
            for (row, packet) in writes.iter().take(6).enumerate() {
                let mut expected = [0; 90];
                expected[1] = 0x1f;
                expected[5..12].copy_from_slice(&[52, 3, 11, 0xff, row as u8, 0, 15]);
                for key in expected[12..60].chunks_exact_mut(3) {
                    key.copy_from_slice(&COLOR);
                }
                expected[88] = expected[2..88].iter().fold(0, |v, x| v ^ x);
                assert_eq!(*packet, expected);
                assert!(!retry_busy(PID_2023, packet));
            }
            if refuse.is_none() {
                assert_eq!(writes[6][1], 0x1f);
                assert_eq!(&writes[6][5..10], &[2, 3, 10, 5, 0]);
            }
        }
    }

    fn both_zones() -> Vec<(Control, Value)> {
        vec![
            (BACKLIGHT, Value::Brightness(120)),
            (
                Control::Effect {
                    tx: 31,
                    zone: 5,
                    mask: 0x10f,
                },
                Value::Effect(3, [0; 3]),
            ),
            (Control::Zone { tx: 31, zone: 4 }, Value::Brightness(120)),
            (
                Control::Effect {
                    tx: 31,
                    zone: 4,
                    mask: 0x10f,
                },
                Value::Effect(1, [0, 255, 0]),
            ),
        ]
    }

    #[test]
    fn only_the_matching_virtual_edition_and_us_layout_can_send_orange() -> Result<()> {
        let sku = "RZ09-0483UEN4-R3U1";
        for invalid in [
            "RZ09-0483UEM4-R3U1",
            "RZ09-0483UEN",
            "RZ09-0483UEN4-bad!",
            "RZ09-0510UEN4",
            "RZ09-0483AEN4",
            "RZ09-0483UEn4",
            "RZ09-0483UEN4-IIII-X",
            "Not a SKU",
            "",
        ] {
            assert!(!edition_sku(invalid));
        }
        assert!(edition_sku(sku));
        assert!(edition_sku(" RZ09-0483UEN4\n"));
        let rows = both_zones();
        assert!(Frame::orange(PID, &rows).is_none());
        assert!(Frame::orange(PID_2023, &rows[1..]).is_none());
        if !edition_candidate(PID_2023) {
            return Ok(());
        }
        let frame = Frame::orange(PID_2023, &rows).unwrap();
        for (variant, response, ok) in [
            (None, None, false),
            (Some("RZ09-0483UEM4"), None, false),
            (Some(sku), Some(vec![]), false),
            (Some(sku), Some(vec![1, 0]), false),
            (Some(sku), Some(vec![1, 0, 2, 0]), false),
            (Some(sku), Some(vec![0, 131, 2]), false),
            (Some(sku), Some(vec![2, 131, 2]), false),
            (Some(sku), Some(vec![1, 129, 2]), false),
            (Some(sku), Some(vec![1, 0, 2]), true),
            (Some(sku), Some(vec![0x81, 131, 2]), true),
        ] {
            let writes = Rc::new(RefCell::new(Vec::new()));
            let mut link = Link {
                pid: PID_2023,
                io: Box::new(Blade2023 {
                    writes: writes.clone(),
                    reply: [0; 90],
                    edition: response,
                    refuse: None,
                }),
            };
            let result = frame.apply_with(&mut link, &rows, || variant.map(str::to_owned));
            assert_eq!(result.is_ok(), ok);
            let sent = writes.take();
            assert_eq!(sent.len(), if ok { 7 } else { 0 });
            for packet in sent.iter().take(6) {
                assert_eq!(packet[5..8], [52, 3, 11]);
                for color in packet[12..60].chunks_exact(3) {
                    assert_eq!(color, [0xff, 0x23, 0]);
                }
            }
            if ok {
                assert_eq!(sent[6][5..10], [2, 3, 10, 5, 0]);
            }
        }
        Ok(())
    }

    #[test]
    fn separate_keyboard_color_never_writes_or_replays_the_lid() -> Result<()> {
        let rows = both_zones();
        let edit = crate::catalog::Change {
            pid: PID_2023,
            control: rows[1].0,
            previous: rows[1].1,
            next: Value::Effect(1, COLOR),
        };
        let plan = Plan::keyboard_color(edit, &rows)?;
        assert!(plan.write_only() && plan.live_edits().is_empty());
        assert!(!plan.confirmation().contains(rows[3].0.label()));
        assert!(
            Plan::keyboard_color(
                crate::catalog::Change {
                    control: rows[3].0,
                    previous: rows[3].1,
                    ..edit
                },
                &rows
            )
            .is_err()
        );
        assert!(Plan::keyboard_color(edit, &rows[1..]).is_err());
        let writes = Rc::new(RefCell::new(Vec::new()));
        let link = Link {
            pid: PID_2023,
            io: Box::new(Blade2023 {
                writes: writes.clone(),
                reply: [0; 90],
                edition: None,
                refuse: None,
            }),
        };
        let mut session = Session::from_controls(link, rows, None);
        session.apply_quick_lighting(plan)?;
        let sent = writes.take();
        assert_eq!(sent.len(), 7);
        assert!(sent.iter().all(|b| b[6] == 3));
        Ok(())
    }

    #[test]
    fn linked_static_checks_both_controls_before_touching_either() -> Result<()> {
        for i in [0, 3] {
            let mut rows = both_zones();
            assert!(
                Plan::build(PID_2023, &rows[..3], None, Some(Value::Effect(1, COLOR))).is_err()
            );
            rows[i].1 = if i == 0 {
                Value::Brightness(60)
            } else {
                Value::Effect(1, [18, 19, 20])
            };
            let plan = Plan::build(PID_2023, &rows, None, Some(Value::Effect(1, COLOR)))?;
            let writes = Rc::new(RefCell::new(Vec::new()));
            let link = Link {
                pid: PID_2023,
                io: Box::new(Blade2023 {
                    writes: writes.clone(),
                    reply: [0; 90],
                    edition: None,
                    refuse: None,
                }),
            };
            let mut session = Session::from_controls(link, rows, None);
            assert!(session.apply_quick_lighting(plan).is_err());
            assert!(writes.borrow().is_empty());
        }
        Ok(())
    }

    #[test]
    fn linked_static_keeps_the_logo_change_and_rolls_it_back_on_a_refused_row() -> Result<()> {
        for refuse in [None, Some(3)] {
            let rows = both_zones();
            let plan = Plan::build(PID_2023, &rows, None, Some(Value::Effect(1, COLOR)))?;
            assert!(plan.write_only());
            assert!(plan.live_edits().is_empty());
            assert!(plan.confirmation().contains(rows[3].0.label()));
            let writes = Rc::new(RefCell::new(Vec::new()));
            let link = Link {
                pid: PID_2023,
                io: Box::new(Blade2023 {
                    writes: writes.clone(),
                    reply: [0; 90],
                    edition: None,
                    refuse,
                }),
            };
            let mut session = Session::from_controls(link, rows, None);
            let result = session.apply_quick_lighting(plan);
            if refuse.is_none() {
                result?;
            } else {
                assert!(result.is_err());
            }
            let sent = writes.take();
            let logos: Vec<_> = sent
                .iter()
                .filter(|b| b[6] == 15)
                .map(|b| &b[14..17])
                .collect();
            assert_eq!(logos[0], COLOR);
            if refuse.is_some() {
                assert_eq!(logos.len(), 2);
                assert_eq!(logos[1], [0, 255, 0]);
                assert!(sent.iter().all(|b| b[7] != 10));
            } else {
                assert_eq!(logos.len(), 1);
                assert_eq!(sent.len(), 8);
                assert_eq!(&sent[7][6..10], &[3, 10, 5, 0]);
            }
        }
        Ok(())
    }
}
