//! A speaker can return the entire Custom bank even when the user only
//! chose a preset. Reconnect must distinguish those two kinds of edits.
use super::*;
use crate::catalog::speakers::{Curve, leviathan, presets::Bank, v2};

const EQ: Control = Control::PlaybackEq;
const RECALL: [u16; 3] = [leviathan::PRO, leviathan::X, v2::PRO];
const SPEAKERS: [u16; 5] = [leviathan::PRO, leviathan::X, v2::PRO, v2::V2, v2::X];

fn speaker(pid: u16, arrival: u64) -> Unit {
    Unit::new(pid, b"speakers", arrival)
}

fn eq(pid: u16, preset: Bank, level: u8) -> Value {
    if leviathan::supported(pid) {
        Value::SoundbarEq(leviathan::Equalizer::from_registers(pid, preset, [level; 10]).unwrap())
    } else {
        assert!(v2::supported(pid));
        Value::NommoEq(v2::Equalizer {
            preset,
            bands: [level as i8; 10],
        })
    }
}

fn confirm(book: &mut Book, pid: u16, previous: Value, next: Value, actual: Value) {
    let change = Change {
        pid,
        control: EQ,
        previous,
        next,
    };
    Edit::new(speaker(pid, 1), "Desk".into(), change)
        .unwrap()
        .confirm(&vec![(EQ, Ok(actual))], book);
}

fn saved_after(pid: u16, previous: Value, next: Value) -> Result<Saved> {
    let mut book = Book::new();
    confirm(&mut book, pid, previous, next, next);
    let reloaded: Book = serde_json::from_slice(&serde_json::to_vec(&book)?)?;
    let unit = speaker(pid, 2);
    assert!(!reloaded.contains_key(&Unit::new(pid, b"second", 1).folder()));
    let device = &reloaded[&unit.folder()];
    assert!(device.shared.is_none());
    Ok(device.profiles["Desk"].clone())
}

fn replay(pid: u16, saved: &Saved, current: Value) -> Result<Vec<Value>> {
    let mut targets = Vec::new();
    if let Some(request) = Request::from_profile(speaker(pid, 2), saved, None, &[], None) {
        request.run(
            |_| false,
            |edit| {
                let mut actual = current;
                if let Some(change) = edit {
                    assert_eq!(change.control, EQ);
                    assert_eq!(change.pid, pid);
                    assert_eq!(change.previous, current);
                    actual = change.next;
                    targets.push(actual);
                }
                Ok(vec![(EQ, Ok(actual))])
            },
        )?;
    }
    Ok(targets)
}

impl Request {
    /// Run reconnect against the numbered-report test links in catalog/audio.
    pub(in crate::catalog) fn exercise_speaker_restore(
        link: &mut crate::link::Link,
        previous: Value,
        selected: Value,
    ) -> Result<usize> {
        let saved = saved_after(link.pid, previous, selected)?;
        let request = Self::from_profile(speaker(link.pid, 2), &saved, None, &[], None).unwrap();
        request.run(
            |_| false,
            |edit| {
                if let Some(change) = edit {
                    assert_eq!(change.control, EQ);
                    EQ.change(link, change.previous, change.next)?;
                }
                Ok(vec![(EQ, Ok(EQ.read(link)?))])
            },
        )
    }
}

#[test]
fn recalling_custom_never_replays_the_observed_bands_on_reconnect() -> Result<()> {
    for pid in RECALL {
        let old = eq(pid, Bank::Game, 4);
        let recalled = eq(pid, Bank::Custom, 4);
        let saved = saved_after(pid, old, recalled)?;
        let current = eq(pid, Bank::Custom, 7);
        assert_eq!(replay(pid, &saved, current)?, vec![], "{pid:04X}");
        assert_eq!(
            replay(pid, &saved, eq(pid, Bank::Music, 7))?,
            [current],
            "{pid:04X}"
        );
    }
    Ok(())
}

#[test]
fn old_custom_records_cannot_authorize_unedited_bands() -> Result<()> {
    for pid in SPEAKERS {
        let old = eq(pid, Bank::Custom, 4);
        let legacy = Saved {
            values: BTreeMap::from([(setting_key(EQ), Target::Setting(old))]),
            ..Default::default()
        };
        let legacy: Saved = serde_json::from_slice(&serde_json::to_vec(&legacy)?)?;
        let current = eq(pid, Bank::Custom, 7);
        let writes = replay(pid, &legacy, current)?;
        if RECALL.contains(&pid) {
            assert!(writes.is_empty(), "{pid:04X}: {writes:?}");
            assert_eq!(replay(pid, &legacy, eq(pid, Bank::Movie, 7))?, [current]);
        } else {
            // V2 and V2 X have no selector for Custom. An existing
            // Custom record on those models required a verified upload.
            assert_eq!(writes, [old]);
        }
    }
    Ok(())
}

#[test]
fn older_desktop_readers_can_ignore_new_speaker_receipts() -> Result<()> {
    // Prior readers required a known Target tag for every values entry.
    // They should load the rest of the record with no speaker write.
    #[derive(serde::Deserialize)]
    enum PriorTarget {
        Setting(Value),
        Equalizer {},
    }
    #[derive(serde::Deserialize)]
    struct PriorSaved {
        paused: bool,
        values: BTreeMap<String, PriorTarget>,
    }

    for pid in SPEAKERS {
        for target in [eq(pid, Bank::Music, 0), eq(pid, Bank::Custom, 4)] {
            let mut saved = saved_after(pid, eq(pid, Bank::Game, 0), target)?;
            saved
                .values
                .insert("additional".into(), Target::Setting(Value::Toggle(true)));
            let json = serde_json::to_vec(&saved)?;
            let prior: PriorSaved = serde_json::from_slice(&json)?;
            assert!(!prior.paused);
            assert_eq!(prior.values.len(), 1);
            assert!(matches!(
                prior.values["additional"],
                PriorTarget::Setting(Value::Toggle(true))
            ));
            assert_eq!(replay(pid, &saved, eq(pid, Bank::Game, 0))?, [target]);
        }
    }
    Ok(())
}

#[test]
fn confirmed_custom_band_edits_remain_exact_after_restart() -> Result<()> {
    for pid in SPEAKERS {
        let old = eq(pid, Bank::Custom, 4);
        let edited = eq(pid, Bank::Custom, 5);
        let saved = saved_after(pid, old, edited)?;
        assert_eq!(replay(pid, &saved, old)?, [edited], "{pid:04X}");
        assert!(replay(pid, &saved, edited)?.is_empty());
        assert_eq!(replay(pid, &saved, eq(pid, Bank::Movie, 6))?, [edited]);
    }
    Ok(())
}

#[test]
fn named_speaker_presets_use_the_current_dormant_bank() -> Result<()> {
    for pid in SPEAKERS {
        let old = eq(pid, Bank::Game, 4);
        let selected = eq(pid, Bank::Music, if pid == v2::X { 0 } else { 4 });
        let saved = saved_after(pid, old, selected)?;
        for saved in [
            saved,
            Saved {
                values: BTreeMap::from([(setting_key(EQ), Target::Setting(selected))]),
                ..Default::default()
            },
        ] {
            let current = eq(pid, Bank::Music, 6);
            assert!(replay(pid, &saved, current)?.is_empty(), "{pid:04X}");
            let writes = replay(pid, &saved, eq(pid, Bank::Movie, 6))?;
            if pid == v2::X {
                // A selector on the X would erase the new gains.
                assert!(writes.is_empty());
                assert_eq!(replay(pid, &saved, eq(pid, Bank::Movie, 0))?, [selected]);
            } else {
                assert_eq!(writes, [current], "{pid:04X}");
            }
        }
    }
    Ok(())
}

#[test]
fn classic_speaker_recall_retires_the_previous_approval_without_uploading() -> Result<()> {
    for pid in [0x570, 0x5a2, 0xf66] {
        let mut book = Book::new();
        let game = Value::SpeakerEq(Curve::Game);
        let custom = Value::SpeakerEq(Curve::Custom([7; 10]));
        confirm(&mut book, pid, custom, game, game);
        let recall = Value::SpeakerEq(Curve::RecallCustom);
        confirm(&mut book, pid, game, recall, game);
        let key = speaker(pid, 2).folder();
        assert_eq!(replay(pid, &book[&key].profiles["Desk"], custom)?, [game]);
        confirm(&mut book, pid, game, recall, custom);
        let saved = &book[&key].profiles["Desk"];
        assert!(replay(pid, saved, custom)?.is_empty(), "{pid:04X}");
        assert!(replay(pid, saved, Value::SpeakerEq(Curve::Music))?.is_empty());
    }
    Ok(())
}

#[test]
fn unevidenced_or_mismatched_speaker_approvals_never_reach_a_write() -> Result<()> {
    for pid in SPEAKERS {
        let game = eq(pid, Bank::Game, 2);
        let custom = eq(pid, Bank::Custom, 4);
        let mut book = Book::new();
        confirm(&mut book, pid, game, custom, eq(pid, Bank::Custom, 3));
        assert!(book.is_empty(), "{pid:04X}");
        let other = if pid == leviathan::PRO {
            leviathan::X
        } else {
            leviathan::PRO
        };
        let foreign = eq(other, Bank::Custom, 3);
        for target in [
            Target::Setting(foreign),
            Target::Setting(Value::SpeakerEq(Curve::RecallCustom)),
        ] {
            let saved = Saved {
                values: BTreeMap::from([(setting_key(EQ), target)]),
                ..Default::default()
            };
            assert!(replay(pid, &saved, game)?.is_empty(), "{pid:04X}");
        }
        for invalid in [foreign, game, Value::Toggle(true)] {
            let saved = Saved {
                speaker_eq: Some(SpeakerEq::Bands(invalid)),
                ..Default::default()
            };
            assert!(replay(pid, &saved, game)?.is_empty(), "{pid:04X}");
        }
        let saved = saved_after(pid, game, custom)?;
        let mut ambiguous = saved.clone();
        ambiguous
            .values
            .insert(setting_key(EQ), Target::Setting(game));
        assert!(replay(pid, &ambiguous, eq(pid, Bank::Movie, 1))?.is_empty());
        let mut wrong_slot = saved.clone();
        wrong_slot.slot = Some(Slot::named(1, "Desk"));
        assert!(replay(pid, &wrong_slot, game)?.is_empty());
        let mut paused = saved.clone();
        paused.paused = true;
        assert!(replay(pid, &paused, game)?.is_empty());
        let request = Request::from_profile(speaker(pid, 2), &saved, None, &[], None).unwrap();
        assert_eq!(request.run(|_| true, |_| panic!("busy speaker"))?, 0);
    }
    Ok(())
}
