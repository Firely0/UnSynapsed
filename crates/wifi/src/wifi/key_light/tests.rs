use super::*;
use crate::wifi::tests::variable;
use std::{
    io::{Cursor, Read, Write},
    net::Ipv4Addr,
    sync::{Arc, Mutex},
};
type Writes = Arc<Mutex<Vec<Vec<u8>>>>;

struct Script {
    input: Cursor<Vec<u8>>,
    writes: Writes,
}
impl Read for Script {
    fn read(&mut self, b: &mut [u8]) -> std::io::Result<usize> {
        self.input.read(b)
    }
}
impl Write for Script {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        if b[7] < 128 && b[6] != 0x12 {
            self.writes.lock().unwrap().push(b[6..b.len() - 2].to_vec());
        }
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn light(i: u8) -> Light {
    Light {
        pid: KEY_LIGHT,
        ip: Ipv4Addr::new(192, 168, 0, 11 + i),
        mac: [2, 3, 4, 5, 6, i],
    }
}
fn identity(script: &mut Vec<u8>, l: Light) {
    script.extend(variable(0x12, 0x8d, &l.pid.to_be_bytes()));
    script.extend(variable(0x12, 0x89, &l.mac));
}
fn owner(script: &mut Vec<u8>, busy: bool) {
    let bytes = if busy {
        [1, 2, 3, 4, 5, 6, 7, 0]
    } else {
        [0; 8]
    };
    script.extend(variable(0, 0xc9, &bytes));
}
fn session(data: Vec<u8>, writes: &Writes) -> Result<Session<Script>> {
    Session::start(Script {
        input: Cursor::new(data),
        writes: writes.clone(),
    })
}

#[test]
fn linked_roster_rejects_duplicates_invalid_peers_and_oversized_requests_before_connecting() {
    let start = light(0);
    let white = Setting::White(10);
    assert!(KeyPlan::new(start, &[], white).is_err());
    assert!(KeyPlan::new(start, &(1..=11).map(light).collect::<Vec<_>>(), white).is_err());
    for other in [
        Light {
            pid: 0x30d,
            ..light(1)
        },
        Light {
            mac: start.mac,
            ..light(1)
        },
        Light {
            ip: start.ip,
            ..light(1)
        },
        Light {
            ip: Ipv4Addr::LOCALHOST,
            ..light(1)
        },
        Light {
            mac: [0; 6],
            ..light(1)
        },
    ] {
        assert!(KeyPlan::new(start, &[other], white).is_err());
        assert!(KeyPlan::new(other, &[start], white).is_err());
    }
    assert!(KeyPlan::new(start, &[light(1)], Setting::Power(true)).is_err());
    assert!(KeyPlan::new(start, &[light(1)], Setting::ColorMode(1)).is_err());
}

#[test]
fn reviewed_keys_skip_stale_busy_or_unsafe_targets_and_report_every_light_in_order() {
    let writes: [Writes; 11] = Default::default();
    let units: Vec<_> = (0..11).map(light).collect();
    let plan = KeyPlan::new(units[0], &units[1..], Setting::White(70)).unwrap();
    let fixture = |commit: bool, l: Light| -> Result<Session<Script>> {
        let id = l.mac[5];
        if id == 9 {
            anyhow::bail!("not connected")
        }
        let mut r = variable(0x12, 2, &[]);
        identity(&mut r, if id == 5 { light(91) } else { l });
        owner(&mut r, id == 3);
        r.extend(variable(15, 0x84, &[0, 0, u8::from(id == 4)]));
        // A fresh 21 and a saved 20 round to the same displayed
        // percentage. Only the raw comparison can reject this stale row.
        let before = if id == 2 {
            raw_level(70)
        } else if commit && id == 1 {
            21
        } else {
            20
        };
        r.extend(variable(3, 0x83, &[0, 32, before]));
        if commit {
            identity(&mut r, if id == 7 { light(90) } else { l });
            owner(&mut r, id == 6);
            r.extend(variable(3, 3, &[]));
            let after = if id == 8 {
                raw_level(70) - 1
            } else {
                raw_level(70)
            };
            r.extend(variable(3, 0x83, &[0, 32, after]));
        }
        session(r, &writes[id as usize])
    };
    let review = plan.review_with(|l| fixture(false, l));
    assert_eq!(review.ready(), 6);
    assert_eq!(review.items().len(), 11);
    assert!(writes.iter().all(|log| log.lock().unwrap().is_empty()));
    let results = review.apply_with(|l| fixture(true, l));
    assert_eq!(results.len(), 11);
    for (index, (l, result)) in results.into_iter().enumerate() {
        assert_eq!(l, units[index]);
        match index {
            0 | 10 => assert_eq!(result, Ok(true)),
            2 => assert_eq!(result, Ok(false)),
            _ => assert!(result.is_err(), "{index}"),
        }
        let commands = writes[index].lock().unwrap();
        if matches!(index, 0 | 8 | 10) {
            assert_eq!(*commands, vec![vec![3, 3, 0, 32, raw_level(70)]]);
        } else {
            assert!(commands.is_empty());
        }
    }
}

#[test]
fn linked_wave_keeps_each_lights_own_direction_and_checks_each_advertisement() {
    use crate::catalog::{Value, presets::Preset};
    let first = light(0);
    let mut raw = variable(0x12, 2, &[]);
    raw.extend(variable(15, 0x81, &[5, 3, 4]));
    raw.extend(variable(15, 0x82, &[0, 5, 4, 1, 40, 0]));
    let writes = Writes::default();
    let effect = session(raw, &writes).unwrap().effects(KEY_LIGHT).unwrap();
    let request = Setting::Effect(
        effect,
        Value::Preset(Preset::Wave {
            direction: 1,
            rate: 55,
        }),
    );
    let plan = KeyPlan::new(first, &[light(1), light(2), light(3)], request).unwrap();
    let review = plan.review_with(|l| {
        let id = l.mac[5];
        let mut r = variable(0x12, 2, &[]);
        identity(&mut r, l);
        owner(&mut r, false);
        r.extend(variable(3, 0x83, &[0, 32, if id == 3 { 39 } else { 38 }]));
        if id == 2 {
            r.extend(variable(15, 0x81, &[5, 3]));
            r.extend(variable(15, 0x82, &[0, 5, 3, 0, 0, 0]));
        } else {
            r.extend(variable(15, 0x81, &[5, 3, 4]));
            r.extend(variable(15, 0x82, &[0, 5, 4, 1 + id, 40, 0]));
        }
        session(r, &writes)
    });
    assert_eq!(review.ready(), 2);
    for (light, row) in review.items() {
        if light.mac[5] >= 2 {
            assert!(row.is_err());
            continue;
        }
        let Setting::Effect(_, Value::Preset(Preset::Wave { direction, rate })) =
            row.as_ref().unwrap().next()
        else {
            panic!()
        };
        assert_eq!((direction, rate), (light.mac[5] + 1, 55));
    }
    assert!(writes.lock().unwrap().is_empty());
}
