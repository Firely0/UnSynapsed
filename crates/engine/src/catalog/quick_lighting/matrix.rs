//! Standard LED matrix presets (03/0A). rzDevice25LedMatrix and its Blade
//! variants use just one effect for the keyboard. They acknowledge writes
//! but don't expose the previous effect through the 0F/82 zone reader.
//! Never project this path onto an onboard profile or an automatic restore.
use super::{Control, Link, PRODUCTS, Value, presets};
use anyhow::{Context, Result, bail, ensure};

const KEYS: Control = Control::Brightness {
    tx: 0xff,
    extended: false,
    zone: 5,
};

/// Connection allowlist, checked against the standard matrix type and
/// transaction in OpenRGB's Controllers/RazerController/RazerDevices.cpp.
/// This is independent of the transaction used to read brightness.
fn endpoint(pid: u16) -> Option<(u8, Control)> {
    Some(match pid {
        0x0203 | 0x0209 | 0x0211 | 0x0216 | 0x021a | 0x0221 => (0x3f, KEYS),
        0x0233 | 0x0234 | 0x0239 | 0x023a | 0x023b | 0x0240 | 0x0245 | 0x0246 | 0x024a | 0x024c
        | 0x024d | 0x0252 | 0x0253 | 0x0255 | 0x0256 | 0x0259 | 0x0268 | 0x026d | 0x026f
        | 0x0270 | 0x0276 | 0x0279 => (0x3f, Control::BladeBrightness),
        0x027a => (0x1f, Control::BladeBrightness),
        _ => return None,
    })
}

pub fn supported(pid: u16) -> bool {
    endpoint(pid).is_some()
}

/// Preserve a working extended editor. A logo or a different keyboard
/// cannot authorize a standard keyboard preset.
fn guard(pid: u16, rows: &[(Control, Value)]) -> Option<(Control, Value)> {
    let (_, control) = endpoint(pid)?;
    if !PRODUCTS.get(&pid)?.controls.contains(&control)
        || rows
            .iter()
            .any(|(c, _)| matches!(c, Control::Effect { .. }))
    {
        return None;
    }
    let mut found = rows.iter().filter(|r| r.0 == control);
    let &row = found.next()?;
    (found.next().is_none() && matches!(row.1, Value::Brightness(_))).then_some(row)
}

pub fn mask(pid: u16, rows: &[(Control, Value)]) -> Option<u16> {
    let (control, _) = guard(pid, rows)?;
    // Static, Breathing and Spectrum Cycling. Only enable directional
    // Wave and Reactive on the BlackWidows with those firmware effects.
    Some(if control == KEYS { 0x3e } else { 0x0e })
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
    before: (Control, Value),
    effect: Value,
}

impl Command {
    pub(super) fn prepare(pid: u16, rows: &[(Control, Value)], effect: Value) -> Result<Self> {
        let before = guard(pid, rows).context("Read the keyboard brightness first.")?;
        encode(mask(pid, rows).unwrap_or_default(), effect)?;
        Ok(Self {
            pid,
            before,
            effect,
        })
    }

    pub(super) fn confirmation(&self) -> String {
        format!(
            "\n{}\n\nThis replaces the keyboard lighting. The previous effect cannot be read or restored automatically. Close other RGB apps first.",
            self.effect.display()
        )
    }

    pub(super) fn apply(&self, link: &mut Link, allowed: &[(Control, Value)]) -> Result<()> {
        let pid = link.pid;
        ensure!(
            pid == self.pid
                && guard(pid, allowed) == Some(self.before)
                && self.before.0.read(link)? == self.before.1,
            "Keyboard lighting changed. Read controls again."
        );
        let (tx, _) = endpoint(pid).context("Wrong lighting connection")?;
        let data = encode(mask(pid, allowed).unwrap_or_default(), self.effect)?;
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

    struct Keys {
        writes: Rc<RefCell<Vec<[u8; 90]>>>,
        level: u8,
        reject: bool,
        reply: [u8; 90],
    }
    impl Transport for Keys {
        fn send(&mut self, packet: &[u8; 90]) -> Result<()> {
            let mut r = *packet;
            r[0] = 2;
            match &r[5..] {
                [3, 3, 0x83, 1, 5, ..] => r[10] = self.level,
                [_, 3, 10, ..] => {
                    self.writes.borrow_mut().push(*packet);
                    if self.reject {
                        r[0] = 3;
                    }
                }
                _ => panic!("Unexpected keyboard report {:?}", &packet[1..11]),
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
        let (_, control) = endpoint(pid).unwrap();
        let rows = vec![(control, Value::Brightness(101))];
        let plan = Plan::build(pid, &rows, None, Some(Value::Effect(1, [30, 80, 4]))).unwrap();
        assert!(plan.external() && plan.live_edits().is_empty());
        let writes = Rc::new(RefCell::new(vec![]));
        let link = Link {
            pid,
            io: Box::new(Keys {
                writes: writes.clone(),
                level,
                reject,
                reply: [0; 90],
            }),
        };
        let mut session = Session(Some((link, rows)), None, None);
        assert_eq!(
            session.apply_quick_lighting(plan).is_ok(),
            !reject && level == 101
        );
        writes.take()
    }

    #[test]
    fn standard_presets_recheck_the_keyboard_and_never_retry_a_failed_write() {
        for pid in PRODUCTS.keys().copied().filter(|pid| supported(*pid)) {
            let writes = apply(pid, 101, false);
            assert_eq!(writes.len(), 1);
            assert_eq!(writes[0][1], if pid == 0x027a { 0x1f } else { 0x3f });
            assert_eq!(&writes[0][5..12], &[4, 3, 10, 6, 30, 80, 4]);
        }
        assert!(apply(0x0221, 82, false).is_empty());
        assert_eq!(apply(0x027a, 101, true).len(), 1);
    }

    #[test]
    fn breathing_wave_and_reactive_use_standard_matrix_ids() {
        use presets::{Palette, Preset::*};
        let mask = mask(0x0221, &[(KEYS, Value::Brightness(30))]).unwrap();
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
        let row = (KEYS, Value::Brightness(33));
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
