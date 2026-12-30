use super::*;
use crate::link::Transport;
use std::{cell::RefCell, rc::Rc};

#[derive(Default)]
struct Firmware {
    writes: Vec<[u8; 5]>,
    rejected: Option<u8>,
    corrupt: bool,
}

struct Port(Rc<RefCell<Firmware>>, [u8; 90]);
impl Transport for Port {
    fn send(&mut self, b: &[u8; 90]) -> Result<()> {
        // In particular, no Gaming Mode, Fn selector, charge or mode SET.
        assert_eq!(b[1], 31);
        assert_eq!(b[5], 3);
        assert!(matches!(
            &b[6..11],
            [24, 4, 0, 1 | 2, 0 | 1] | [0, 89, 0, 1, 0 | 1]
        ));
        let mut d = self.0.borrow_mut();
        d.writes.push(b[6..11].try_into().unwrap());
        self.1 = *b;
        self.1[0] = if d.rejected == Some(b[9]) { 3 } else { 2 };
        if d.corrupt {
            self.1[10] ^= 1;
        }
        self.1[88] = self.1[2..88].iter().fold(0, |n, u| n ^ u);
        Ok(())
    }
    fn recv(&mut self) -> Result<[u8; 90]> {
        Ok(self.1)
    }
}
fn port(pid: u16) -> (Link, Rc<RefCell<Firmware>>) {
    let d = Rc::new(RefCell::new(Firmware::default()));
    (
        Link {
            pid,
            io: Box::new(Port(d.clone(), [0; 90])),
        },
        d,
    )
}
const ALL: Snapshot = Snapshot {
    function: Some(true),
    gaming: Some(true),
    mode: Some("Balanced"),
    rate: Some(120000),
    charge: Some(true),
    vapor: Some(true),
    pad: Some(Pad::Enabled),
    mute: Mutes {
        speaker: Some(true),
        mic: Some(false),
    },
};
#[test]
fn only_explicitly_approved_indicators_on_the_matching_board() -> Result<()> {
    for (&pid, p) in PRODUCTS.iter() {
        let sound = matches!(pid, 0x02c5 | 0x02c6 | 0x02c7 | 0x02e0 | 0x02e1);
        let pad = matches!(pid, 0x02c7 | 0x02e1);
        if supported(pid) {
            assert_eq!(p.family, "Laptop");
            assert!(
                p.controls
                    .contains(&Control::Laptop(panel::Field::Trackpad))
            );
            assert_eq!(
                p.controls.contains(&Control::BladeGame),
                sound && pid != 0x02c5
            );
            assert_eq!(
                p.controls
                    .iter()
                    .any(|c| matches!(c, Control::FunctionRow { .. })),
                sound
            );
        }
        for audio in [false, true] {
            let (mut link, d) = port(pid);
            reflect(&mut link, audio, Snapshot::default(), ALL)?;
            let mut expected = vec![];
            if sound && audio {
                expected.extend([[24, 4, 0, 1, 1], [24, 4, 0, 2, 0]]);
            }
            if pad {
                expected.push([0, 89, 0, 1, 1]);
            }
            reflect(&mut link, audio, ALL, ALL)?;
            reflect(
                &mut link,
                audio,
                ALL,
                Snapshot {
                    pad: Some(Pad::External),
                    ..Default::default()
                },
            )?;
            assert_eq!(d.borrow().writes, expected, "{pid:04X}");
        }
    }
    assert_eq!(
        PRODUCTS.keys().filter(|pid| supported(**pid)).count(),
        if cfg!(target_os = "macos") { 0 } else { 15 }
    );
    Ok(())
}
#[test]
fn duplicate_releases_or_a_changed_fn_selector_do_not_replay_any_action() -> Result<()> {
    let (mut link, d) = port(0x02e1);
    let mut current = ALL;
    for _ in 0..5 {
        let before = current;
        current.function = Some(!before.function.unwrap());
        current.gaming = Some(!before.gaming.unwrap());
        reflect(&mut link, true, before, current)?;
        let changes = current.changes(before);
        assert_eq!(
            changes,
            Snapshot {
                function: current.function,
                gaming: current.gaming,
                ..Default::default()
            }
        );
    }
    assert!(d.borrow().writes.is_empty());
    let next = Snapshot {
        pad: Some(Pad::Disabled),
        mute: Mutes {
            speaker: Some(false),
            mic: Some(true),
        },
        ..current
    };
    reflect(&mut link, true, current, next)?;
    reflect(&mut link, true, next, next)?;
    assert_eq!(
        d.borrow().writes,
        [[24, 4, 0, 1, 0], [24, 4, 0, 2, 1], [0, 89, 0, 1, 0]]
    );
    for (a, b) in [
        (next, next),
        (next, Snapshot::default()),
        (Snapshot::default(), next),
    ] {
        assert_eq!(a.changes(b), Snapshot::default());
    }
    Ok(())
}
#[test]
fn a_rejected_or_mismatched_indicator_ack_stops_the_batch() {
    for corrupt in [true, false] {
        let (mut link, d) = port(0x02c7);
        d.borrow_mut().corrupt = corrupt;
        d.borrow_mut().rejected = Some(2);
        assert!(reflect(&mut link, true, Snapshot::default(), ALL).is_err());
        assert_eq!(d.borrow().writes.len(), if corrupt { 1 } else { 2 });
    }
}
