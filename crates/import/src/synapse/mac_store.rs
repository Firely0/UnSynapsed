//! Synapse 2 for Mac uses a Core Data binary store. Its Event fields have
//! different semantics from the XML used for portable Synapse exports.
use crate::bindings::{Sequence, Step, key_name};
use anyhow::{Result, ensure};

#[cfg(target_os = "macos")]
mod files;
#[cfg(target_os = "macos")]
mod native;
#[cfg(target_os = "macos")]
pub(super) use files::installed;
#[cfg(target_os = "macos")]
pub(super) use native::read;

const MAX_EVENTS: usize = 100_000;

enum Event {
    Keyboard { hid: i64, released: bool },
    Mouse { button: i64, released: bool },
    Delay(i64),
}

fn decode(name: &str, mut events: Vec<(i64, Event)>) -> Result<Sequence> {
    ensure!(
        (1..=MAX_EVENTS).contains(&events.len()),
        "Empty or oversized macro"
    );
    // Core Data relationships are sets. Tied positions cannot be repaired
    // using the enumeration order, which changes from one read to the next.
    events.sort_unstable_by_key(|(index, _)| *index);
    ensure!(
        events[0].0 >= 0 && events.windows(2).all(|pair| pair[0].0 != pair[1].0),
        "Invalid event order"
    );
    let mut buttons = 0;
    let mut steps = Vec::with_capacity(events.len());
    for (_, event) in events {
        // RzCoreDataController stores keyboard usages with their HID page,
        // mouse buttons starting at 1, and State set on release.
        steps.push(match event {
            Event::Keyboard { hid, released } => {
                ensure!(hid >> 16 == 7, "Unsupported HID usage page");
                let id = u8::try_from(hid & 0xffff)?;
                ensure!(key_name(id) != "?", "Unsupported keyboard usage");
                if released {
                    Step::Up(id)
                } else {
                    Step::Down(id)
                }
            }
            Event::Mouse { button, released } => {
                ensure!((1..=5).contains(&button), "Unsupported mouse button");
                super::mouse(&mut buttons, (button - 1) as u8, !released)?
            }
            Event::Delay(ms) => Step::Delay(u32::try_from(ms)?),
        });
    }
    super::checked(name, steps)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reconstructs_unordered_relationships_with_millisecond_delays() -> Result<()> {
        let seq = decode(
            "Shîft + back",
            vec![
                (
                    9,
                    Event::Mouse {
                        button: 4,
                        released: true,
                    },
                ),
                (
                    3,
                    Event::Mouse {
                        button: 4,
                        released: false,
                    },
                ),
                (7, Event::Delay(1234)),
                (
                    10,
                    Event::Keyboard {
                        hid: 0x700e1,
                        released: true,
                    },
                ),
                (
                    0,
                    Event::Keyboard {
                        hid: 0x700e1,
                        released: false,
                    },
                ),
                (1, Event::Delay(1)),
            ],
        )?;
        assert_eq!(seq.name, "Shîft + back");
        assert_eq!(
            seq.steps,
            [
                Step::Down(225),
                Step::Delay(1),
                Step::Buttons(8),
                Step::Delay(1234),
                Step::Buttons(0),
                Step::Up(225),
            ]
        );
        Ok(())
    }

    #[test]
    fn refuses_ambiguous_order_unknown_inputs_and_partial_presses() {
        for rows in [
            vec![(0, Event::Delay(1)), (0, Event::Delay(2))],
            vec![(-1, Event::Delay(1))],
            vec![(0, Event::Delay(-1))],
            vec![(0, Event::Delay(1_i64 << 32))],
            vec![(
                0,
                Event::Keyboard {
                    hid: 0x70004,
                    released: false,
                },
            )],
            vec![(
                0,
                Event::Mouse {
                    button: 1,
                    released: true,
                },
            )],
        ] {
            assert!(decode("Bad", rows).is_err());
        }
        for hid in [4, 0xc0004, 0x70104, 0x700ff] {
            let rows = [false, true]
                .map(|released| (i64::from(released), Event::Keyboard { hid, released }));
            assert!(decode("Bad key", rows.into()).is_err());
        }
        for button in [0, 6, 257] {
            let rows = [false, true]
                .map(|released| (i64::from(released), Event::Mouse { button, released }));
            assert!(decode("Bad button", rows.into()).is_err());
        }
    }
}
