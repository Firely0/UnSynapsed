use super::*;
use crate::{
    catalog::{Control, PRODUCTS, presets::Preset},
    link::Transport,
};
use std::sync::{Arc, Mutex};

#[derive(Default)]
struct Pad {
    light: [u8; 2],
    enabled: bool,
    failed: bool,
    decline_fast_charge: bool,
    drift: bool,
    mismatch: bool,
    writes: Vec<Vec<u8>>,
    effect: Vec<u8>,
}

struct Usb {
    p: Arc<Mutex<Pad>>,
    reply: [u8; 90],
}
impl Transport for Usb {
    fn send(&mut self, p: &[u8; 90]) -> Result<()> {
        assert_eq!((p[1], p[6]), (TX, CLASS));
        let mut pad = self.p.lock().unwrap();
        self.reply = *p;
        let input = &p[8..8 + usize::from(p[5])];
        if p[7] < 128 {
            pad.writes.push(input.to_vec());
        }
        let body = match (p[7], input) {
            (0x90, [0]) => vec![u8::from(pad.enabled)],
            (0x10, [x @ 0..=1]) => {
                pad.enabled = *x == 1;
                vec![]
            }
            (0x84, [1, z @ 32..=33, 0]) => {
                vec![1, *z ^ u8::from(pad.mismatch), pad.light[*z as usize - 32]]
            }
            (4, [1, z @ 32..=33, n]) => {
                if pad.failed && *z == 33 {
                    if pad.drift {
                        pad.light[0] = 100;
                    }
                    bail!("Unavailable")
                }
                pad.light[*z as usize - 32] = *n;
                vec![]
            }
            (0x81, [zone, ..]) => vec![*zone, 1, 2, 3, 4],
            (0x82, [1, z, ..]) => {
                if pad.effect.is_empty() {
                    vec![1, *z, 3, 0, 0, 0]
                } else {
                    pad.effect.clone()
                }
            }
            (2, [1, 0 | 32..=34, ..]) => {
                pad.effect = input.to_vec();
                vec![]
            }
            _ => panic!("Unexpected command {:02x} {input:?}", p[7]),
        };
        self.reply[0] = if pad.decline_fast_charge && p[7] == 4 && input[1] == 33 {
            3
        } else {
            2
        };
        self.reply[5] = body.len() as u8;
        self.reply[8..8 + body.len()].copy_from_slice(&body);
        self.reply[88] = self.reply[2..88].iter().fold(0, |a, b| a ^ b);
        Ok(())
    }
    fn recv(&mut self) -> Result<[u8; 90]> {
        Ok(self.reply)
    }
}
fn fixture(p: Pad) -> (Link, Arc<Mutex<Pad>>) {
    let p = Arc::new(Mutex::new(p));
    (
        Link {
            pid: PID,
            io: Box::new(Usb {
                p: p.clone(),
                reply: [0; 90],
            }),
        },
        p,
    )
}
#[test]
fn charge_states_use_independent_stored_regions_and_priority() -> Result<()> {
    for f in FIELDS {
        assert!(PRODUCTS[&PID].controls.contains(&Control::Pad(f)));
    }
    for (region, f) in [
        (0, Field::Idle),
        (32, Field::Charge),
        (33, Field::Fast),
        (34, Field::Full),
    ] {
        let (mut link, p) = fixture(Pad::default());
        let ctrl = Control::Pad(f);
        let before = ctrl.read(&mut link)?;
        let next = Value::Preset(Preset::Wave {
            direction: 2,
            rate: 16,
        });
        ctrl.change(&mut link, before, next)?;
        assert_eq!(p.lock().unwrap().effect, [1, region, 4, 2, 16, 0]);
        assert_eq!(ctrl.read(&mut link)?, next);
        Field::Priority.change(&mut link, Value::Toggle(false), Value::Toggle(true))?;
        assert!(p.lock().unwrap().enabled);
    }
    Ok(())
}
#[test]
fn a_second_charging_zone_rejection_only_restores_the_first_zone() {
    let light = [41, 10];
    let (mut link, state) = fixture(Pad {
        light,
        decline_fast_charge: true,
        ..Default::default()
    });
    assert!(
        Field::ChargingLevel
            .change(
                &mut link,
                Value::ChargingLevels(light),
                Value::ChargingLevels([99; 2]),
            )
            .is_err()
    );
    let pad = state.lock().unwrap();
    assert_eq!(pad.light, [41, 99]);
    assert_eq!(pad.writes, [[1, 32, 99], [1, 33, 99], [1, 32, 41]]);
}

#[test]
fn a_partial_brightness_change_restores_only_our_byte() {
    for (failed, drift, mismatch, expected) in [
        (false, false, false, [99, 99]),
        (true, false, false, [41, 10]),
        (true, true, false, [100, 10]),
        (false, false, true, [41, 10]),
    ] {
        let light = [41, 10];
        let (mut link, p) = fixture(Pad {
            failed,
            drift,
            mismatch,
            light,
            ..Default::default()
        });
        let r = Field::ChargingLevel.change(
            &mut link,
            Value::ChargingLevels(light),
            Value::ChargingLevels([99; 2]),
        );
        assert_eq!(r.is_ok(), !failed && !mismatch);
        let pad = p.lock().unwrap();
        assert_eq!(pad.light, expected);
        if mismatch {
            assert!(pad.writes.is_empty());
        }
        assert!(
            pad.writes
                .iter()
                .all(|v| matches!(v.as_slice(), [1, 32 | 33, _]))
        );
    }
}
