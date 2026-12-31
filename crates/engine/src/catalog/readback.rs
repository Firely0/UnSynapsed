//! Interpret the worker's fresh rows without falling back to an editor draft,
//! a different zone, or a saved rate when only the receiver was queried.
use super::{
    Change, Control, Readings, Value, bands::order::Edit, listening, polling, speakers::Curve,
};

/// Evidence that can survive an error in a single reviewed edit. A timeout
/// without one of these markers says nothing about whether a write landed.
/// Never use this as permission to retry, persist a value or skip a read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WriteEvidence {
    NotSent,
    Sent,
    /// The host accepted a manual choice and stopped its previous
    /// rule, but the panel refresh failed. No value is confirmed.
    RuleStopped {
        sent: bool,
    },
    Different(Value),
    Dedicated(crate::device::Difference),
    Equalizer {
        step: super::bands::order::Step,
        recovered: bool,
    },
}

impl Value {
    pub fn app_rule(self) -> bool {
        matches!(
            self,
            Self::GameOnly | Self::FullscreenOnly | Self::AudioMode(listening::Mode::Smart)
        )
    }
}

/// Only for a successful command and its own refresh, on the same connection
/// and slot. An error followed by a recovery read never confirms a save.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Readback {
    Confirmed,
    /// The worker overlays these rules on the binary hardware state.
    AppRule,
    Different {
        actual: Value,
        saved_rate: Option<(u8, u16)>,
    },
    Unavailable,
}

pub(super) fn reading(rows: &Readings, control: Control) -> Option<(Control, Value)> {
    // A new read carries the *new* stored rate. The slot, protocol, receiver
    // and live query size must still match. Never treat a fallback profile
    // query as confirmation of a live receiver write.
    let mut matches = rows.iter().filter(|(c, _)| {
        let mut actual = *c;
        if let (
            Some((_, old)),
            Control::FastPolling {
                query: polling::Query::Both { saved, .. },
                ..
            },
        ) = (control.saved_polling(), &mut actual)
        {
            *saved = old;
        }
        actual == control
    });
    let (c, v) = matches.next()?;
    matches.next().is_none().then_some((*c, *v.as_ref().ok()?))
}

impl Change {
    pub(super) fn refreshed(self, rows: &Readings) -> Option<(Control, Value)> {
        if let (Control::Gamepad(setting), Value::Trigger(previous)) = (self.control, self.previous)
        {
            return setting.trigger_readback(previous, rows);
        }
        reading(rows, self.control)
    }

    // Also used before remembering a setting for reconnect. Never turn an EQ
    // ordering command into permission to replay it, or save an unedited curve.
    pub(super) fn matches_setting(self, fresh: Control, actual: Value) -> bool {
        if let Some((_, hz)) = fresh.saved_polling()
            && self.next != Value::Polling(hz)
        {
            return false;
        }
        self.next == actual
            || match (self.next, actual) {
                (Value::Dynamic(want), Value::Dynamic(have)) => have.matches(want),
                (Value::StoreEq(Edit::Activate(id)), Value::StoredEq(board)) => board.active == id,
                (Value::BandEq(v), Value::BandEq(bank)) => {
                    v.gains.is_none() && bank.selection() == v
                }
                (Value::HeadphoneEq(v), Value::HeadphoneEq(bank)) => {
                    v.gains.is_none() && bank.selection() == v
                }
                (Value::MicEq(v), Value::MicEq(bank)) => v.gains.is_none() && bank.selection() == v,
                _ => false,
            }
    }

    pub fn readback(self, rows: &Readings) -> Readback {
        if matches!(self.control, Control::BluetoothEq(_)) {
            return super::ble::equalizer::readback(self, rows);
        }
        let Some((fresh, actual)) = self.refreshed(rows) else {
            return Readback::Unavailable;
        };
        if actual.app_rule() {
            return if actual == self.next {
                Readback::AppRule
            } else {
                Readback::Unavailable
            };
        }
        // A changing RPM or an auto-exposure sample is independent of the
        // reviewed setting. Use the same tests as the device's write path.
        let confirmed = match (self.previous, self.next, actual) {
            (Value::Vent(old), Value::Vent(want), Value::Vent(have)) => have.confirms(want, old),
            (_, Value::Picture(want), Value::Picture(have)) => have.same(want),
            (_, Value::Optics(want), Value::Optics(have)) if let Control::Camera(p) = fresh => {
                p.confirms(have, want)
            }
            // Recall selects the existing Custom bank. It never uploads
            // bands or authorizes replay of a curve on reconnect.
            (_, Value::SpeakerEq(Curve::RecallCustom), Value::SpeakerEq(have)) => {
                fresh == Control::PlaybackEq
                    && super::speakers::controls(self.pid) == Some(fresh)
                    && matches!(have, Curve::Custom(_))
                    && have.valid()
            }
            (Value::StoredEq(old), Value::StoreEq(edit), Value::StoredEq(bank)) => match edit {
                Edit::Activate(id) => bank.active == id,
                Edit::Play(id) => bank.active == id && bank.processing == Some(true),
                Edit::Power(on) => {
                    let mut expected = old;
                    expected.processing = Some(on);
                    bank == expected
                }
                Edit::Curve(gains) => {
                    old.active == bank.active
                        && bank.gains == gains
                        && (old.processing.is_none() || bank.processing == Some(true))
                }
                Edit::Replace { out, with } => {
                    !bank.ids.contains(&out)
                        && old
                            .ids
                            .iter()
                            .zip(bank.ids)
                            .any(|(&a, b)| a == out && b == with)
                }
                Edit::Place {
                    id,
                    enabled,
                    before,
                } => {
                    let mut order = bank
                        .ids
                        .into_iter()
                        .filter(|&v| bank.is_enabled(v) == enabled);
                    order.any(|v| v == id) && order.next() == before
                }
            },
            _ => self.matches_setting(fresh, actual),
        };
        if confirmed {
            Readback::Confirmed
        } else {
            Readback::Different {
                actual,
                saved_rate: fresh.saved_polling(),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::vent::Reading;

    #[test]
    fn only_one_successful_read_of_the_reviewed_zone_can_confirm_brightness() {
        let zone = |zone| Control::Brightness {
            tx: 31,
            extended: true,
            zone,
        };
        let change = Change {
            pid: 0x0275,
            control: zone(5),
            previous: Value::Brightness(255),
            next: Value::Brightness(56),
        };
        let edited = (zone(5), Ok(change.next));
        let other = (zone(6), Ok(change.next));
        let failed = (zone(5), Err("Read timed out".to_owned()));
        for rows in [
            vec![other.clone()],
            vec![failed.clone(), other.clone()],
            vec![edited.clone(), failed],
            vec![edited.clone(), edited.clone()],
        ] {
            assert_eq!(change.readback(&rows), Readback::Unavailable);
        }
        assert_eq!(
            change.readback(&vec![other.clone(), edited]),
            Readback::Confirmed
        );
        assert_eq!(
            change.readback(&vec![other, (zone(5), Ok(change.previous))]),
            Readback::Different {
                actual: change.previous,
                saved_rate: None
            }
        );
    }

    #[test]
    fn a_live_rate_does_not_confirm_another_profile_receiver_or_stored_rate() {
        let receiver = Some((0xf1d, true));
        let rate = |slot, receiver, live_size, saved| Control::FastPolling {
            tx: 31,
            max: 8000,
            store_tx: Some(31),
            query: polling::Query::Both {
                slot,
                receiver,
                live_size,
                saved,
            },
        };
        let change = Change {
            pid: 0xb6,
            control: rate(2, receiver, 1, 1000),
            previous: Value::Polling(1000),
            next: Value::Polling(8000),
        };
        let result = |control, actual| change.readback(&vec![(control, Ok(actual))]);
        for unrelated in [
            rate(1, receiver, 1, 8000),
            rate(2, None, 1, 8000),
            rate(2, receiver, 2, 8000),
        ] {
            assert_eq!(result(unrelated, change.next), Readback::Unavailable);
        }
        assert_eq!(
            result(change.control, change.next),
            Readback::Different {
                actual: change.next,
                saved_rate: Some((2, 1000))
            }
        );
        let fresh = rate(2, receiver, 1, 8000);
        assert_eq!(
            result(fresh, change.previous),
            Readback::Different {
                actual: change.previous,
                saved_rate: Some((2, 8000))
            }
        );
        assert_eq!(result(fresh, change.next), Readback::Confirmed);
    }

    #[test]
    fn a_software_policy_is_not_a_firmware_read() {
        for (control, next) in [
            (Control::GameMode { live: true }, Value::GameOnly),
            (Control::BladeGame, Value::FullscreenOnly),
            (
                Control::Listening(listening::Field::Latency),
                Value::AudioMode(listening::Mode::Smart),
            ),
        ] {
            let edit = Change {
                pid: 1,
                control,
                previous: Value::Toggle(false),
                next,
            };
            assert_eq!(edit.readback(&vec![(control, Ok(next))]), Readback::AppRule);
            assert_ne!(
                edit.readback(&vec![(control, Ok(edit.previous))]),
                Readback::Confirmed
            );
        }
    }

    #[test]
    fn split_fan_targets_must_confirm_the_requested_side_and_leave_the_other_alone() {
        let before = |firmware, step| {
            Value::Vent(Reading::PadTargets {
                firmware,
                software: [1, step],
            })
        };
        let edit = Change {
            pid: crate::catalog::vent::PAD,
            control: Control::Vent(1),
            previous: before([6, 0], 20),
            next: Value::Vent(Reading::Pad {
                software: true,
                mode: 1,
                step: 31,
            }),
        };
        let result = |actual| edit.readback(&vec![(edit.control, Ok(actual))]);
        assert_eq!(result(before([6, 0], 31)), Readback::Confirmed);
        for changed in [edit.previous, before([5, 0], 31)] {
            assert_eq!(
                result(changed),
                Readback::Different {
                    actual: changed,
                    saved_rate: None
                }
            );
        }
    }
}
