//! Whole-device presets (03/0A). The standard keyboard matrices and the
//! approved legacy mice and mat acknowledge writes but don't
//! expose the previous effect through the 0F/82 zone reader.
//! Never project this path onto an onboard profile or an automatic restore.
use super::{Control, Link, PRODUCTS, Value, presets};
use anyhow::{Context, Result, bail, ensure};

pub mod still;

const fn led(tx: u8, zone: u8) -> Control {
    Control::Brightness {
        tx,
        extended: false,
        zone,
    }
}
const BACKLIGHT: Control = led(0xff, 5);
const HEX: &[Control] = &[led(0x3f, 4), led(0x3f, 1), led(0x3f, 5)];
const NAGA: &[Control] = &[led(0xff, 4), led(0xff, 1), BACKLIGHT];
const BASIC: u16 = 0x0e; // Static, Breathing and Spectrum Cycling
const DIRECTIONAL: u16 = BASIC | 0x30; // plus Wave and Reactive

/// The transaction for an effect can differ from the brightness reader.
/// OpenRGB's RazerDevices.cpp lists the standard keyboards and both Nagas.
/// Only whole-device 03/0A effects here. Never issue the Nagas' separate
/// stored 03/0D command or change device mode. See docs/catalog-audit.md.
fn endpoint(pid: u16) -> Option<(u8, &'static [Control], u16)> {
    Some(match pid {
        0x0046 => (0xff, &[BACKLIGHT], DIRECTIONAL),
        0x0050 => (0x3f, HEX, BASIC),
        0x0053 => (0x3f, NAGA, BASIC),
        0x0c00 | 0x0203 | 0x0209 | 0x0211 | 0x0216 | 0x021a | 0x0221 => {
            (0x3f, &[BACKLIGHT], DIRECTIONAL)
        }
        0x0233 | 0x0234 | 0x0239 | 0x023a | 0x023b | 0x0240 | 0x0245 | 0x0246 | 0x024a | 0x024c
        | 0x024d | 0x0252 | 0x0253 | 0x0255 | 0x0256 | 0x0259 | 0x0268 | 0x026d | 0x026f
        | 0x0270 | 0x0276 | 0x0279 => (0x3f, &[Control::BladeBrightness], BASIC),
        0x027a => (0x1f, &[Control::BladeBrightness], BASIC),
        _ => return None,
    })
}

pub fn supported(pid: u16) -> bool {
    endpoint(pid).is_some()
}

/// Preserve a working extended editor. Require the exact backlight for this PID.
fn guard(pid: u16, rows: &[(Control, Value)]) -> Option<Vec<(Control, Value)>> {
    let (_, controls, _) = endpoint(pid)?;
    let product = PRODUCTS.get(&pid)?;
    if rows
        .iter()
        .any(|(c, _)| matches!(c, Control::Effect { .. }))
    {
        return None;
    }
    controls
        .iter()
        .map(|control| {
            let mut found = rows.iter().filter(|r| &r.0 == control);
            let &row = found.next()?;
            (product.controls.contains(control)
                && found.next().is_none()
                && matches!(row.1, Value::Brightness(_)))
            .then_some(row)
        })
        .collect()
}

pub fn mask(pid: u16, rows: &[(Control, Value)]) -> Option<u16> {
    guard(pid, rows)?;
    Some(endpoint(pid)?.2)
}

fn encode(mask: u16, effect: Value) -> Result<Vec<u8>> {
    use presets::{Palette, Preset};
    ensure!(
        presets::supported(mask, effect),
        "This lighting effect is unavailable"
    );
    Ok(match effect {
        Value::Effect(1, [r, g, b]) => vec![6, r, g, b],
        Value::Effect(2, [r, g, b]) => vec![3, 1, r, g, b],
        Value::Preset(Preset::Breathing(Palette::Pair([r, g, b], [u, v, w]))) => {
            vec![3, 2, r, g, b, u, v, w]
        }
        Value::Preset(Preset::Breathing(Palette::Random)) => vec![3, 3],
        Value::Effect(3, _) => vec![4],
        Value::Preset(Preset::Reactive {
            duration,
            color: [r, g, b],
        }) => vec![2, duration, r, g, b],
        // This command has no Wave speed byte. Don't silently discard a
        // customized rate from a different controller or imported profile.
        Value::Preset(Preset::Wave {
            direction,
            rate: 33,
        }) => vec![1, direction],
        _ => bail!("This lighting effect is unavailable"),
    })
}

pub(super) struct Command {
    pid: u16,
    before: Vec<(Control, Value)>,
    pub(super) effect: Value,
}

impl Command {
    pub(super) fn prepare(pid: u16, rows: &[(Control, Value)], effect: Value) -> Result<Self> {
        let before = guard(pid, rows).context("Read controls first")?;
        let (_, _, mask) = endpoint(pid).context("Wrong lighting connection")?;
        encode(mask, effect)?;
        Ok(Self {
            pid,
            before,
            effect,
        })
    }

    pub(super) fn confirmation(&self) -> String {
        format!(
            "\n{}\n\nThis replaces the device lighting. The previous effect cannot be read or restored automatically. Close other RGB apps first.",
            self.effect.display()
        )
    }

    pub(super) fn apply(&self, link: &mut Link, allowed: &[(Control, Value)]) -> Result<()> {
        let pid = link.pid;
        ensure!(
            pid == self.pid
                && link.io.paired_receiver().is_none()
                && guard(pid, allowed).as_ref() == Some(&self.before),
            "Lighting changed since the last read"
        );
        for &(control, expected) in &self.before {
            ensure!(
                control.read(link)? == expected,
                "Lighting changed since the last read"
            );
        }
        let (tx, _, mask) = endpoint(pid).context("Wrong lighting connection")?;
        let mut data = encode(mask, self.effect)?;
        if matches!(pid, 0x46 | 0x50 | 0x53 | 0xc00) && data[0] == 3 {
            // Both OpenRGB and OpenRazer pad the standard Breathing report.
            data.resize(8, 0);
        }
        // These are 03/0A wire effect IDs. OpenRazer uses a different
        // transaction for Mamba TE Breathing and Firefly Hard Reactive.
        let tx = match (pid, data[0]) {
            (0x0046, 3) => 0x3f,
            (0x0c00, 2) => 0xff,
            _ => tx,
        };
        link.request(tx, 3, 10, data.len() as u8, &data)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        catalog::{Session, quick_lighting::Plan},
        link::Transport,
    };
    use std::{cell::RefCell, rc::Rc};

    struct Backlight {
        writes: Rc<RefCell<Vec<[u8; 90]>>>,
        reads: std::collections::VecDeque<(u8, u8, u8)>,
        reject: bool,
        paired: bool,
        reply: [u8; 90],
    }
    impl Transport for Backlight {
        fn paired_receiver(&self) -> Option<(u16, bool)> {
            self.paired.then_some((0xaaa, false))
        }
        fn send(&mut self, packet: &[u8; 90]) -> Result<()> {
            let mut r = *packet;
            r[0] = 2;
            match &r[5..] {
                [3, 3, 0x83, 1, _, ..] => {
                    assert!(!self.paired);
                    let (tx, zone, level) =
                        self.reads.pop_front().expect("Unexpected brightness read");
                    assert_eq!((packet[1], packet[9]), (tx, zone));
                    r[10] = level;
                }
                [_, 3, 10, ..] => {
                    assert!(self.reads.is_empty());
                    self.writes.borrow_mut().push(*packet);
                    if self.reject {
                        r[0] = 3;
                    }
                }
                _ => panic!("Unexpected lighting report {:?}", &packet[1..11]),
            }
            r[88] = r[2..88].iter().fold(0, |a, b| a ^ b);
            self.reply = r;
            Ok(())
        }
        fn recv(&mut self) -> Result<[u8; 90]> {
            Ok(self.reply)
        }
    }

    fn apply(pid: u16, level: u8, reject: bool) -> Vec<[u8; 90]> {
        simulate(pid, Value::Effect(1, [30, 80, 4]), level, reject, false)
    }

    fn simulate(pid: u16, effect: Value, level: u8, reject: bool, paired: bool) -> Vec<[u8; 90]> {
        let (_, controls, _) = endpoint(pid).unwrap();
        let rows = controls
            .iter()
            .map(|&c| (c, Value::Brightness(101)))
            .collect::<Vec<_>>();
        let read_tx = match pid {
            0x50 => 0x3f,
            _ if controls == [Control::BladeBrightness] => 0x1f,
            _ => 0xff,
        };
        let mut reads = std::collections::VecDeque::new();
        if matches!(pid, 0x50 | 0x53) {
            reads.extend([(read_tx, 4, 101), (read_tx, 1, 101)]);
        }
        reads.push_back((read_tx, 5, level));
        let plan = Plan::build(pid, &rows, None, Some(effect)).unwrap();
        assert!(plan.external() && plan.live_edits().is_empty() && plan.storage().is_none());
        assert!(
            plan.confirmation()
                .contains("cannot be read or restored automatically")
        );
        if matches!(pid, 0x46 | 0x50 | 0x53 | 0xc00) {
            assert!(!plan.confirmation().contains("keyboard"));
        }
        let writes = Rc::new(RefCell::new(vec![]));
        let link = Link {
            pid,
            io: Box::new(Backlight {
                writes: writes.clone(),
                reads,
                reject,
                paired,
                reply: [0; 90],
            }),
        };
        let mut session = Session::from_controls(link, rows, None);
        assert_eq!(
            session.apply_quick_lighting(plan).is_ok(),
            !reject && !paired && level == 101
        );
        writes.take()
    }

    #[test]
    fn standard_presets_recheck_the_backlight_and_never_retry_a_failed_write() {
        for pid in PRODUCTS.keys().copied().filter(|pid| supported(*pid)) {
            let writes = apply(pid, 101, false);
            assert_eq!(writes.len(), 1);
            let tx = match pid {
                0x0046 => 0xff,
                0x027a => 0x1f,
                _ => 0x3f,
            };
            assert_eq!(writes[0][1], tx, "{pid:04x}");
            assert_eq!(&writes[0][5..12], &[4, 3, 10, 6, 30, 80, 4]);
        }
        assert!(apply(0x0221, 82, false).is_empty());
        assert_eq!(apply(0x027a, 101, true).len(), 1);
    }

    #[test]
    fn legacy_mice_and_firefly_require_direct_backlights_and_per_effect_transactions() {
        use presets::{Palette, Preset::*};
        for (effect, bytes, mamba, firefly) in [
            (Value::Effect(1, [2, 3, 4]), vec![6, 2, 3, 4], 0xff, 0x3f),
            (
                Value::Effect(2, [2, 3, 4]),
                vec![3, 1, 2, 3, 4, 0, 0, 0],
                0x3f,
                0x3f,
            ),
            (
                Value::Preset(Breathing(Palette::Random)),
                vec![3, 3, 0, 0, 0, 0, 0, 0],
                0x3f,
                0x3f,
            ),
            (
                Value::Preset(Breathing(Palette::Pair([1, 2, 3], [4, 5, 6]))),
                vec![3, 2, 1, 2, 3, 4, 5, 6],
                0x3f,
                0x3f,
            ),
            (Value::Effect(3, [0; 3]), vec![4], 0xff, 0x3f),
            (
                Value::Preset(Wave {
                    direction: 1,
                    rate: 33,
                }),
                vec![1, 1],
                0xff,
                0x3f,
            ),
            (
                Value::Preset(Reactive {
                    duration: 2,
                    color: [1, 2, 3],
                }),
                vec![2, 2, 1, 2, 3],
                0xff,
                0xff,
            ),
        ] {
            for (pid, tx) in [(0x46, mamba), (0xc00, firefly), (0x50, 0x3f), (0x53, 0x3f)] {
                if matches!(pid, 0x50 | 0x53) && matches!(bytes[0], 1 | 2) {
                    let rows = endpoint(pid)
                        .unwrap()
                        .1
                        .iter()
                        .map(|&c| (c, Value::Brightness(101)))
                        .collect::<Vec<_>>();
                    assert!(Plan::build(pid, &rows, None, Some(effect)).is_err());
                    continue;
                }
                let writes = simulate(pid, effect, 101, false, false);
                assert_eq!(writes.len(), 1);
                assert_eq!(writes[0][1], tx);
                assert_eq!(&writes[0][5..8], &[bytes.len() as u8, 3, 10]);
                assert_eq!(&writes[0][8..8 + bytes.len()], &bytes);
            }
        }
        for pid in [0x46, 0x50, 0x53, 0xc00] {
            assert!(apply(pid, 10, false).is_empty());
            assert_eq!(apply(pid, 101, true).len(), 1);
            assert!(simulate(pid, Value::Effect(3, [0; 3]), 101, false, true).is_empty());
            assert_eq!(mask(pid, &[]), None);
            let rows = endpoint(pid)
                .unwrap()
                .1
                .iter()
                .map(|&c| (c, Value::Brightness(101)))
                .collect::<Vec<_>>();
            assert!(Plan::build(pid, &rows, Some(50), Some(Value::Effect(3, [0; 3]))).is_err());
            assert!(Plan::build(pid, &rows, None, Some(Value::Effect(8, [0; 3]))).is_err());
        }
        assert!(!supported(0x5c));
    }

    #[test]
    fn naga_presets_require_all_three_exact_leds_once() {
        for (pid, tx) in [(0x50, 0x3f), (0x53, 0xff)] {
            let rows = [1, 5, 4].map(|zone| (led(tx, zone), Value::Brightness(zone + 20)));
            assert_eq!(mask(pid, &rows), Some(BASIC));
            for n in 0..3 {
                let mut partial = rows.to_vec();
                partial.remove(n);
                assert_eq!(mask(pid, &partial), None);
                let mut duplicate = rows.to_vec();
                duplicate.push(rows[n]);
                assert_eq!(mask(pid, &duplicate), None);
                let mut invalid = rows;
                invalid[n].1 = Value::Effect(1, [0; 3]);
                assert_eq!(mask(pid, &invalid), None);
            }
            assert_eq!(mask(if pid == 0x50 { 0x53 } else { 0x50 }, &rows), None);
        }
    }

    #[test]
    fn breathing_wave_and_reactive_use_standard_matrix_ids() {
        use presets::{Palette, Preset::*};
        let mask = mask(0x0221, &[(BACKLIGHT, Value::Brightness(30))]).unwrap();
        for (effect, data) in [
            (Value::Effect(2, [1, 2, 3]), vec![3, 1, 1, 2, 3]),
            (
                Value::Preset(Breathing(Palette::Pair([1, 2, 3], [4, 5, 6]))),
                vec![3, 2, 1, 2, 3, 4, 5, 6],
            ),
            (Value::Preset(Breathing(Palette::Random)), vec![3, 3]),
            (Value::Effect(3, [0; 3]), vec![4]),
            (
                Value::Preset(Wave {
                    direction: 2,
                    rate: 33,
                }),
                vec![1, 2],
            ),
            (
                Value::Preset(Reactive {
                    duration: 1,
                    color: [0, 1, 2],
                }),
                vec![2, 1, 0, 1, 2],
            ),
        ] {
            assert_eq!(encode(mask, effect).unwrap(), data);
        }
        assert!(
            encode(
                mask,
                Value::Preset(Wave {
                    direction: 1,
                    rate: 55
                })
            )
            .is_err()
        );
        assert!(encode(mask, Value::Effect(8, [0; 3])).is_err());
    }

    #[test]
    fn standard_matrix_never_uses_an_unrelated_led_or_overrides_extended_effects() {
        let row = (BACKLIGHT, Value::Brightness(33));
        assert!(mask(0x027a, &[row]).is_none());
        assert!(mask(0x0221, &[row, row]).is_none());
        assert!(mask(0x0214, &[row]).is_none());
        assert!(
            mask(
                0x027a,
                &[
                    (Control::BladeBrightness, row.1),
                    (
                        Control::Effect {
                            tx: 31,
                            zone: 5,
                            mask: 0x0e
                        },
                        Value::Effect(8, [0; 3])
                    )
                ]
            )
            .is_none()
        );
    }
}
