use super::*;

mod speaker_recall;

const HAPTIC: Control = Control::Sound(sound::Setting::Haptic);
fn nari() -> Unit {
    Unit::new(0x51a, b"headset", 1)
}
fn intensity(level: u8) -> Value {
    Value::Haptics {
        enabled: true,
        level,
    }
}
fn haptics(level: u8) -> Readings {
    vec![(HAPTIC, Ok(intensity(level)))]
}
fn edit() -> Edit {
    Edit::new(
        nari(),
        "Gaming".into(),
        Change {
            pid: 0x51a,
            control: HAPTIC,
            previous: intensity(100),
            next: intensity(40),
        },
    )
    .unwrap()
}
#[test]
fn native_dimming_is_explicit_only_but_approved_motion_can_resume() {
    use crate::product::{Preference, Profiles, preference_key};
    let control = Control::SmartDimming;
    let target = Value::SmartDimming(true, 25);
    assert!(PRODUCTS[&0xb0].controls.contains(&control));
    for p in PRODUCTS.values().filter(|p| p.controls.contains(&control)) {
        let pid = p.pid;
        let unit = Unit::new(pid, b"mouse", 1);
        let change = Change {
            pid,
            control,
            previous: Value::SmartDimming(false, 25),
            next: target,
        };
        assert!(
            Edit::new(unit, "Default".into(), change).is_none(),
            "{pid:04x}"
        );
        let mut saved = Saved {
            slot: multi_slot(pid).then(|| Slot::named(1, "Default")),
            values: BTreeMap::from([(setting_key(control), Target::Setting(target))]),
            ..Default::default()
        };
        let mut profiles = Profiles::default();
        profiles
            .settings
            .entry(profiles.selected.clone())
            .or_default()
            .entry(pid)
            .or_default()
            .insert(setting_key(control), target);
        let request = |saved: &Saved, profiles: &Profiles| {
            Request::from_profile(unit, saved, Some(profiles), &[], None)
        };
        assert!(request(&saved, &profiles).is_none(), "{pid:04x}");
        assert!(Request::from_device(unit, &saved).is_none(), "{pid:04x}");
        if pid == 0xb0 {
            let prefs = profiles
                .preferences
                .entry(profiles.selected.clone())
                .or_default();
            prefs.insert(
                preference_key("Lighting", "Smart Dimming", "Enabled"),
                Preference::Toggle(true),
            );
            prefs.insert(
                preference_key("Lighting", "Smart Dimming", "Dimming"),
                Preference::Choice("25%".into()),
            );
            assert!(request(&saved, &profiles).is_none());
            saved.lighting = Some(adaptive::Options {
                moving: Some(25),
                ..Default::default()
            });
            let restored = request(&saved, &profiles).unwrap();
            assert!(restored.fields.is_empty());
            assert_eq!(restored.rules.lighting.unwrap().options.moving, Some(25));
        }
    }
}

#[test]
fn deathadder_elite_effects_cannot_arm_or_replay_a_profile_receipt() -> Result<()> {
    let pid = 0x005c;
    let unit = Unit::new(pid, b"mouse", 1);
    let control = Control::Effect {
        tx: 0x3f,
        zone: 4,
        mask: 0x2e,
    };
    let previous = Value::Effect(3, [0; 3]);
    let next = Value::Effect(1, [20, 30, 40]);
    let change = Change {
        pid,
        control,
        previous,
        next,
    };
    assert!(!compatible(pid, next, previous, control));
    assert!(Edit::new(unit, "Home".into(), change).is_none());
    // A prior local profile or imported receipt cannot opt into a new,
    // live-only effect, even when it matches a real current control.
    let key = setting_key(control);
    let mut saved = Saved::default();
    saved.values.insert(key.clone(), Target::Setting(next));
    let fields = BTreeMap::from([(key, next)]);
    let request = Request::new(unit, &saved, Some(&fields)).unwrap();
    assert_eq!(
        request.run(
            |_| false,
            |edit| {
                assert!(edit.is_none());
                Ok(vec![(control, Ok(previous))])
            }
        )?,
        0
    );
    Ok(())
}
#[test]
fn profile_activation_requires_matching_approved_profile_and_slot() {
    use crate::product::{Preference, Profiles};
    let pid = 0x2b4;
    let unit = Unit::new(pid, b"keyboard", 1);
    let slot = Slot {
        identity: Some([7; 16]),
        ..Slot::named(2, "Default")
    };
    let mut profiles = Profiles::default();
    let control = PRODUCTS[&pid]
        .controls
        .iter()
        .copied()
        .find(|c| c.switchable_polling(pid))
        .unwrap();
    let key = setting_key(control);
    let rule = polling::Rule {
        pid,
        desktop: 1000,
        fullscreen: 4000,
    };
    profiles
        .settings
        .entry("Default".into())
        .or_default()
        .entry(pid)
        .or_default()
        .insert(key.clone(), Value::Polling(1000));
    profiles
        .preferences
        .entry("Default".into())
        .or_default()
        .insert(polling::preference(pid), Preference::Number(4000));
    let mut saved = Saved {
        slot: Some(slot.clone()),
        polling: Some(rule),
        values: BTreeMap::from([(key.clone(), Target::Setting(Value::Polling(1000)))]),
        ..Default::default()
    };
    let make = |saved: Option<&Saved>, set: &Profiles, slot: Slot| {
        Request::polling_activation(unit, Some(slot), saved, Some(set)).unwrap()
    };
    // Identical labels and two erased headers are not a match, even for
    // approvals made by versions that stored the raw identity.
    for identity in [None, Some([0; 16]), Some([0xff; 16])] {
        let mut old = saved.clone();
        old.slot.as_mut().unwrap().identity = identity;
        let request =
            Request::polling_activation(unit, old.slot.clone(), Some(&old), Some(&profiles));
        assert!(request.is_none());
    }
    let request = make(Some(&saved), &profiles, slot.clone());
    assert!(request.rules.activate_polling);
    assert_eq!(request.rules.polling, Some(rule));
    assert_eq!(request.rules.desktop_polling, Some(1000));
    assert!(request.fields.is_empty());

    // Draft values are not approvals, nor is another physical slot.
    profiles.selected = "Imported".into();
    let draft = make(Some(&saved), &profiles, slot.clone());
    assert!(draft.rules.polling.is_none());
    assert!(draft.rules.desktop_polling.is_none());
    profiles.selected = "Default".into();
    let other = make(
        Some(&saved),
        &profiles,
        Slot {
            identity: Some([3; 16]),
            ..Slot::named(3, "Other")
        },
    );
    assert!(other.rules.polling.is_none());
    assert!(other.rules.desktop_polling.is_none());
    saved.paused = true;
    assert!(
        make(Some(&saved), &profiles, slot.clone())
            .rules
            .polling
            .is_none()
    );
    saved.paused = false;
    saved.polling = None;
    let manual = make(Some(&saved), &profiles, slot.clone());
    assert!(manual.rules.polling.is_none());
    assert_eq!(manual.rules.desktop_polling, Some(1000));
    assert!(make(None, &profiles, slot).rules.desktop_polling.is_none());
}

#[test]
fn uncertain_manual_rate_retires_only_the_reviewed_desktop_receipt() {
    let pid = 0x02b4;
    let unit = Unit::new(pid, b"keyboard", 1);
    let twin = Unit::new(pid, b"other", 1);
    let slot = Slot {
        id: 2,
        label: "Desk".into(),
        identity: Some([7; 16]),
    };
    let control = *PRODUCTS[&pid]
        .controls
        .iter()
        .find(|c| c.polling_control())
        .unwrap();
    let key = setting_key(control);
    let change = Change {
        pid,
        control,
        previous: Value::Polling(1000),
        next: Value::Polling(500),
    };
    let edit = Edit::new(unit, "Desk".into(), change)
        .unwrap()
        .pin(Some(slot.clone()))
        .unwrap();
    let mut book = Book::new();
    for (device, name) in [(unit, "Desk"), (unit, "Other"), (twin, "Desk")] {
        let saved = entry(&mut book, device, name.into(), Some(slot.clone())).unwrap();
        saved
            .values
            .insert(key.clone(), Target::Setting(change.previous));
        saved
            .values
            .insert("zone-1".into(), Target::Setting(Value::Brightness(123)));
    }
    let mut expected = book.clone();
    let target = expected
        .get_mut(&unit.folder())
        .unwrap()
        .profiles
        .get_mut("Desk")
        .unwrap();
    target.values.remove(&key);
    let mut replaced = book.clone();
    replaced
        .get_mut(&unit.folder())
        .unwrap()
        .profiles
        .get_mut("Desk")
        .unwrap()
        .slot
        .as_mut()
        .unwrap()
        .identity = Some([8; 16]);
    let prior = replaced.clone();
    edit.revoke_rate(&mut replaced);
    assert!(replaced == prior);
    edit.revoke_rate(&mut book);
    assert!(book == expected);
}

#[test]
fn receiver_confirmation_checks_both_rates_and_never_retries_a_partial_save() -> Result<()> {
    let pid = 0x9f;
    let unit = Unit::new(pid, b"radio", 5);
    let value = Value::Polling(8000);
    let fast = |slot, saved| Control::FastPolling {
        tx: 0x1f,
        max: 8000,
        store_tx: Some(0x1f),
        query: polling::Query::Both {
            slot,
            saved,
            receiver: None,
            live_size: 2,
        },
    };
    let before = fast(1, 1000);
    let request = || Request {
        wake_color: false,
        buttons: None,
        unit,
        rules: Rules::default(),
        fields: vec![(before, Target::Setting(value))],
        slot: None,
        zones: BTreeMap::new(),
    };
    for (after, ok) in [
        (fast(1, 8000), true),
        (before, false),
        (fast(2, 8000), false),
    ] {
        let mut writes = 0;
        let r = request().run(
            |_| false,
            |change| {
                let c = if let Some(change) = change {
                    assert_eq!(
                        (change.control, change.previous, change.next),
                        (before, value, value)
                    );
                    writes += 1;
                    after
                } else {
                    before
                };
                Ok(vec![(c, Ok(value))])
            },
        );
        assert_eq!(r.is_ok(), ok);
        assert_eq!(writes, 1);
    }
    assert_eq!(
        request().run(
            |_| false,
            |change| {
                assert!(change.is_none());
                Ok(vec![(fast(1, 8000), Ok(value))])
            }
        )?,
        0
    );
    Ok(())
}

#[test]
fn nari_confirmed_intensity_survives_restart_and_only_writes_the_difference() -> Result<()> {
    let mut book = Book::new();
    edit().confirm(&haptics(100), &mut book);
    assert!(book.is_empty());
    edit().confirm(&haptics(40), &mut book);
    let restored: Book = serde_json::from_slice(&serde_json::to_vec(&book)?)?;
    let unit = Unit::new(nari().pid, b"headset", 2);
    let saved = &restored[&unit.folder()].profiles["Gaming"];
    assert!(!restored.contains_key(&Unit::new(nari().pid, b"other", 1).folder()));
    let fields = BTreeMap::from([(setting_key(HAPTIC), intensity(40))]);
    let request = || Request::new(unit, saved, Some(&fields)).unwrap();
    let written = request().run(
        |_| false,
        |change| {
            if let Some(c) = change {
                assert_eq!(
                    (c.pid, c.control, c.previous, c.next),
                    (unit.pid, HAPTIC, intensity(100), intensity(40))
                );
                return Ok(haptics(40));
            }
            Ok(haptics(100))
        },
    )?;
    assert_eq!(written, 1);
    assert_eq!(
        request().run(
            |_| false,
            |change| {
                assert!(change.is_none());
                Ok(haptics(40))
            }
        )?,
        0
    );
    assert_eq!(
        request().run(|_| true, |_| panic!("game owns this control"))?,
        0
    );
    Ok(())
}
#[test]
fn local_only_edits_missing_reads_and_failed_confirmations_do_not_start_or_repeat_writes() {
    let mut book = Book::new();
    edit().confirm(&haptics(40), &mut book);
    let mut s = book[&nari().folder()].profiles["Gaming"].clone();
    assert!(Request::new(nari(), &s, None).is_none());
    let mut fields = BTreeMap::from([(setting_key(HAPTIC), intensity(30))]);
    assert!(Request::new(nari(), &s, Some(&fields)).is_none());
    fields.insert(setting_key(HAPTIC), intensity(40));
    s.paused = true;
    assert!(Request::new(nari(), &s, Some(&fields)).is_none());
    s.paused = false;
    let request = || Request::new(nari(), &s, Some(&fields)).unwrap();
    assert!(
        request()
            .run(
                |_| false,
                |c| {
                    assert!(c.is_none());
                    Ok(vec![(HAPTIC, Err("offline".into()))])
                }
            )
            .is_err()
    );
    let mut count = 0;
    assert!(
        request()
            .run(
                |_| false,
                |c| {
                    count += usize::from(c.is_some());
                    Ok(haptics(100))
                }
            )
            .is_err()
    );
    assert_eq!(count, 1);
}
#[test]
fn eq_switch_and_preset_are_remembered_independently() -> Result<()> {
    let unit = Unit::new(0x567, b"receiver", 1);
    let control = Control::PlaybackEq;
    let bank = |index, gain, on| {
        Value::BandEq(bands::Bank {
            index,
            gains: Some([gain; 10]),
            enabled: Some(on),
        })
    };
    let mut book = Book::new();
    let confirm = |book: &mut Book, previous, next| {
        Edit::new(
            unit,
            "Gaming".into(),
            Change {
                pid: unit.pid,
                control,
                previous,
                next,
            },
        )
        .unwrap()
        .confirm(&vec![(control, Ok(next))], book);
    };
    let resolve = |book: &Book, live| {
        let saved = &book[&unit.folder()].profiles["Gaming"];
        Request::new(unit, saved, None).unwrap().fields[0]
            .1
            .resolve(unit.pid, control, live)
    };
    confirm(&mut book, bank(7, 1, true), bank(7, 1, false));
    assert_eq!(resolve(&book, bank(8, 2, true))?, bank(8, 2, false));
    book.clear();
    confirm(&mut book, bank(7, 1, true), bank(8, 2, true));
    assert_eq!(resolve(&book, bank(9, 3, false))?, bank(8, 2, false));
    confirm(&mut book, bank(9, 3, true), bank(9, 3, false));
    assert_eq!(resolve(&book, bank(7, 1, true))?, bank(8, 2, false));
    confirm(&mut book, bank(9, 3, false), bank(255, 5, true));
    assert_eq!(resolve(&book, bank(7, 1, false))?, bank(255, 5, true));
    let saved = &book[&unit.folder()].profiles["Gaming"];
    let request = Request::new(unit, saved, None).unwrap();
    let writes = request.run(
        |_| false,
        |change| {
            let value = if let Some(c) = change {
                assert_eq!(c.next, bank(255, 5, true));
                c.next
            } else {
                bank(255, 1, false)
            };
            Ok(vec![(control, Ok(value))])
        },
    )?;
    assert_eq!(writes, 1);
    let current = Value::BandEq(bands::Bank {
        enabled: None,
        index: 7,
        gains: None,
    });
    let obsolete = Target::Equalizer {
        enabled: Some(false),
        preset: None,
    };
    assert_eq!(obsolete.resolve(unit.pid, control, current)?, current);
    Ok(())
}
#[test]
fn headset_restore_scope_excludes_mixer_privacy_and_source_controls() {
    let mut haptic = vec![];
    for p in PRODUCTS.values().filter(|p| headset(p.pid)) {
        let mut keys = std::collections::BTreeSet::new();
        for c in p.controls.iter().copied().filter(|c| audio_setting(*c)) {
            assert!(!c.live_only() && !c.read_only());
            assert!(!c.device_lighting(), "{:04X} {c:?}", p.pid);
            assert!(keys.insert(setting_key(c)), "{:04X} {c:?}", p.pid);
            assert!(!matches!(
                c,
                Control::MicMute
                    | Control::MicrophoneMute
                    | Control::MicrophoneVolume
                    | Control::Brightness { .. }
            ));
            if matches!(c, Control::Haptics | HAPTIC) {
                haptic.push(p.pid);
            }
        }
    }
    haptic.sort_unstable();
    assert_eq!(haptic, [0x51a, 0x52c, 0x52d, 0x533, 0x567, 0x568, 0x59f]);
}
#[test]
fn bluetooth_profile_edits_require_the_reviewed_slot_and_confirmed_setting() -> Result<()> {
    for (pid, id, control, previous, next) in [
        (
            0xe9,
            2,
            Control::BluetoothThreshold,
            Value::Threshold(13),
            Value::Threshold(26),
        ),
        (
            0x2f6,
            6,
            Control::BluetoothEffect { zone: 0, mask: 6 },
            Value::Effect(1, [255; 3]),
            Value::Effect(2, [255; 3]),
        ),
    ] {
        let unit = Unit::paired(pid, b"profile approval");
        let slot = Slot::named(id, &format!("Profile {id}"));
        let change = Change {
            pid,
            control,
            previous,
            next,
        };
        let review = || Edit::new(unit, "Home".into(), change).unwrap();
        assert!(review().pin(None).is_none());
        let mut book = Book::new();
        let confirm = |book: &mut Book, value| {
            review()
                .pin(Some(slot.clone()))
                .unwrap()
                .confirm(&vec![(control, Ok(value))], book);
        };
        confirm(&mut book, previous);
        assert!(book.is_empty());
        confirm(&mut book, next);
        let saved = &book[&unit.folder()].profiles["Home"];
        let key = setting_key(control);
        assert!(Request::new(unit, saved, Some(&[(key.clone(), previous)].into())).is_none());
        let request = Request::new(unit, saved, Some(&[(key, next)].into())).unwrap();
        assert_eq!(request.slot.as_ref(), Some(&slot));
        assert_eq!(
            request.run(
                |_| false,
                |edit| {
                    if let Some(actual) = edit {
                        assert_eq!(
                            (actual.pid, actual.control, actual.next),
                            (pid, control, next)
                        );
                        Ok(vec![(control, Ok(next))])
                    } else {
                        Ok(vec![(control, Ok(previous))])
                    }
                }
            )?,
            1
        );
    }
    Ok(())
}

#[test]
fn bluetooth_brightness_follows_the_profile_after_a_scan_and_requires_the_same_scale() -> Result<()>
{
    use super::super::saved::accepts;
    let control = Control::BluetoothLight;
    let key = setting_key(control);
    for p in PRODUCTS.values().filter(|p| p.controls.contains(&control)) {
        let pid = p.pid;
        let unit = Unit::paired(pid, b"paired accessory");
        assert!(control.device_lighting() && eligible(pid, control));
        assert!(!device_setting(pid, control));
        assert!(accepts(pid, &key, Value::Brightness(207)));
        assert_eq!(
            accepts(pid, &key, Value::LimitedBrightness(153)),
            pid == 0x562
        );
        assert!(!accepts(pid, &key, Value::LimitedBrightness(154)));
        for (previous, next) in [
            (Value::Brightness(95), Value::Brightness(207)),
            (Value::LimitedBrightness(95), Value::LimitedBrightness(126)),
        ] {
            if !accepts(pid, &key, next) {
                continue;
            }
            let mut book = Book::new();
            let change = Change {
                pid,
                control,
                previous,
                next,
            };
            Edit::new(unit, "Home".into(), change)
                .unwrap()
                .confirm(&vec![(control, Ok(next))], &mut book);
            let saved = &book[&unit.folder()].profiles["Home"];
            let local = BTreeMap::from([(key.clone(), next)]);
            let make = || Request::new(unit, saved, Some(&local)).unwrap();
            let mut disabled = make();
            disabled.skip_lighting();
            assert_eq!(disabled.run(|_| false, |_| panic!("lighting is off"))?, 0);
            assert_eq!(
                make().run(
                    |_| false,
                    |edit| {
                        if let Some(c) = edit {
                            assert_eq!((c.previous, c.next), (previous, next));
                            Ok(vec![(control, Ok(next))])
                        } else {
                            Ok(vec![(control, Ok(previous))])
                        }
                    }
                )?,
                1
            );
            let other = if matches!(next, Value::Brightness(_)) {
                Value::LimitedBrightness(90)
            } else {
                Value::Brightness(90)
            };
            assert!(
                make()
                    .run(
                        |_| false,
                        |edit| {
                            assert!(edit.is_none());
                            Ok(vec![(control, Ok(other))])
                        }
                    )
                    .is_err()
            );
        }
    }
    Ok(())
}

#[test]
fn reconnect_preserves_sleep_timers_the_editor_cannot_restore() -> Result<()> {
    let control = Control::Sleep(crate::model::BASE);
    let target = Value::Sleep(300);
    let saved = Saved {
        values: BTreeMap::from([(setting_key(control), Target::Setting(target))]),
        ..Default::default()
    };
    for pid in [0x003e, 0x003f] {
        let unit = Unit::new(pid, b"mouse", 1);
        for (seconds, expected) in [(10_800, 0), (125, 0), (300, 0), (120, 1)] {
            let request = Request::from_device(unit, &saved).unwrap();
            let mut timer = Value::Sleep(seconds);
            let count = request.run(
                |_| false,
                |change| {
                    if let Some(change) = change {
                        assert_eq!(
                            (change.control, change.previous, change.next),
                            (control, timer, target)
                        );
                        timer = change.next;
                    }
                    Ok(vec![(control, Ok(timer))])
                },
            )?;
            assert_eq!(count, expected, "{pid:04X}, {seconds} seconds");
        }
    }
    Ok(())
}

#[test]
fn power_calibration_and_audio_follow_their_model_scope() {
    let sleep = |pid| {
        PRODUCTS[&pid]
            .controls
            .iter()
            .copied()
            .find(|c| matches!(c, Control::Sleep(_)))
            .unwrap()
    };
    assert!(!eligible(0xa7, sleep(0xa7)));
    assert!(eligible(0xe5, sleep(0xe5)) && device_setting(0xe5, sleep(0xe5)));
    assert!(!eligible(0xa7, Control::Tracking));
    assert!(device_setting(0x8f, Control::Tracking));
    assert!(!device_setting(0x567, Control::MicEq));
    assert!(device_setting(0x576, Control::MicEq));
    assert!(!device_setting(0x51a, HAPTIC));
    assert!(device_setting(0x567, Control::Haptics));
    for &control in &PRODUCTS[&0x258].controls {
        if matches!(control, Control::Timer(..)) {
            assert!(device_setting(0x258, control));
        }
    }
    use super::super::camera::{Feature, Property};
    for property in [
        Property::Pan,
        Property::Tilt,
        Property::Zoom,
        Property::View,
        Property::Isp(Feature::ViewAngle),
        Property::Isp(Feature::Tracking),
        Property::Isp(Feature::ExposureLimit),
    ] {
        assert!(!eligible(0xe0a, Control::Camera(property)));
    }
}

#[test]
fn firmware_first_controls_survive_moving_between_computers() {
    for product in PRODUCTS.values() {
        for &control in &product.controls {
            if firmware_profiles(product.model) && !control.read_only() && !control.live_only() {
                assert!(
                    firmware_setting(product.model, control),
                    "{:04X} {control:?}",
                    product.pid
                );
            }
            if firmware_setting(product.model, control)
                && !matches!(control, Control::Listening(listening::Field::Latency))
            {
                assert!(!eligible(product.pid, control));
            }
        }
    }
    // The FW EQ and the software timer on the same speaker use different sources.
    for pid in [0x5ab, 0x5ad] {
        assert!(!eligible(pid, Control::PlaybackEq));
        assert!(eligible(pid, Control::SilenceTimeout));
    }
    for pid in [0x576, 0x577, 0x579, 0x57a, 0x101b, 0x101e] {
        for control in [Control::PlaybackEq, Control::MicEq, Control::SilenceTimeout] {
            assert!(!eligible(pid, control));
        }
    }
    assert!(eligible(0x587, Control::PlaybackEq));
    assert!(!eligible(0x587, Control::GameChat));
    for pid in [0x574, 0x57c, 0x57d, 0xa54, 0xa5b, 0x1021, 0x1022] {
        assert!(PRODUCTS[&pid].controls.contains(&Control::PlaybackEq));
        assert!(!eligible(pid, Control::PlaybackEq), "{pid:04X}");
    }
    for pid in [0x5a4, 0x5b6] {
        assert!(eligible(pid, Control::PlaybackEq), "{pid:04X}");
    }
    for pid in [0x2e0, 0x2e1] {
        let mut stored = 0;
        for &control in &PRODUCTS[&pid].controls {
            if matches!(
                control,
                Control::BladeBrightness
                    | Control::FunctionRow { .. }
                    | Control::System(crate::catalog::system::Field::Lid)
            ) {
                assert!(firmware_setting(pid, control));
                assert!(!eligible(pid, control));
                stored += 1;
            }
        }
        assert_eq!(stored, 3);
        assert!(eligible(pid, Control::BladeGame));
    }
}

#[test]
fn manual_latency_follows_the_headset_and_disarms_the_computers_smart_rule() {
    use listening::Mode::*;
    let pid = 0x576;
    let unit = Unit::new(pid, b"wireless headset", 1);
    let mut book = Book::new();
    let control = Control::Listening(listening::Field::Latency);
    let save = |book: &mut Book, before, after| {
        let next = Value::AudioMode(after);
        let change = Change {
            pid,
            control,
            previous: Value::AudioMode(before),
            next,
        };
        Edit::new(unit, "Local".into(), change)
            .unwrap()
            .confirm(&vec![(control, Ok(next))], book);
    };
    save(&mut book, Always, Smart);
    let d = &book[&unit.folder()];
    assert_eq!(d.shared.as_ref().unwrap().controls(pid, true).count(), 1);
    let request = Request::from_device(unit, d.shared.as_ref().unwrap()).unwrap();
    assert_eq!(request.rules.game, Some((control, Value::AudioMode(Smart))));
    assert!(request.fields.is_empty());
    save(&mut book, Smart, Range);
    let saved = book
        .get_mut(&unit.folder())
        .unwrap()
        .shared
        .as_mut()
        .unwrap();
    assert!(Request::from_device(unit, saved).is_none());
    saved.values.insert(
        setting_key(control),
        Target::Setting(Value::AudioMode(Always)),
    );
    assert_eq!(saved.controls(pid, true).count(), 0);
    assert!(Request::from_device(unit, saved).is_none());
}

#[test]
fn regional_haptics_and_dim_lighting_keep_distinct_scope() -> Result<()> {
    let pid = 0xf66;
    let unit = Unit::new(pid, b"cushion", 1);
    for pid in [0xf66, 0xf6d] {
        for &c in &PRODUCTS[&pid].controls {
            if matches!(
                c,
                Control::HapticZone(_) | Control::Haptics | Control::HapticGain
            ) {
                assert!(eligible(pid, c) && !device_setting(pid, c));
            }
        }
    }
    let control = Control::Timer(super::super::timers::Field::GlobalDim, 0x1f);
    let mut book = Book::new();
    let previous = Value::Toggle(true);
    let next = Value::Toggle(false);
    let change = Change {
        pid,
        control,
        previous,
        next,
    };
    assert!(!eligible(0xf64, control));
    Edit::new(unit, "Game".into(), change)
        .unwrap()
        .confirm(&vec![(control, Ok(next))], &mut book);
    let saved = &book[&unit.folder()];
    assert!(saved.profiles.is_empty());
    let r = Request::from_device(unit, saved.shared.as_ref().unwrap()).unwrap();
    assert_eq!(
        r.run(
            |_| false,
            |edit| { Ok(vec![(control, Ok(edit.map_or(previous, |e| e.next)))]) }
        )?,
        1
    );
    Ok(())
}

#[test]
fn a_confirmed_mouse_threshold_cancels_a_conflicting_restore_on_the_other_transport() {
    let cable = Unit::new(0xaa, b"cable", 1);
    let twin = Unit::new(0xaa, b"other cable", 2);
    let radio = Unit::new(0xab, b"receiver", 3);
    let other = Unit::new(0xcd, b"other model", 4);
    let mut book = Book::new();
    let save = |book: &mut Book, unit: Unit, want: u8, have: u8| {
        let pid = unit.pid;
        let control = PRODUCTS[&pid]
            .controls
            .iter()
            .find(|c| matches!(c, Control::Threshold(_)))
            .copied()
            .unwrap();
        let change = Change {
            pid,
            control,
            previous: Value::Threshold(39),
            next: Value::Threshold(want),
        };
        Edit::new(unit, "Desktop".into(), change)
            .unwrap()
            .confirm(&vec![(control, Ok(Value::Threshold(have)))], book);
    };
    let level = |book: &Book, unit: Unit| {
        let saved = book[&unit.folder()].shared.as_ref().unwrap();
        let request = Request::from_device(unit, saved)?;
        let [(_, Target::Setting(Value::Threshold(raw)))] = request.fields.as_slice() else {
            panic!("Expected only the confirmed battery threshold");
        };
        Some(*raw)
    };
    for unit in [cable, twin, radio, other] {
        save(&mut book, unit, 13, 13);
    }
    let old = Some(13);
    let threshold = PRODUCTS[&radio.pid]
        .controls
        .iter()
        .find(|c| matches!(c, Control::Threshold(_)))
        .copied()
        .unwrap();
    // 13 and 14 both display 5%. Avoid rewriting an already matching
    // preference on reconnect, but a new save must confirm the exact byte.
    let edit = Change {
        pid: radio.pid,
        control: threshold,
        previous: Value::Threshold(39),
        next: Value::Threshold(13),
    };
    let rounded = Value::Threshold(14);
    assert_eq!(
        difference(radio.pid, threshold, rounded, edit.next).unwrap(),
        None
    );
    assert_eq!(
        edit.readback(&vec![(threshold, Ok(rounded))]),
        crate::catalog::Readback::Different {
            actual: rounded,
            saved_rate: None
        }
    );
    save(&mut book, cable, 26, 39);
    assert_eq!(level(&book, radio), old);
    save(&mut book, cable, 26, 26);
    assert!(level(&book, radio).is_none());
    assert_eq!(level(&book, twin), old);
    assert_eq!(level(&book, other), old);
    assert_eq!(level(&book, cable), Some(26));
    save(&mut book, radio, 13, 14);
    assert_eq!(level(&book, cable), Some(26));
    assert!(level(&book, radio).is_none());
    save(&mut book, radio, 13, 13);
    assert!(level(&book, cable).is_none());
    assert_eq!(level(&book, twin), old);
}

#[test]
fn a_fresh_device_timer_supersedes_legacy_profile_values_and_survives_reopen() -> Result<()> {
    let pid = 0x587;
    let unit = Unit::new(pid, b"headset", 1);
    let control = Control::SilenceTimeout;
    let key = setting_key(control);
    let old = Value::Sleep(900);
    let new = Value::Sleep(1800);
    assert!(difference(pid, control, old, Value::Sleep(1200)).is_err());
    let mut book = Book::new();
    for name in ["Games", "Work"] {
        entry(&mut book, unit, name.into(), None)
            .unwrap()
            .values
            .insert(key.clone(), Target::Setting(old));
    }
    let save = || {
        Edit::new(
            unit,
            "Work".into(),
            Change {
                pid,
                control,
                previous: old,
                next: new,
            },
        )
        .unwrap()
    };
    save().confirm(&vec![(control, Ok(old))], &mut book);
    assert!(book[&unit.folder()].shared.is_none());
    save().confirm(&vec![(control, Ok(new))], &mut book);
    let reloaded: Book = serde_json::from_slice(&serde_json::to_vec(&book)?)?;
    let d = &reloaded[&unit.folder()];
    assert!(
        d.profiles
            .values()
            .all(|saved| !saved.values.contains_key(&key))
    );
    let request = || Request::from_device(unit, d.shared.as_ref().unwrap()).unwrap();
    assert_eq!(
        request().run(
            |_| false,
            |change| {
                if let Some(edit) = change {
                    assert_eq!(
                        (edit.control, edit.previous, edit.next),
                        (control, old, new)
                    );
                    Ok(vec![(control, Ok(new))])
                } else {
                    Ok(vec![(control, Ok(old))])
                }
            }
        )?,
        1
    );
    assert_eq!(
        request().run(|_| true, |_| panic!("An active owner takes precedence"))?,
        0
    );
    Ok(())
}

#[test]
fn each_confirmed_setting_has_one_unambiguous_profile_key_per_connection() {
    for p in PRODUCTS.values().filter(|p| supported(p.pid)) {
        let mut keys = std::collections::BTreeSet::new();
        for &c in &p.controls {
            if !eligible(p.pid, c) {
                continue;
            }
            assert!(!c.read_only());
            if c.live_only() {
                assert_eq!(p.model, 0xf66);
                assert!(matches!(
                    c,
                    Control::Timer(super::super::timers::Field::GlobalDim, _)
                ));
            }
            assert!(
                keys.insert(setting_key(c)),
                "{:04X} {c:?} {}",
                p.pid,
                setting_key(c)
            );
        }
    }
}

#[test]
fn confirmed_catalog_controls_round_trip_without_writing_a_matching_device() -> Result<()> {
    use super::super::saved::starting_value;
    use crate::product::Profiles;
    let mut checked = 0;
    for p in PRODUCTS.values().filter(|p| supported(p.pid)) {
        let pid = p.pid;
        let unit = Unit::new(pid, b"first computer", 1);
        for &control in &p.controls {
            if !eligible(pid, control) {
                continue;
            }
            // These controls intentionally have no editor default. Supply
            // a simulated device reading instead of skipping their routes.
            let value = match control {
                Control::Stages { .. } => Value::Stages {
                    count: 3,
                    active: 2,
                    dpi: [[800; 2], [1600; 2], [3200; 2], [0; 2], [0; 2]],
                },
                Control::Brightness { .. } => Value::Brightness(128),
                _ => match starting_value(pid, control) {
                    Some(value) => value,
                    None => continue,
                },
            };
            let mut profiles = Profiles::default();
            let name = profiles.selected.clone();
            let key = setting_key(control);
            profiles
                .settings
                .entry(name.clone())
                .or_default()
                .entry(pid)
                .or_default()
                .insert(key.clone(), value);
            let mut book = Book::new();
            let slot = multi_slot(pid).then(|| Slot::named(1, &name));
            let change = Change {
                pid,
                control,
                previous: value,
                next: value,
            };
            Edit::new(unit, name.clone(), change)
                .unwrap()
                .pin(slot.clone())
                .unwrap()
                .confirm(&vec![(control, Ok(value))], &mut book);
            let reloaded: Book = serde_json::from_slice(&serde_json::to_vec(&book)?)?;
            let record = &reloaded[&unit.folder()];
            let request = if device_setting(pid, control) {
                assert!(record.profiles.is_empty());
                Request::from_device(unit, record.shared.as_ref().unwrap())
            } else {
                assert!(record.shared.is_none());
                let saved = &record.profiles[&name];
                assert_eq!(saved.slot, slot);
                let request = Request::from_profile(unit, saved, Some(&profiles), &[], None);
                profiles.settings.clear();
                if !matches!(control, Control::PlaybackEq | Control::MicEq) {
                    assert!(
                        Request::from_profile(unit, saved, Some(&profiles), &[], None).is_none()
                    );
                }
                request
            }
            .with_context(|| format!("Missing {pid:04X} {key}"))?;
            let mut reads = 0;
            let policy = matches!(
                value,
                Value::GameOnly | Value::AudioMode(listening::Mode::Smart)
            );
            assert_eq!(request.rules.game, policy.then_some((control, value)));
            assert_eq!(
                request.run(
                    |_| false,
                    |change| {
                        assert!(change.is_none(), "{pid:04X} {key}");
                        reads += 1;
                        Ok(vec![(control, Ok(value))])
                    }
                )?,
                0
            );
            assert_eq!(reads, usize::from(!policy), "{pid:04X} {key}");
            checked += 1;
        }
    }
    assert!(checked > 1000, "Only checked {checked} settings");
    Ok(())
}

#[test]
fn a_table_change_can_already_have_restored_the_active_dpi() -> Result<()> {
    let pid = 0xaa;
    let controls = &PRODUCTS[&pid].controls;
    let &single = controls
        .iter()
        .find(|c| matches!(c, Control::Dpi { .. }))
        .unwrap();
    let &table = controls
        .iter()
        .find(|c| matches!(c, Control::Stages { .. }))
        .unwrap();
    let stages = |active| Value::Stages {
        active,
        count: 2,
        dpi: [[800; 2], [1600; 2], [0; 2], [0; 2], [0; 2]],
    };
    let dpi = Value::Dpi(1600, 1600);
    let request = Request::assemble(
        Unit::new(pid, b"mouse", 1),
        vec![
            (single, Target::Setting(dpi)),
            (table, Target::Setting(stages(2))),
        ],
        BTreeMap::new(),
        Some(Slot::named(1, "Default")),
    )
    .unwrap();
    let writes = request.run(
        |_| false,
        |change| {
            if let Some(change) = change {
                assert_eq!((change.control, change.next), (table, stages(2)));
                Ok(vec![(table, Ok(stages(2))), (single, Ok(dpi))])
            } else {
                Ok(vec![
                    (table, Ok(stages(1))),
                    (single, Ok(Value::Dpi(800, 800))),
                ])
            }
        },
    )?;
    assert_eq!(writes, 1);
    Ok(())
}

#[test]
fn a_live_zone_receipt_cannot_authorize_keyboard_profile_brightness() -> Result<()> {
    use crate::product::{Preference, Profiles, preference_key};
    let pid = 0x0228;
    let unit = Unit::new(pid, b"keyboard", 1);
    let mut profiles = Profiles::default();
    let name = profiles.selected.clone();
    let key = preference_key("Lighting", "Brightness", "Brightness");
    profiles
        .preferences
        .entry(name.clone())
        .or_default()
        .insert(key.clone(), Preference::Number(22));
    let zone = Control::Zone { tx: 31, zone: 5 };
    let fixed = Control::Brightness {
        tx: 31,
        extended: true,
        zone: 5,
    };
    let value = Value::Brightness(56);
    let mut book = Book::new();
    for control in [zone, fixed] {
        Edit::new(
            unit,
            name.clone(),
            Change {
                pid,
                control,
                previous: Value::Brightness(255),
                next: value,
            },
        )
        .unwrap()
        .pin(Some(Slot::named(1, &name)))
        .unwrap()
        .confirm(&vec![(zone, Ok(value)), (fixed, Ok(value))], &mut book);
        let saved = &book[&unit.folder()].profiles[&name];
        let restore =
            |profiles: &Profiles| Request::from_profile(unit, saved, Some(profiles), &[], None);
        let request = restore(&profiles).unwrap();
        if control == zone {
            assert!(request.fields.is_empty());
            assert!(request.zones.contains_key("zone-5"));
        } else {
            assert!(request.zones.is_empty());
            assert!(
                matches!(request.fields.as_slice(), [(c, Target::Setting(v))] if *c == fixed && *v == value)
            );
            profiles
                .preferences
                .get_mut(&name)
                .unwrap()
                .insert(key.clone(), Preference::Number(23));
            assert!(restore(&profiles).is_none());
        }
    }
    Ok(())
}

#[test]
fn an_erased_named_bank_cannot_replace_a_verified_receipt() {
    let pid = 0xa7;
    let unit = Unit::new(pid, b"mouse", 4);
    let control = Control::Zone { tx: 31, zone: 4 };
    let verified = Slot {
        identity: Some([5; 16]),
        ..Slot::named(2, "Work")
    };
    let mut book = Book::default();
    entry(&mut book, unit, "Work".into(), Some(verified.clone())).unwrap();
    for identity in [None, Some([0; 16]), Some([0xff; 16])] {
        let key = Some(Slot {
            identity,
            ..verified.clone()
        });
        let change = Change {
            pid,
            control,
            previous: Value::Brightness(42),
            next: Value::Brightness(22),
        };
        assert!(
            Edit::new(unit, "Work".into(), change)
                .unwrap()
                .pin(key.clone())
                .is_none()
        );
        assert!(entry(&mut book, unit, "Work".into(), key).is_none());
        assert_eq!(
            book[&unit.folder()].profiles["Work"].slot.as_ref(),
            Some(&verified)
        );
    }
}

#[test]
fn quick_effect_and_level_resume_only_verified_zones_on_the_same_profile() -> Result<()> {
    use crate::product::{Preference, Profiles, preference_key};
    let pid = 0xa7;
    let unit = Unit::new(pid, b"mouse", 4);
    let mut profiles = Profiles::default();
    let name = profiles.selected.clone();
    let prefs = profiles.preferences.entry(name.clone()).or_default();
    let key = |group: &str, field: &str| preference_key("Lighting", group, field);
    let rgb = [6, 10, 30];
    prefs.insert(key("Brightness", "Brightness"), Preference::Number(10));
    prefs.insert(
        key("Effects", "Quick Effect"),
        Preference::Choice("Static".into()),
    );
    prefs.insert(key("Effects", "Color"), Preference::Color(rgb));
    let level = Control::Zone { tx: 31, zone: 4 };
    let other = Control::Zone { tx: 31, zone: 5 };
    let effect = Control::Effect {
        tx: 31,
        zone: 4,
        mask: 0x10f,
    };
    let new = Value::Effect(1, rgb);
    let old = Value::Effect(0, [0; 3]);
    let other_effect = Control::Effect {
        tx: 31,
        zone: 5,
        mask: 0x10f,
    };
    let before = [
        (level, Value::Brightness(1)),
        (effect, old),
        (other, Value::Brightness(26)),
        (other_effect, new),
    ];
    let plan = super::super::quick_lighting::Plan::build(pid, &before, Some(26), Some(new))?;
    let rows = |light, color| {
        vec![
            (level, Ok(Value::Brightness(light))),
            (effect, Ok(color)),
            (other, Ok(Value::Brightness(26))),
            (other_effect, Ok(new)),
            (
                Control::Zone { tx: 31, zone: 6 },
                Ok(Value::Brightness(200)),
            ),
        ]
    };
    let mut book = Book::new();
    for &c in plan.live_edits() {
        assert!(
            Edit::new(unit, name.clone(), c)
                .unwrap()
                .pin(None)
                .is_none()
        );
        Edit::new(unit, name.clone(), c)
            .unwrap()
            .pin(Some(Slot {
                identity: Some([2; 16]),
                ..Slot::named(2, &name)
            }))
            .unwrap()
            .confirm(&rows(26, new), &mut book);
    }
    let book: Book = serde_json::from_slice(&serde_json::to_vec(&book)?)?;
    let profiles: Profiles = serde_json::from_slice(&serde_json::to_vec(&profiles)?)?;
    let saved = &book[&unit.folder()].profiles[&name];
    for identity in [None, Some([0; 16]), Some([0xff; 16])] {
        let mut old = saved.clone();
        old.slot.as_mut().unwrap().identity = identity;
        assert!(Request::from_profile(unit, &old, Some(&profiles), &[], None).is_none());
    }
    let request = |p: &Profiles| Request::from_profile(unit, saved, Some(p), &[], None);
    let mut disabled = request(&profiles).unwrap();
    disabled.skip_lighting();
    assert_eq!(
        disabled.run(|_| false, |_| panic!("Lighting management is off"))?,
        0
    );
    let missing = request(&profiles).unwrap().run(
        |_| false,
        |change| {
            assert!(change.is_none());
            Ok(vec![(level, Ok(Value::Brightness(26)))])
        },
    );
    assert!(missing.is_err());
    let mut changed = vec![];
    let count = request(&profiles).unwrap().run(
        |_| false,
        |change| {
            if let Some(c) = change {
                changed.push((c.control, c.next));
            }
            Ok(match changed.len() {
                0 => rows(1, old),
                1 => rows(1, new),
                _ => rows(26, new),
            })
        },
    )?;
    assert_eq!(count, 2);
    assert_eq!(changed, [(effect, new), (level, Value::Brightness(26))]);
    assert_eq!(
        request(&profiles).unwrap().run(
            |_| false,
            |c| {
                assert!(c.is_none());
                Ok(rows(26, Value::Effect(8, [0; 3])))
            }
        )?,
        0
    );
    let mut local = profiles.clone();
    local
        .settings
        .entry(name.clone())
        .or_default()
        .entry(pid)
        .or_default()
        .insert(setting_key(level), Value::Brightness(50));
    assert_eq!(request(&local).unwrap().zones.len(), 3);
    local.selected = "Preview".into();
    assert!(request(&local).is_none());
    Ok(())
}
#[test]
fn switching_eq_presets_does_not_authorize_writing_a_curve() {
    let live = super::super::bands::Bank {
        enabled: Some(true),
        index: 1,
        gains: Some([3; 10]),
    };
    let stored = Value::BandEq(live.selection());
    assert_eq!(
        difference(0x555, Control::PlaybackEq, Value::BandEq(live), stored).unwrap(),
        None
    );
}

#[cfg(any(target_os = "linux", target_os = "windows", target_os = "macos"))]
#[test]
fn sleep_rule_needs_both_a_confirmed_edit_and_the_current_profile_preference() {
    use crate::product::{Preference, Profiles, preference_key};
    let unit = Unit::new(0xf52, b"dock", 1);
    let mut profiles = Profiles::default();
    let key = preference_key("Lighting", "Switch Off Lighting", "Sleep or Shutdown");
    let mut saved = Saved::default();
    let request = |saved: &Saved, profiles: &Profiles| {
        Request::from_profile(unit, saved, Some(profiles), &[], None)
    };
    profiles
        .preferences
        .entry(profiles.selected.clone())
        .or_default()
        .insert(key.clone(), Preference::Toggle(true));
    assert!(request(&saved, &profiles).is_none());
    saved.lighting = Some(adaptive::Options {
        sleep: true,
        ..Default::default()
    });
    let mut restored = request(&saved, &profiles).unwrap();
    assert!(restored.rules.lighting.as_ref().unwrap().options.sleep);
    restored.skip_lighting();
    assert!(restored.rules.lighting.is_none());
    profiles
        .preferences
        .get_mut(&profiles.selected)
        .unwrap()
        .insert(key, Preference::Toggle(false));
    assert!(request(&saved, &profiles).is_none());
}

#[test]
fn hybrid_restore_guard_detects_manual_and_automatic_gaming_settings() {
    let unit = Unit::new(0x02b3, b"keyboard", 1);
    let control = Control::GameMode { live: true };
    for value in [
        Value::Toggle(false),
        Value::Toggle(true),
        Value::GameOnly,
        Value::FullscreenOnly,
    ] {
        let request = Request::assemble(
            unit,
            vec![(control, Target::Setting(value))],
            BTreeMap::new(),
            None,
        )
        .unwrap();
        assert!(request.touches_gaming_mode());
    }
    let request = Request::assemble(
        unit,
        vec![(
            Control::Polling(0x1f),
            Target::Setting(Value::Polling(1000)),
        )],
        BTreeMap::new(),
        None,
    )
    .unwrap();
    assert!(!request.touches_gaming_mode());
}

#[test]
fn wireless_wake_repairs_only_a_confirmed_static_zone_reset_to_spectrum() -> Result<()> {
    use crate::product::Profiles;
    let pid = 0xab;
    let unit = Unit::new(pid, b"basilisk receiver", 5);
    let mut profiles = Profiles::default();
    let name = profiles.selected.clone();
    let effect = Control::Effect {
        tx: 31,
        zone: 4,
        mask: 0x10f,
    };
    let rgb = Value::Effect(1, [2, 3, 4]);
    let values = BTreeMap::from([
        ("effect-4".into(), rgb),
        ("zone-4".into(), Value::Brightness(51)),
        ("effect-1".into(), Value::Effect(0, [0; 3])),
        ("DPI".into(), Value::Dpi(1000, 1000)),
    ]);
    profiles
        .settings
        .entry(name.clone())
        .or_default()
        .insert(pid, values.clone());
    let mut saved = Saved {
        slot: Some(Slot::named(1, &name)),
        values: values
            .into_iter()
            .map(|(k, v)| (k, Target::Setting(v)))
            .collect(),
        ..Default::default()
    };
    assert!(saved.follows_static_color());
    let wake = |p: &Profiles, s: &Saved| {
        Request::from_profile(unit, s, Some(p), &[], None).and_then(Request::wake_color)
    };
    for value in [
        Value::Effect(3, [0; 3]),
        Value::Effect(0, [0; 3]),
        Value::Effect(8, [0; 3]),
        Value::Effect(1, [9, 8, 7]),
        rgb,
    ] {
        let r = wake(&profiles, &saved).unwrap();
        assert_eq!(r.slot, saved.slot);
        assert!(r.fields.is_empty() && r.buttons.is_none() && !r.rules.any());
        let mut writes = vec![];
        let count = r.run(
            |_| false,
            |change| {
                if let Some(c) = change {
                    writes.push((c.control, c.next));
                }
                Ok(vec![(
                    effect,
                    Ok(if writes.is_empty() { value } else { rgb }),
                )])
            },
        )?;
        if matches!(value, Value::Effect(3, _)) {
            assert_eq!(count, 1);
            assert_eq!(writes, [(effect, rgb)]);
        } else {
            assert!(writes.is_empty());
        }
    }
    let mut r = wake(&profiles, &saved).unwrap();
    r.skip_lighting();
    assert_eq!(r.run(|_| false, |_| panic!("External lighting owner"))?, 0);
    saved.paused = true;
    assert!(!saved.follows_static_color());
    assert!(wake(&profiles, &saved).is_none());
    saved.paused = false;
    profiles
        .settings
        .get_mut(&name)
        .unwrap()
        .get_mut(&pid)
        .unwrap()
        .remove("effect-4");
    assert!(wake(&profiles, &saved).is_none());
    Ok(())
}

#[test]
fn matching_live_mouse_dpi_can_be_checked_without_authorizing_a_restore() -> Result<()> {
    use crate::simulation::{dimming_mouse, with_control_links};
    let mut routes = std::collections::BTreeSet::new();
    for p in PRODUCTS
        .values()
        .filter(|p| p.family == "Mouse" && !p.bluetooth && multi_slot(p.pid))
    {
        let pid = p.pid;
        let Some(&dpi) = p
            .controls
            .iter()
            .find(|&&c| matches!(c, Control::Dpi { .. }) && eligible(pid, c))
        else {
            continue;
        };
        routes.insert(pid);
        let unit = Unit::new(pid, b"mouse", 1);
        let key = Slot {
            id: 2,
            label: "Work".into(),
            identity: Some([4; 16]),
        };

        let mut moved = key.clone();
        moved.id += 1;
        let mut renamed = key.clone();
        renamed.label = "Home".into();
        let mut replaced = key.clone();
        replaced.identity = Some([5; 16]);

        for (actual, desired, polling, success) in [
            (key.clone(), 800, None, true),
            (key.clone(), 1200, None, false),
            (key.clone(), 800, Some(1000), false),
            (moved, 800, None, false),
            (renamed, 800, None, false),
            (replaced, 800, None, false),
        ] {
            // The device answers live DPI and profile reads but cannot
            // validate the mode needed for any write or policy activation.
            let mut link = dimming_mouse(actual, false, move |q| {
                assert!(q[7] >= 128, "Unexpected write without a verified mode");
                if success {
                    assert_ne!(q[6..8], [0, 0x84]);
                }
            });
            link.pid = pid;
            let target = Target::Setting(Value::Dpi(desired, desired));
            let mut request = Request::assemble(
                unit,
                vec![(dpi, target)],
                BTreeMap::new(),
                Some(key.clone()),
            )
            .unwrap();
            request.rules.desktop_polling = polling;
            let result = with_control_links(vec![link], || {
                request.restore(unit, &Default::default(), None, |_| false)
            });
            if success {
                assert_eq!(
                    result.with_context(|| format!("Matching DPI on {pid:04X}"))?,
                    0
                );
            } else {
                assert!(result.is_err(), "Unverified restore on {pid:04X}");
            }
        }
    }
    assert!(routes.contains(&0xcc) && routes.contains(&0xcd));
    Ok(())
}

#[test]
fn stopping_game_mode_without_a_readback_revokes_only_the_matching_rule() {
    let pid = 0x0228;
    let control = Control::GameMode { live: false };
    let unit = Unit::new(pid, b"board", 1);
    let other = Unit::new(pid, b"other", 1);
    let slot = Some(Slot::named(1, "Work"));
    let off = Value::Toggle(false);
    for rule in [Value::GameOnly, Value::FullscreenOnly] {
        let mut book = Book::new();
        let edit = |u, profile: &str, previous, next| {
            Edit::new(
                u,
                profile.into(),
                Change {
                    pid,
                    control,
                    previous,
                    next,
                },
            )
            .unwrap()
            .pin(slot.clone())
            .unwrap()
        };
        for (u, profile) in [(unit, "Work"), (unit, "Home"), (other, "Work")] {
            edit(u, profile, off, rule).confirm(&vec![(control, Ok(rule))], &mut book);
        }
        let key = setting_key(control);
        let before = book.clone();
        edit(
            unit,
            "Work",
            if rule == Value::GameOnly {
                Value::FullscreenOnly
            } else {
                Value::GameOnly
            },
            off,
        )
        .revoke_stopped_rule(&mut book);
        assert!(book == before);
        edit(unit, "Work", rule, off).confirm(&vec![(control, Err("timeout".into()))], &mut book);
        let fields = BTreeMap::from([(key.clone(), rule)]);
        for (u, profile, retained) in [
            (unit, "Work", false),
            (unit, "Home", true),
            (other, "Work", true),
        ] {
            let saved = &book[&u.folder()].profiles[profile];
            assert_eq!(saved.values.contains_key(&key), retained);
            assert_eq!(
                Request::new(u, saved, Some(&fields)).and_then(|r| r.rules.game),
                retained.then_some((control, rule))
            );
        }
    }
}
