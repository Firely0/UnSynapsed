use super::*;
use serde_json::json;

fn example() -> Value {
    json!({
        "brightness":{"value":53,"isEnabled":false},
        "switchOffLighting":{"isDisplayOn":true,"isIdleEnabled":false,"idleMinutes":6},
        "dpi":{"X":750,"Y":1100},
        "dpiStages":{"enable":true,"count":2,"active":2,"stages":[{"x":500,"y":500},{"x":1300,"y":1150}]},
        "pollingRate":500,"pollingRateWireless":125,
        "powerSavingValue":12,"lowPowerMode":15,
        "quickEffects":{"selectedEffectId":3},
        "scrollWheelStages":{"browsingModeEnabled":true,"scrollAccelerationEnabled":false}
    })
}

#[test]
fn static_color_backfills_only_matching_settings() {
    let mut data = example();
    data["quickEffects"] = json!({"selectedEffectId":1});
    let mut profiles = Profiles::default();
    let mut import = |data: &Value| {
        Settings::read(&PRODUCTS[&NAGA_V2], data).merge(&mut profiles, "Static", Layers::default())
    };
    assert!(import(&data).1);
    data["quickEffects"]["selectedEffectSetting"] = json!({"color1":"#12eFa0"});
    assert_eq!(import(&data), ("Static".into(), false, 0, 1));
    assert_eq!(import(&data), ("Static".into(), false, 0, 0));
    data["quickEffects"]["selectedEffectSetting"]["color1"] = json!("#123456");
    assert_eq!(import(&data).0, "Static (2)");
    let key = crate::product::preference_key("Lighting", "Effects", "Color");
    assert_eq!(
        profiles.preferences["Static"][&key],
        Preference::Color([18, 239, 160])
    );
    assert_eq!(
        profiles.preferences["Static (2)"][&key],
        Preference::Color([18, 52, 86])
    );
}

#[test]
fn hyperpolling_imports_preserve_wireless_rates_without_unlocking_the_bundled_receiver() {
    let data = json!({
        "pollingRate":500, "pollingRateWireless":8000,
        "inGamePollingRate":{"wired":1000, "wireless":4000}
    });
    for pid in [0xb7, 0xb8, 0xcd, 0xd7, 0xb00b] {
        let p = &PRODUCTS[&pid];
        let imported = Settings::read(p, &data);
        assert_eq!(
            imported.connections[&pid]["Polling"],
            Setting::Polling(8000)
        );
        if p.model != pid {
            assert_eq!(
                imported.connections[&p.model]["Polling"],
                Setting::Polling(500)
            );
        }
        if p.switching() {
            assert_eq!(
                imported.local[&crate::catalog::polling::preference(pid)],
                Preference::Number(4000)
            );
        }
        let standard = p.controls.iter().find(|c| c.label() == "Polling").unwrap();
        assert!(!standard.rates_for(pid).contains(&8000));
        assert!(!crate::catalog::saved::compatible(
            pid,
            Setting::Polling(8000),
            Setting::Polling(1000),
            *standard
        ));
    }
    let legacy = Settings::read(&PRODUCTS[&0xb8], &json!({"pollingRate":500}));
    assert_eq!(legacy.connections[&0xb8]["Polling"], Setting::Polling(500));
    let invalid = json!({"pollingRate":8000,"pollingRateWireless":250});
    let skipped = Settings::read(&PRODUCTS[&0xb6], &invalid);
    assert_eq!(skipped.skipped, 2);
    assert!(skipped.connections.is_empty());
}

#[test]
fn two_transports_keep_distinct_polling_and_share_the_active_stage() {
    let profile = example();
    let imported = Settings::read(&PRODUCTS[&RECEIVER], &profile);
    assert_eq!(imported.skipped, 0);
    assert_eq!(imported.local.len(), 9);
    assert_eq!(
        imported.local["Lighting\u{1f}Brightness\u{1f}Enabled"],
        Preference::Toggle(false)
    );
    assert_eq!(
        imported.local["Lighting\u{1f}Brightness\u{1f}Brightness"],
        Preference::Number(53)
    );
    assert_eq!(
        imported.local["Lighting\u{1f}Switch Off Lighting\u{1f}Idle Timeout"],
        Preference::Number(6)
    );
    assert_eq!(
        imported.local["Scrolling\u{1f}Scroll Options\u{1f}Browser Detection"],
        Preference::Toggle(true)
    );
    assert_eq!(
        imported.local["Lighting\u{1f}Effects\u{1f}Quick Effect"],
        Preference::Choice("Spectrum Cycling".into())
    );
    assert_eq!(imported.connections.len(), 2);
    for (pid, hz) in [(NAGA_V2, 500), (RECEIVER, 125)] {
        let values = &imported.connections[&pid];
        assert_eq!(values.len(), 5);
        assert_eq!(values["Polling"], Setting::Polling(hz));
        assert_eq!(values["DPI"], Setting::Dpi(1300, 1150));
        assert_eq!(
            values["DPI stages"],
            Setting::Stages {
                count: 2,
                active: 2,
                dpi: [[500, 500], [1300, 1150], [0; 2], [0; 2], [0; 2]]
            }
        );
        assert_eq!(values["Sleep after inactivity"], Setting::Sleep(720));
        assert_eq!(values["Low battery threshold"], Setting::Threshold(39));
        assert!(!values.contains_key("Logo brightness"));
    }
    let mut disabled = profile.clone();
    disabled["dpiStages"]["enable"] = json!(false);
    disabled["pollingRateWireless"] = Value::Null;
    let imported = Settings::read(&PRODUCTS[&NAGA_V2], &disabled);
    let receiver = &imported.connections[&RECEIVER];
    assert_eq!(receiver["DPI"], Setting::Dpi(750, 1100));
    assert!(matches!(
        receiver["DPI stages"],
        Setting::Stages {
            count: 1,
            active: 1,
            ..
        }
    ));
    assert_eq!(
        imported.axes[&RECEIVER].disabled,
        [[500, 500], [1300, 1150]]
    );
    assert_eq!(imported.axes[&RECEIVER].active, 1);
    assert!(!receiver.contains_key("Polling"));
    for model in [0xe7, 0xe8] {
        assert!(Settings::read(&PRODUCTS[&model], &profile).is_empty());
    }
}

#[test]
fn v2_tracking_preserves_both_modes_and_drafts_only_the_selected_distances() {
    use crate::catalog::calibration::Distances;
    let key = |label| preference_key("Calibration", "Smart Tracking", label);
    for (stage, name, lift, land) in [(1, "Low", 2, 1), (2, "Medium", 13, 9), (3, "High", 26, 25)] {
        for asymmetric in [false, true] {
            let data = json!({"calibration":{"smartTracking":{
                "isAsymmetric":asymmetric, "trackingDistance":stage,
                "liftOffDistance":lift, "landingDistance":land
            }}});
            let settings = Settings::read(&PRODUCTS[&NAGA_V2], &data);
            assert_eq!(settings.skipped, 0);
            assert_eq!(
                settings.local[&key("Asymmetric Cut-Off")],
                Preference::Toggle(asymmetric)
            );
            assert_eq!(
                settings.local[&key("Tracking Distance")],
                Preference::Choice(name.into())
            );
            assert_eq!(
                settings.local[&key("Lift-Off Distance")],
                Preference::Number(i32::from(lift))
            );
            assert_eq!(
                settings.local[&key("Landing Distance")],
                Preference::Number(i32::from(land))
            );
            let expected = if asymmetric {
                Distances::Asymmetric { lift, land }
            } else {
                Distances::Standard(stage)
            };
            assert_eq!(settings.connections.len(), 2);
            for pid in [NAGA_V2, RECEIVER] {
                assert_eq!(
                    settings.connections[&pid][Control::Tracking.label()],
                    Setting::Tracking(expected)
                );
            }
        }
    }
}

#[test]
fn v2_tracking_never_substitutes_the_other_mode_for_invalid_active_distances() {
    for (lift, land) in [(1, 1), (2, 0), (2, 2), (2, 3), (27, 25), (26, 26), (258, 1)] {
        let data = json!({"calibration":{"smartTracking":{
            "isAsymmetric":true, "trackingDistance":2, "liftOffDistance":lift, "landingDistance":land
        }}});
        let settings = Settings::read(&PRODUCTS[&NAGA_V2], &data);
        assert_eq!(settings.skipped, 1);
        assert!(settings.connections.is_empty());
        assert_eq!(settings.local.len(), 2);
    }
    for sensor in [
        json!({"isAsymmetric":false, "trackingDistance":4, "liftOffDistance":13, "landingDistance":12}),
        json!({"isAsymmetric":true, "trackingDistance":2, "liftOffDistance":13}),
        json!({"trackingDistance":2, "liftOffDistance":13, "landingDistance":12}),
    ] {
        let settings = Settings::read(
            &PRODUCTS[&NAGA_V2],
            &json!({"calibration":{"smartTracking":sensor}}),
        );
        assert_eq!(settings.skipped, 1);
        assert!(settings.connections.is_empty());
    }
}

#[test]
fn malformed_values_are_skipped_without_substituting_other_settings() {
    let mut data = example();
    data["dpiStages"]["count"] = json!(6);
    data["powerSavingValue"] = json!(16);
    data["lowPowerMode"] = json!(31);
    data["pollingRate"] = json!(8000);
    data["brightness"]["value"] = json!(101);
    data["switchOffLighting"]["idleMinutes"] = json!("6");
    data["quickEffects"]["selectedEffectId"] = json!(99);
    let imported = Settings::read(&PRODUCTS[&NAGA_V2], &data);
    assert_eq!(imported.skipped, 12);
    assert_eq!(imported.connections.len(), 1);
    assert_eq!(
        imported.connections[&RECEIVER],
        BTreeMap::from([("Polling".into(), Setting::Polling(125))])
    );
    assert_eq!(imported.local.len(), 6);
    for stages in [
        json!({"count":1,"active":0,"stages":[{"x":100,"y":100}]}),
        json!({"count":2,"active":1,"stages":[{"x":100,"y":100}]}),
        json!({"count":1,"active":1,"stages":[{"x":100,"y":30001}]}),
        json!({"count":1,"active":1,"stages":[{"x":100,"X":200,"y":100}]}),
    ] {
        assert!(super::stages(&stages, NAGA_V2, 30000).is_none());
    }
}

#[test]
fn previous_import_keeps_its_name_and_changed_settings_get_one_numbered_copy() {
    let mut profiles = Profiles::default();
    let mut layers = Layers::default();
    layers[0].insert("ScrollButton".into(), Assignment::default());
    profiles.entries.insert("Existing".into(), layers.clone());
    let import = |p: &mut Profiles| {
        Settings::read(&PRODUCTS[&NAGA_V2], &example()).merge(p, "Existing", layers.clone())
    };
    assert_eq!(import(&mut profiles), ("Existing".into(), false, 10, 9));
    assert_eq!(import(&mut profiles), ("Existing".into(), false, 0, 0));
    let saved = profiles.clone();
    for local in [true, false] {
        let mut changed = saved.clone();
        if local {
            changed.preferences.get_mut("Existing").unwrap().insert(
                "Lighting\u{1f}Brightness\u{1f}Brightness".into(),
                Preference::Number(72),
            );
        } else {
            changed
                .settings
                .get_mut("Existing")
                .unwrap()
                .get_mut(&NAGA_V2)
                .unwrap()
                .insert("Polling".into(), Setting::Polling(1000));
        }
        let original = changed.clone();
        assert_eq!(import(&mut changed), ("Existing (2)".into(), true, 10, 9));
        assert_eq!(changed.settings["Existing"], original.settings["Existing"]);
        assert_eq!(
            changed.preferences["Existing"],
            original.preferences["Existing"]
        );
        assert_eq!(changed.selected, original.selected);
        assert_eq!(import(&mut changed), ("Existing (2)".into(), false, 0, 0));
        assert_eq!(changed.entries.len(), 3);
    }
}

#[test]
fn mixed_dpi_axes_and_high_thresholds_survive_profile_merge() {
    let mut data = example();
    data["dpiStages"]["stages"][0]["independent"] = json!(true);
    data["lowPowerMode"] = json!(30);
    let mut profiles = Profiles::default();
    let read = || Settings::read(&PRODUCTS[&NAGA_V2], &data);
    assert_eq!(
        read().merge(&mut profiles, "Axes", Layers::default()),
        ("Axes".into(), true, 10, 11)
    );
    assert_eq!(
        read().merge(&mut profiles, "Axes", Layers::default()),
        ("Axes".into(), false, 0, 0)
    );
    for pid in [NAGA_V2, RECEIVER] {
        assert_eq!(profiles.stage_options["Axes"][&pid].split, [true]);
        assert_eq!(
            profiles.settings["Axes"][&pid]["Low battery threshold"],
            Setting::Threshold(77)
        );
    }
    profiles
        .stage_options
        .get_mut("Axes")
        .unwrap()
        .get_mut(&RECEIVER)
        .unwrap()
        .split
        .clear();
    assert_eq!(
        read().merge(&mut profiles, "Axes", Layers::default()).0,
        "Axes (2)"
    );
}

#[test]
fn every_mouse_import_is_limited_to_registered_transports_and_controls() {
    let mut scanned = 0;
    let mut data = example();
    data["lowBatteryEffects"] = json!(7);
    for p in PRODUCTS
        .values()
        .filter(|p| p.family == "Mouse" && p.variant == "Main" && !p.dedicated())
    {
        scanned += 1;
        let settings = Settings::read(p, &data);
        let mut profiles = Profiles::default();
        for connection in PRODUCTS.values().filter(|q| {
            q.model == p.model
                && q.controls
                    .iter()
                    .any(|c| matches!(c, Control::Threshold(_)))
        }) {
            let pid = connection.pid;
            let expected = match crate::catalog::power::threshold_grid(pid) {
                Some((3, 10, 1)) => Some(&Setting::Threshold(18)),
                Some((5, 100, 5)) => Some(&Setting::Threshold(39)),
                _ => None,
            };
            assert_eq!(
                settings
                    .connections
                    .get(&pid)
                    .and_then(|s| s.get("Low battery threshold")),
                expected,
                "{pid:04X}"
            );
        }
        for (&pid, map) in &settings.connections {
            let connection = &PRODUCTS[&pid];
            assert_eq!(connection.model, p.model);
            assert_ne!(connection.variant, "BLE");
            assert!(
                map.keys()
                    .all(|key| connection.controls.iter().any(|c| c.label() == key))
            );
        }
        assert!(settings.merge(&mut profiles, "Mouse", Layers::default()).1);
        assert!(
            !Settings::read(p, &data)
                .merge(&mut profiles, "Mouse", Layers::default())
                .1
        );
        assert!(profiles.validate());
    }
    assert_eq!(scanned, 76);
}

#[test]
fn shared_low_power_mode_follows_the_device_and_preserves_profile_overrides() {
    use crate::synapse::profiles::fixtures::doc;

    // Product 170 keeps a 30% critical level on the device record and
    // a separate 5% lighting effect in the factory profile.
    let mouse = &PRODUCTS[&0xab];
    let mut docs = vec![
        json!({"path":"/a/devices/170/profiles/","common":{"itemsMap":{"a":true,"b":true,"c":true}}}),
        doc(
            "/a/devices/170/profiles/a",
            json!({"guid":"a","name":"Shared","lowBatteryEffects":5}),
        ),
        doc(
            "/a/devices/170/profiles/b",
            json!({"guid":"b","name":"Override","lowPowerMode":5}),
        ),
        doc(
            "/a/devices/170/profiles/c",
            json!({"guid":"c","name":"Invalid","lowPowerMode":31}),
        ),
        doc(
            "/b/devices/170/main.json",
            json!({"productId":170,"lowPowerMode":100}),
        ),
        doc(
            "/a/devices/170/main.json",
            json!({"productId":170,"lowPowerMode":30,"powerSavingValue":2}),
        ),
    ];
    let key = "Low battery threshold";
    let (lib, _) = convert_buttons(mouse, &Library::default(), &docs, &[]).unwrap();
    let saved = &lib.products[&0xaa].settings;
    for pid in [0xaa, 0xab] {
        assert_eq!(saved["Shared"][&pid][key], Setting::Threshold(77));
        assert_eq!(saved["Override"][&pid][key], Setting::Threshold(13));
        assert!(!saved["Invalid"][&pid].contains_key(key));
        assert_eq!(
            saved["Shared"][&pid]["Sleep after inactivity"],
            Setting::Sleep(120)
        );
    }
    assert!(!saved["Shared"].contains_key(&0xac));
    assert_eq!(convert_buttons(mouse, &lib, &docs, &[]).unwrap().0, lib);

    // A changed device default must not overwrite a local profile.
    *docs.last_mut().unwrap() = doc(
        "/a/devices/170/main.json",
        json!({"productId":170,"lowPowerMode":100,"powerSavingValue":2}),
    );
    let (changed, _) = convert_buttons(mouse, &lib, &docs, &[]).unwrap();
    let after = &changed.products[&0xaa].settings;
    assert_eq!(after["Shared"], saved["Shared"]);
    assert_eq!(after["Shared (2)"][&0xab][key], Setting::Threshold(255));

    // A mismatched root and another account must not supply a threshold.
    *docs.last_mut().unwrap() = doc(
        "/a/devices/170/main.json",
        json!({"productId":204,"lowPowerMode":80}),
    );
    let (other, _) = convert_buttons(mouse, &Library::default(), &docs, &[]).unwrap();
    assert!(!other.products[&0xaa].settings.contains_key("Shared"));
}

#[test]
fn pro_click_and_atheris_use_their_own_power_and_polling_units() {
    let data = json!({"powerSavingValue":30,"pollingRate":250,"pollingRateWireless":500});
    let pro = Settings::read(&PRODUCTS[&0xc7], &data);
    for (pid, hz) in [(0xc7, 250), (0xc8, 500)] {
        assert_eq!(
            pro.connections[&pid]["Sleep after inactivity"],
            Setting::Sleep(30)
        );
        assert_eq!(pro.connections[&pid]["Polling"], Setting::Polling(hz));
    }
    let data = json!({"lowPowerMode":3,"pollingRate":250,"powerSavingValue":7});
    let atheris = Settings::read(&PRODUCTS[&0x62], &data);
    assert_eq!(
        atheris.connections[&0x62]["Low battery threshold"],
        Setting::Threshold(8)
    );
    assert_eq!(atheris.connections[&0x62]["Polling"], Setting::Polling(250));
    let data = json!({"lowPowerMode":30,"lowBatteryEffects":7});
    let atheris = Settings::read(&PRODUCTS[&0x62], &data);
    assert_eq!(
        atheris.connections[&0x62]["Low battery threshold"],
        Setting::Threshold(18)
    );
}

#[test]
fn model_dpi_spec_applies_to_imported_tables() {
    assert!(pair(&json!({"x":150,"y":150}), 0x62, 7200).is_none());
    assert!(pair(&json!({"x":300,"y":400}), 0x62, 7200).is_none());
    assert!(pair(&json!({"x":300,"y":300}), 0x62, 7200).is_some());
    assert!(pair(&json!({"x":401,"y":400}), NAGA_V2, 30000).is_none());
    assert_eq!(
        pair(&json!({"x":2600,"y":400}), NAGA_V2, 30000),
        Some([2600, 400])
    );
}

#[test]
fn v2_wheel_stage_backfill_is_repeatable() {
    let mut data = example();
    let mut entries = Profiles::default();
    let import = |d: &Value, e: &mut Profiles| {
        Settings::read(&PRODUCTS[&NAGA_V2], d).merge(e, "Wheel", Layers::default())
    };
    assert!(import(&data, &mut entries).1);
    data["scrollWheelStages"]["activeStage"] = json!("SW_DISTINCT");
    data["scrollWheelStages"]["scrollWheelStages"] = json!([
        {"id":"SW_STANDARD","isActive":true},{"id":"SW_ULTRA_FINE","isActive":true},
        {"id":"SW_DISTINCT","isActive":true},{"id":"SW_ADAPTIVE","isActive":true},
        {"id":"SW_SMOOTH_SCROLL","isActive":true},{"id":"SW_CUSTOM","isActive":false}
    ]);
    assert_eq!(import(&data, &mut entries), ("Wheel".into(), false, 0, 1));
    assert_eq!(import(&data, &mut entries), ("Wheel".into(), false, 0, 0));
    let Preference::Wheel(wheel) = &entries.preferences["Wheel"][&crate::wheel::key()] else {
        panic!()
    };
    assert_eq!(wheel.active, 1);
    assert_eq!(wheel.order, [0, 2, 1, 3, 4, 5]);
    data["scrollWheelStages"]["activeStage"] = json!("SW_STANDARD");
    assert_eq!(import(&data, &mut entries).0, "Wheel (2)");
}

#[test]
fn keyboard_import_keeps_function_keys_and_snap_tap_on_the_right_pages() {
    let data = json!({
        "gamingMode":{"state":1,"isWindowsKeyDisabled":true,"isAltTabDisabled":true,"isAltF4Disabled":false},
        "snapTap":{"isEnabled":true},"continuousRapidTrigger":true,
        "actuationPoint":{"0":1.2,"1":1.2},"bottomDeadzone":{"value":"medium"},
        "interruptKey":{"isEnabled":true,"interrupts":["KEY_ANY"]},
        "brightness":{"isEnabled":false,"value":86},
        "quickEffects":{"selectedEffectId":4}
    });
    let mini = Settings::read(&PRODUCTS[&599], &data);
    assert_eq!(
        mini.local[&preference_key("Customize", "Gaming mode", "Disable Alt + Tab")],
        Preference::Toggle(true)
    );
    assert_eq!(
        mini.local[&preference_key("Customize", "Snap Tap", "Enabled")],
        Preference::Toggle(true)
    );
    assert_eq!(
        mini.local[&preference_key("Lighting", "Brightness", "Brightness")],
        Preference::Number(86)
    );
    let reclusa = Settings::read(&PRODUCTS[&756], &data);
    assert_eq!(
        reclusa.local[&preference_key("Actuation", "Snap Tap", "Enabled")],
        Preference::Toggle(true)
    );
    assert_eq!(
        reclusa.local[&preference_key("Actuation", "Actuation", "Actuation Point")],
        Preference::Choice("1.2 mm".into())
    );
    assert_eq!(
        reclusa.local[&preference_key(
            "Customize",
            "Macro & Keystroke Interruption",
            "Interruption"
        )],
        Preference::Choice("Any".into())
    );
}

#[test]
fn keypad_interruptions_keep_the_active_selection_and_reject_unknown_switches() {
    use crate::game_keys::{depth, interrupt};
    let p = &PRODUCTS[&0x2eb];
    let b = p
        .layout()
        .buttons
        .iter()
        .find(|b| depth::original(p, b).is_ok())
        .unwrap();
    let scan = depth::sensor(p, b).unwrap();
    let read = |rule| {
        let data = json!({"interruptKey":rule});
        let mut settings = Settings::read(p, &data);
        settings.switches(p, &data, None);
        interrupt::read(p, &settings.local)
    };
    for names in [json!([b.input]), json!({"0":b.input})] {
        let rule = read(json!({"isEnabled":true,"interruptionKey":"dedicated","interrupts":names}))
            .unwrap();
        assert!(rule.enabled && rule.dedicated);
        assert_eq!(rule.keys, [scan]);
        let any =
            read(json!({"isEnabled":true,"interruptionKey":"any","interrupts":names})).unwrap();
        assert!(any.enabled && !any.dedicated && any.keys.is_empty());
    }
    let any = read(json!({"isEnabled":true,"interrupts":["KEY_ANY"]})).unwrap();
    assert!(any.enabled && !any.dedicated && any.keys.is_empty());
    for names in [json!([]), json!(["KEY_UNKNOWN"]), json!([b.input, b.input])] {
        assert!(read(json!({"isEnabled":true,"interrupts":names})).is_none());
    }
}
#[test]
fn playback_and_timer_fields_follow_each_products_own_page() {
    let source = json!({"voiceClarity":{"isEnabled":true,"value":100},"soundNormalization":{"isEnabled":true,"value":38}});
    for pid in [1330, 1443] {
        let settings = Settings::read(&PRODUCTS[&pid], &source);
        assert_eq!(
            settings.local[&preference_key("Sound", "Center Focus", "Enabled")],
            Preference::Toggle(true)
        );
        assert!(!settings.local.contains_key(&preference_key(
            "Sound",
            "Voice Clarity",
            "Voice Clarity"
        )));
    }
    for pid in [694, 695, 696] {
        let settings = Settings::read(&PRODUCTS[&pid], &source);
        for (g, n) in [("Voice Clarity", 100), ("Sound Normalization", 38)] {
            assert_eq!(
                settings.local[&preference_key("Sound", g, "Enabled")],
                Preference::Toggle(true)
            );
            assert_eq!(
                settings.local[&preference_key("Sound", g, g)],
                Preference::Number(n)
            );
        }
    }
    for pid in [0xf64, 0xf66, 0xf6d] {
        let settings = Settings::read(
            &PRODUCTS[&pid],
            &json!({"powerSaving":{"value":40,"isEnabled":true}}),
        );
        let c = &settings.connections[&pid];
        assert_eq!(c[Control::SilenceTimeout.label()], Setting::Sleep(2400));
        assert_eq!(c[Control::SilenceDetection.label()], Setting::Toggle(true));
    }
}
#[test]
fn mic_volume_import_targets_the_os_endpoint_without_projecting_usb_gain() {
    for pid in [0x529, 0x52d, 0x58c] {
        let p = &PRODUCTS[&pid];
        let prefs = Settings::read(p, &json!({"micVolume":{"isEnabled":false,"value":62}}));
        let field = |name| prefs.local.get(&preference_key("Mic", "Microphone", name));
        assert_eq!(
            field("Microphone Volume"),
            Some(&Preference::Number(62)),
            "{pid:04X}"
        );
        assert_eq!(
            field("Enabled").cloned(),
            (pid != 0x529).then_some(Preference::Toggle(false))
        );
        for values in prefs.connections.values() {
            assert!(
                !values.contains_key("Mute microphone")
                    && !values.contains_key("Microphone Volume")
            );
        }
    }
}

#[test]
fn headsets_preserve_signed_band_gains_from_the_selected_preset_only() {
    let mut data = json!({
        "micVolume":{"isEnabled":true,"value":76},
        "bassBoost":{"isEnabled":true,"value":42},
        "micVoiceClarity":{"isEnabled":true,"value":80},
        "micSideTone":{"isEnabled":false,"value":65},
        "audioEqualizer":{"selectedMode":"standard","presets":{
            "selectedPreset":{"standard":"music"},
            "standard":[{"name":"game","current":[1,2,3,4,5,6,7,8,9,10]},
                {"name":"music","current":[-6,-4,-2,0,1,3,1,0,-7,8]}]}}
    });
    let read = |d: &Value| Settings::read(&PRODUCTS[&1306], d);
    let headset = read(&data);
    assert_eq!(
        headset.local[&preference_key("Sound", "Audio Equalizer", "Preset")],
        Preference::Choice("Music".into())
    );
    assert_eq!(
        headset.local[&preference_key("Sound", "Audio Equalizer", "31Hz")],
        Preference::Number(-6)
    );
    assert_eq!(
        headset.local[&preference_key("Sound", "Audio Equalizer", "16kHz")],
        Preference::Number(8)
    );
    assert_eq!(
        headset.local[&preference_key("Mic", "Microphone", "Microphone Volume")],
        Preference::Number(76)
    );
    assert_eq!(
        headset.local[&preference_key("Mic", "Mic Monitoring (Sidetone)", "Enabled")],
        Preference::Toggle(false)
    );
    assert_eq!(
        headset.local[&preference_key("Mic", "Enhancements", "Vocal Clarity Level")],
        Preference::Number(80)
    );
    data["audioEqualizer"]["presets"]["standard"][1]["current"][7] = json!(13);
    let invalid = read(&data);
    assert_eq!(invalid.skipped, 1);
    assert!(!invalid.local.keys().any(|key| key.ends_with("Hz")));
}

#[test]
fn buttonless_profiles_preserve_root_power_and_refuse_unregistered_devices() {
    let clio = &PRODUCTS[&0x570];
    assert!(!clio.can_assign() && can_import(clio));
    assert!(!can_import(&PRODUCTS[&4130]));
    let doc = |suffix: &str, data: Value| json!({"path":format!("/account/devices/1392/{suffix}"),"common":{"body":json!({"payload":data.to_string()}).to_string()}});
    let docs = vec![
        json!({"path":"/account/devices/1392/profiles/","common":{"itemsMap":{"id":true}}}),
        doc("profiles/id", json!({"guid":"id","name":"Speaker"})),
        doc(
            "main.json",
            json!({"productId":1392,"powerSaving":{"isEnabled":true,"value":21}}),
        ),
    ];
    let (library, report) = convert_buttons(clio, &Library::default(), &docs, &[]).unwrap();
    assert!(report.contains("1 new profiles"));
    let settings = &library.products[&1392].settings["Speaker"][&1392];
    assert_eq!(
        settings[Control::SilenceTimeout.label()],
        Setting::Sleep(1260)
    );
    assert_eq!(
        settings[Control::SilenceDetection.label()],
        Setting::Toggle(true)
    );
    assert_eq!(
        library,
        convert_buttons(clio, &library, &docs, &[]).unwrap().0
    );
}

#[test]
fn camera_import_uses_the_selected_image_dataset_and_preserves_white_balance() {
    let data = json!({"camera":{"cameraMode":"auto"},"imageMode":1,"image":[
        {"name":"default","dataSet":{"brightness":100}},
        {"name":"cool","dataSet":{"brightness":70,"whiteBalance":{"isAuto":false,"value":3950}}}
    ]});
    let imported = Settings::read(&PRODUCTS[&3587], &data);
    #[cfg(any(windows, target_os = "linux"))]
    assert_eq!(
        imported.connections[&3587]["Brightness"],
        Setting::Camera(70)
    );
    #[cfg(target_os = "macos")]
    assert!(imported.connections.is_empty());
    for (label, value) in [
        ("Image Preset", Preference::Choice("Cool".into())),
        ("Brightness", Preference::Number(70)),
        ("White Balance", Preference::Number(3950)),
        ("Auto White Balance", Preference::Toggle(false)),
    ] {
        assert_eq!(
            imported
                .local
                .get(&preference_key("Customize", "Image", label)),
            Some(&value)
        );
    }
}

#[test]
fn mixer_phantom_power_mic_mode_and_gain_are_never_profile_edits() {
    let p = &PRODUCTS[&0x053e];
    let mut data = Profiles::default();
    for enabled in [true, false] {
        let settings = Settings::read(
            p,
            &json!({
                "micSetup": {
                    "useMode": "BASIC",
                    "xlr": {"isEnabled":enabled, "value":95, "min":0, "max":100},
                    "mic": {"isEnabled":enabled, "value":80}
                },
                "status48v": enabled,
                "phantomPower": enabled,
                "micGain": 96
            }),
        );
        assert!(settings.local.is_empty());
        assert!(settings.connections.values().all(|m| m.is_empty()));
        assert_eq!(settings.merge(&mut data, "Studio", Layers::default()).2, 0);
    }
}

#[test]
fn seiren_rates_import_as_explicit_choices_without_reopening_inputs() {
    use crate::catalog::levels::rates::{TITLE, choice};
    let key = crate::product::preference_key("Mic", "Microphone", TITLE);
    for pid in [0x542, 0x543, 0x56a, 0x56f, 0x58e, 0x5a6] {
        let p = &PRODUCTS[&pid];
        assert!(can_import(p));
        for rate in [44_100, 48_000, 96_000, 192_000] {
            let settings = Settings::read(p, &json!({"samplingRate":rate}));
            let expected = match rate {
                44_100 => !matches!(pid, 0x58e | 0x5a6),
                48_000 => true,
                96_000 => pid != 0x543,
                _ => false,
            };
            assert_eq!(
                settings.local.get(&key).cloned(),
                expected.then(|| Preference::Choice(choice(pid, rate))),
                "{pid:X} / {rate}"
            );
            assert!(
                settings
                    .connections
                    .values()
                    .all(|c| !c.contains_key(TITLE))
            );
        }
    }
}

#[test]
fn monitoring_import_survives_profile_selection_and_does_not_override_edits() {
    let p = &PRODUCTS[&0xd03];
    let path = format!("/account/devices/{}/profiles/", p.model);
    let data = json!({
        "guid":"id","name":"Capture",
        "masterVolume":{"value":67, "isEnabled":false},"pcVolume":{"value":25, "isEnabled":true},
        "hdmiVolume":{"value":50},"micVolume":{"value":43,"isEnabled":0},
        "pcMicVolume":{"value":20,"isEnabled":false}
    });
    let docs = vec![
        json!({"path":path,"common":{"itemsMap":{"id":true}}}),
        json!({"path":format!("{path}id"),"common":{"body":json!({"payload":data.to_string()}).to_string()}}),
    ];
    let (mut lib, _) = convert_buttons(p, &Library::default(), &docs, &[]).unwrap();
    let profiles = lib.products.get_mut(&p.model).unwrap();
    let settings = &profiles.settings["Capture"][&p.pid];
    for (name, n) in [("Master Volume", 67), ("PC", 25), ("HDMI", 50), ("Mic", 43)] {
        assert_eq!(settings[name], Setting::Monitor(n));
    }
    assert_eq!(settings.len(), 6);
    assert_eq!(settings["Mute master output"], Setting::Toggle(true));
    assert_eq!(settings["Mute PC monitor"], Setting::Toggle(false));
    profiles
        .settings
        .get_mut("Capture")
        .unwrap()
        .get_mut(&p.pid)
        .unwrap()
        .insert("Mic".into(), Setting::Monitor(89));
    let (again, _) = convert_buttons(p, &lib, &docs, &[]).unwrap();
    let profiles = &again.products[&p.model];
    assert_eq!(
        profiles.settings["Capture"][&p.pid]["Mic"],
        Setting::Monitor(89)
    );
    assert_eq!(
        profiles.settings["Capture (2)"][&p.pid]["Mic"],
        Setting::Monitor(43)
    );
}

#[test]
fn catalog_import_never_creates_an_empty_device_profile_for_unrecognized_data() {
    let mut supported = 0;
    let mut no_buttons = 0;
    for p in PRODUCTS
        .values()
        .filter(|p| p.variant == "Main" && can_import(p))
    {
        supported += 1;
        if p.can_assign() {
            continue;
        }
        no_buttons += 1;
        let path = format!("/account/devices/{}/profiles/", p.model);
        let data = json!({"guid":"id","name":"Unsupported","unrelated":123});
        let docs = vec![
            json!({"path":path,"common":{"itemsMap":{"id":true}}}),
            json!({"path":format!("{path}id"),"common":{"body":json!({"payload":data.to_string()}).to_string()}}),
        ];
        let (lib, report) = convert_buttons(p, &Library::default(), &docs, &[]).unwrap();
        assert!(
            lib.products.is_empty() && report.contains("no recognized profile settings"),
            "{}",
            p.name
        );
    }
    assert!(supported >= 300 && no_buttons >= 90);
}

#[test]
fn controller_import_distinguishes_left_from_right_when_source_order_changes() {
    let data = json!({
        "pollingRate":500,"controllerAnalogCircularity":"Circular",
        "controllerDeadzone":{"deadzones":[{"controllerId":2,"value":8},{"controllerId":1,"value":4}]},
        "controllerDPadIgnoreDiagonals":true,
        "controllerDPadSOCD":"first",
        "controllerAnalogActuation":{"analogActuations":[{"controllerId":2,"isActive":true,"startRange":15,"endRange":100}]},
        "controllerDigitalActuation":{"digitalActuations":[{"controllerId":1,"isActive":true,"actuationPoint":40,"isRapidTrigger":true}]}
    });
    let imported = Settings::read(&PRODUCTS[&2676], &data);
    // Both PC USB variants and their receivers, never the Xbox routes.
    assert_eq!(imported.connections.len(), 4);
    for pid in [0xa74, 0xa75, 0xa78, 0xa79] {
        let values = &imported.connections[&pid];
        assert_eq!(
            values["4-way D-pad (ignore diagonals)"],
            Setting::Toggle(true)
        );
        assert_eq!(
            values["Circular mode on left thumbstick"],
            Setting::Toggle(true)
        );
        assert_eq!(
            values["Circular mode on right thumbstick"],
            Setting::Toggle(true)
        );
        assert_eq!(values["Polling"], Setting::Polling(500));
        use crate::catalog::gamepad::Trigger;
        assert_eq!(
            values["Left trigger"],
            Setting::Trigger(Trigger::Digital {
                point: 40,
                rapid: true
            })
        );
        assert_eq!(
            values["Right trigger"],
            Setting::Trigger(Trigger::Analog {
                start: 15,
                end: 100
            })
        );
    }
    assert_eq!(
        imported.local[&preference_key("Thumbsticks", "Deadzone", "Left Thumbstick")],
        Preference::Number(4)
    );
    assert_eq!(
        imported.local[&preference_key("Triggers", "Right Trigger Mode", "Range Start")],
        Preference::Number(15)
    );
    assert_eq!(
        imported.local[&preference_key("Triggers", "Left Trigger Mode", "Rapid Trigger")],
        Preference::Toggle(true)
    );
    assert_eq!(
        imported.local[&preference_key("Customize", "D-pad Directions", "Directions")],
        Preference::Choice("4-Way".into())
    );
}

#[test]
fn imported_speaker_default_is_not_mislabeled_as_game() {
    let data = json!({"audioEqualizer":{"selectedMode":"standard","presets":{"selectedPreset":{"standard":"default"},"standard":[{"name":"default","current":[0,0,0,0,0,0,0,0,0,0]}]}}});
    for pid in [1330, 1370, 1372, 1374, 1427, 1443, 1451, 1453, 1459] {
        let imported = Settings::read(&PRODUCTS[&pid], &data);
        let section = if pid == 1427 { "Sound" } else { "EQ" };
        assert_eq!(
            imported.local[&preference_key(section, "Audio Equalizer", "Preset")],
            Preference::Choice("Default".into())
        );
    }
}

#[test]
fn blade_curves_keep_distinct_output_grids_for_shuffled_frequency_records() {
    use crate::equalizer::Editor;
    let mut records: Vec<_> = [31, 63, 125, 250, 500, 1000, 2000, 4000, 8000, 16000]
        .into_iter()
        .enumerate()
        .map(|(i, frequency)| json!({"frequency":frequency,"decibel":i as i32-5}))
        .collect();
    records.reverse();
    for pid in [694, 695, 696, 709, 710, 711, 736, 737] {
        let product = &PRODUCTS[&pid];
        let read = |standard: &[serde_json::Value], headphones: &[serde_json::Value]| {
            Settings::read(
                product,
                &json!({"audioEqualizer":{"selectedMode":"standard","presets":{
                    "selectedPreset":{"standard":"music","headphones":"custom"},
                    "standard":[{"name":"music","current":standard}],
                    "headphones":[{"name":"custom","current":headphones}]
                }}}),
            )
        };
        let panel = panels::for_tab(pid, "Sound")
            .iter()
            .find(|p| p.equalizer.is_some())
            .unwrap();
        for speakers in [&records[..7], &records[..]] {
            let saved = read(speakers, &records);
            assert_eq!(saved.skipped, 0);
            let mut eq = Editor::open("Sound", panel, |k| saved.local.get(k)).unwrap();
            assert_eq!(eq.gains(), [-2, -1, 0, 1, 2, 3, 4]);
            eq.set_mode(1);
            assert_eq!(eq.gains(), [-5, -4, -3, -2, -1, 0, 1, 2, 3, 4]);
        }
        assert_eq!(read(&records, &records[..7]).skipped, 1);
        for hz in [63, 32] {
            let mut wrong = records.clone();
            wrong[9]["frequency"] = json!(hz);
            assert_eq!(read(&wrong, &records).skipped, 1);
            assert_eq!(read(&records, &wrong).skipped, 1);
        }
    }
}

#[test]
fn blade_speaker_presets_align_by_frequency() {
    let data = json!({"audioEqualizer":{"selectedMode":"standard","presets":{
        "selectedPreset":{"standard":"music"},
        "standard":[{"name":"music","current":[0,0,0,3,2,-2,-2,3,2,0]}]
    }}});
    for pid in [694, 695, 696, 709, 710, 711, 736, 737] {
        let imported = Settings::read(&PRODUCTS[&pid], &data);
        assert_eq!(imported.skipped, 0, "{pid}");
        for (label, gain) in [("250Hz", 3), ("16kHz", 0)] {
            let key = crate::product::preference_key("Sound", "Audio Equalizer", label);
            assert_eq!(imported.local[&key], Preference::Number(gain), "{pid}");
        }
    }
}

#[test]
fn controller_import_preserves_opposite_directions_and_exact_stick_values() {
    use crate::catalog::gamepad::Socd;
    let kit = Settings::read(
        &PRODUCTS[&0x1013],
        &json!({
            "controllerModeSwitch":{"mode":"standard"},
            "controllerDPadSOCD":"absoluteUp","pollingRate":250,
        }),
    );
    let settings = &kit.connections[&0x1013];
    assert_eq!(settings["SOCD Settings"], Setting::Socd(Socd::AbsoluteUp));
    assert_eq!(settings["Instant mode switching"], Setting::Toggle(true));
    assert_eq!(settings["Polling"], Setting::Polling(250));
    assert!(!kit.connections.contains_key(&0x1012));

    let data = json!({
        "controllerDPadSOCD":"first",
        "controllerDeadzone":{"preventDoubleDeadzone":true,"deadzones":[
          {"controllerId":2,"value":11},{"controllerId":1,"value":5}]},
        "controllerSensitivity":{"sensitivityValues":[
          {"controllerId":2,"value":80},{"controllerId":1,"value":30}]},
    });
    for pid in [0xa45, 0xa4c, 0xa57, 0xa5a, 0xa74, 0xa7c, 0x1025, 0x1030] {
        let parsed = Settings::read(&PRODUCTS[&pid], &data);
        let settings = &parsed.connections[&pid];
        assert_eq!(settings["Left thumbstick deadzone"], Setting::Deadzone(5));
        assert_eq!(settings["Right thumbstick deadzone"], Setting::Deadzone(11));
        assert_eq!(
            settings["Left thumbstick sensitivity clutch"],
            Setting::Clutch(30)
        );
        assert_eq!(
            settings["Right thumbstick sensitivity clutch"],
            Setting::Clutch(80)
        );
        assert_eq!(settings["Prevent double deadzones"], Setting::Toggle(true));
        if pid == 0xa74 {
            assert_eq!(settings["SOCD Settings"], Setting::Socd(Socd::First));
        }
    }
}

#[test]
fn audio_assignments_import_per_model_and_only_for_existing_connections() {
    use crate::catalog::headset::Setting as F;
    let import = |pid, data: Value| Settings::read(&PRODUCTS[&pid], &data);
    let button = json!({"inputID":"KEY_SWITCH_AUDIO_EQ","outputType":"audioGroup","audioGroup":{"audioAssignment":"ToggleMicMonitoring"}});
    for pid in [0x567, 0x56b, 0x587] {
        let settings = import(pid, json!({"mappings":[button]}));
        for id in [pid, pid + 1] {
            assert_eq!(
                settings.connections[&id]["Button function"],
                Setting::Headset(F::Button, 1)
            );
        }
        assert_eq!(settings.connections.len(), 2);
        let duplicate = import(pid, json!({"mappings":[button,button]}));
        assert!(duplicate.skipped > 0);
        assert!(
            duplicate
                .connections
                .values()
                .all(|m| !m.contains_key("Button function"))
        );
    }
    for pid in [0x576, 0x579, 0xa4e, 0xa51, 0x101c, 0x101e] {
        let settings = import(
            pid,
            json!({"mappings":[{"inputID":"KEY_SWITCH_AUDIO_EQ","outputType":"disableGroup"}]}),
        );
        assert_eq!(
            settings.connections[&pid]["Roller function"],
            Setting::Headset(F::Roller, 47)
        );
        let wrong = import(pid, json!({"mappings":[button]}));
        assert!(wrong.skipped > 0);
        assert!(
            wrong
                .connections
                .values()
                .all(|m| !m.contains_key("Roller function"))
        );
    }
    let settings = import(
        0x593,
        json!({"mfbMappings":{"mappingList":[
            {"trigger":"longpress","function":3},{"trigger":"singlepress","function":255},
            {"trigger":"doublepress","function":17}
        ]}}),
    );
    for id in [0x592, 0x593] {
        let s = &settings.connections[&id];
        assert_eq!(s["Long press"], Setting::Headset(F::Hold, 3));
        assert_eq!(s["Single press"], Setting::Headset(F::Single, 255));
        assert!(!s.contains_key("Double press"));
    }
    assert!(settings.skipped > 0);
}

#[test]
fn headset_gestures_preserve_missing_empty_and_three_independent_disables() {
    use crate::catalog::headset::Setting as F;
    let p = &PRODUCTS[&0x0593];
    let fields = [F::Single, F::Double, F::Hold];
    let disabled = json!({"mappingList":[
        {"trigger":"doublepress","function":255},
        {"trigger":"longpress","function":255},
        {"trigger":"singlepress","function":255}
    ]});
    for (data, inferred) in [
        (json!({"mfbMappings":[]}), true),
        (json!({"mfbMappings":{"mappingList":[]}}), true),
        (json!({"mfbMappings":disabled}), false),
        (json!({"mfbMappings":disabled["mappingList"]}), false),
    ] {
        let settings = Settings::read(p, &data);
        assert_eq!(settings.empty_headset_gestures, inferred);
        assert_eq!(settings.skipped, 0);
        let path = format!("/account/devices/{}/profiles/", p.model);
        let mut record = data;
        record["guid"] = json!("id");
        record["name"] = json!("Headset");
        let docs = vec![
            json!({"path":path,"common":{"itemsMap":{"id":true}}}),
            json!({"path":format!("{path}id"),"common":{"body":json!({"payload":record.to_string()}).to_string()}}),
        ];
        let (lib, report) = convert_buttons(p, &Library::default(), &docs, &[]).unwrap();
        assert_eq!(
            report.contains("empty headset button list"),
            inferred,
            "{report}"
        );
        assert_eq!(settings.connections.len(), 2);
        let stored = &lib.products[&p.model].settings["Headset"];
        for pid in [0x0592, 0x0593] {
            for field in fields {
                assert_eq!(stored[&pid][field.label()], Setting::Headset(field, 255));
            }
        }
    }
    for data in [
        json!({}),
        json!({"mfbMappings":null}),
        json!({"mfbMappings":{}}),
        json!({"mfbMappings":{"mappingList":false}}),
        json!({"mfbMappings":[{}]}),
    ] {
        let settings = Settings::read(p, &data);
        assert!(!settings.empty_headset_gestures);
        assert!(settings.connections.is_empty());
    }
    let partial = Settings::read(
        p,
        &json!({"mfbMappings":[
            {"trigger":"doublepress","function":255},
            {"trigger":"doublepress","function":null},
            {"trigger":"longpress","function":4}
        ]}),
    );
    assert!(!partial.empty_headset_gestures);
    assert_eq!(partial.skipped, 2);
    for v in partial.connections.values() {
        assert_eq!(v.len(), 1);
        assert_eq!(v[F::Hold.label()], Setting::Headset(F::Hold, 4));
    }
    let other = Settings::read(&PRODUCTS[&0x0567], &json!({"mfbMappings":[]}));
    assert!(!other.empty_headset_gestures && other.connections.is_empty());
}

#[test]
fn audio_assignments_import_receiver_knob_order_independently_of_list_order() {
    use crate::catalog::headset::Setting as F;
    let controls: Vec<_> = [
        "HAPTICS_PROFILE",
        "VOLUME",
        "HAPTIC_INTENSITY",
        "SWITCH_AUDIO_EQ",
        "SWITCH_INPUT_SOURCE",
        "MIC_MONITORING",
        "CHAT_BALANCE",
        "LIGHTING_BRIGHNESS",
        "OLED_BRIGHNESS",
    ]
    .into_iter()
    .map(|id| json!({"content":id,"isEnabled":matches!(id,"HAPTICS_PROFILE"|"CHAT_BALANCE")}))
    .collect();
    let mut data = json!({"mappings":[{"inputID":"KEY_VOLUME","outputType":"knobGroup",
        "knobGroup":{"controlKnobAssignment":"ChatBalance"},"knobFunctions":controls}]});
    let read = |v: &Value| Settings::read(&PRODUCTS[&0x567], v);
    let s = read(&data);
    assert_eq!(
        s.connections[&0x568]["Active dial mode"],
        Setting::Headset(F::Dial, 20)
    );
    assert_eq!(
        s.connections[&0x568]["Dial modes"],
        Setting::Headset(F::Cycle, 0x120)
    );
    assert!(!s.connections.contains_key(&0x567));
    data["mappings"][0]["knobFunctions"]
        .as_array_mut()
        .unwrap()
        .pop();
    assert!(!read(&data).connections[&0x568].contains_key("Dial modes"));
    data["mappings"][0]["knobGroup"]["controlKnobAssignment"] = "Volume".into();
    let invalid = read(&data);
    assert!(invalid.skipped > 0);
    assert!(!invalid.connections.contains_key(&0x568));
}

#[test]
fn each_controller_imports_both_trigger_modes_and_rejects_conflicting_sides() {
    use crate::catalog::gamepad::Trigger;
    let data = json!({
        "controllerDigitalActuation":{"digitalActuations":[
            {"controllerId":2,"isActive":true,"actuationPoint":86,"isRapidTrigger":1},
            {"controllerId":1,"isActive":false,"actuationPoint":0,"isRapidTrigger":0}
        ]},
        "controllerAnalogActuation":{"analogActuations":[
            {"controllerId":1,"isActive":true,"startRange":7,"endRange":91},
            {"controllerId":2,"isActive":false,"startRange":0,"endRange":100}
        ]}
    });
    for pid in [0xa45, 0xa4c, 0xa57, 0xa74, 0xa7c, 0x1025, 0x1030] {
        let p = &PRODUCTS[&pid];
        let profile = Settings::read(p, &data);
        let values = &profile.connections[&pid];
        assert_eq!(
            values["Left trigger"],
            Setting::Trigger(Trigger::Analog { start: 7, end: 91 })
        );
        assert_eq!(
            values["Right trigger"],
            Setting::Trigger(Trigger::Digital {
                point: 86,
                rapid: true
            })
        );
        for i in 0..4 {
            let mut bad = data.clone();
            let list = &mut bad["controllerAnalogActuation"]["analogActuations"];
            match i {
                0 => list[0]["startRange"] = json!(91),
                1 => list
                    .as_array_mut()
                    .unwrap()
                    .push(json!({"controllerId":1,"isActive":false})),
                2 => {
                    bad["controllerDigitalActuation"]["digitalActuations"][1]["isActive"] =
                        json!(true)
                }
                _ => {
                    bad["controllerDigitalActuation"]["digitalActuations"][1]["isActive"] =
                        json!("false")
                }
            }
            let imported = Settings::read(p, &bad);
            assert!(imported.skipped > 0);
            assert!(!imported.connections[&pid].contains_key("Left trigger"));
            assert_eq!(
                imported.connections[&pid]["Right trigger"],
                values["Right trigger"]
            );
        }
    }
}

#[test]
fn advanced_routes_import_rotation_and_custom_points_without_inventing_ble_settings() {
    let mut profile = json!({"rotation":{"isEnabled":true,"value":-27},"dynamicSensitivity":{
        "mode":3,"state":1,"templateId":3,
        "points":[{"x":0,"y":1.0},{"x":4.2,"y":0.1},{"x":30,"y":3},{"x":70,"y":1.2},{"x":120,"y":2.25}]
    }});
    let imported = Settings::read(&PRODUCTS[&0xe2], &profile);
    for pid in [0xe2, 0xe3] {
        let values = &imported.connections[&pid];
        assert_eq!(values["Rotation"], Setting::Rotation(true, -27));
        let Setting::Dynamic(d) = values["Dynamic Sensitivity"] else {
            panic!()
        };
        assert!(d.enabled && d.mode == 3);
        let crate::catalog::advanced::Curve::Points(p) = d.custom else {
            panic!()
        };
        assert_eq!(p.handles()[1], [4.2, 0.1]);
    }
    assert!(!imported.connections.contains_key(&0xe4));
    profile["dynamicSensitivity"]["customSensorAccelerations"] = json!(vec![1.; 250]);
    profile["rotation"]["value"] = json!(50);
    let invalid = Settings::read(&PRODUCTS[&0xe2], &profile);
    assert!(
        invalid
            .connections
            .values()
            .all(|s| !s.contains_key("Dynamic Sensitivity") && !s.contains_key("Rotation"))
    );
    assert!(invalid.skipped > 0);
}

#[test]
fn quick_effect_options_keep_color_count_direction_and_duration() {
    use crate::catalog::presets::{self, Palette, Preset};
    let project = |id: u8, params: Value| {
        let data = json!({"quickEffects":{"selectedEffectId":id,"selectedEffectSetting":params}});
        let entry = Settings::read(&PRODUCTS[&600], &data);
        presets::from_preferences(|label| {
            entry
                .local
                .get(&preference_key("Lighting", "Effects", label))
        })
        .unwrap()
    };
    for (id, params, expected) in [
        (
            2,
            json!({"color1":"#ff0011","color2":"#aabbcf","speed":1}),
            Preset::Pulse {
                speed: 1,
                palette: Palette::Pair([255, 0, 17], [170, 187, 207]),
            },
        ),
        (3, json!({"speed":3}), Preset::Spectrum(3)),
        (
            4,
            json!({"direction":1,"speed":2}),
            Preset::Wave {
                direction: 2,
                rate: 55,
            },
        ),
        (
            4,
            json!({"direction":2,"speed":75}),
            Preset::Wave {
                direction: 1,
                rate: 75,
            },
        ),
        (
            5,
            json!({"color1":"#ff0000","duration":1}),
            Preset::Reactive {
                color: [255, 0, 0],
                duration: 1,
            },
        ),
        (
            7,
            json!({"duration":3,"isRandom":true}),
            Preset::Starlight {
                palette: Palette::Random,
                duration: 3,
            },
        ),
        (13, json!({"direction":2}), Preset::Wheel { reverse: true }),
    ] {
        assert_eq!(project(id, params), Some(Setting::Preset(expected)));
    }
}

#[test]
fn model_specific_distance_choices_do_not_collapse_to_medium() {
    use crate::catalog::calibration::Distances;
    let key = preference_key("Calibration", "Smart Tracking", "Tracking Distance");
    let data = json!({"calibration":{"smartTracking":{
        "isAsymmetric":false,"trackingDistance":2,"liftOffDistance":3,"landingDistance":1
    }}});
    for (pid, label, stored) in [
        (131, "2mm", Some(2)),
        (185, "High", None),
        (196, "High", Some(3)),
        (218, "High", Some(3)),
        (122, "Medium", Some(2)),
        (45061, "Medium", Some(2)),
    ] {
        let p = Settings::read(&PRODUCTS[&pid], &data);
        assert_eq!(
            p.local.get(&key),
            Some(&Preference::Choice(label.into())),
            "{pid}"
        );
        assert_eq!(
            p.connections
                .get(&pid)
                .and_then(|map| map.get("Smart Tracking"))
                .copied(),
            stored.map(|n| Setting::Tracking(Distances::Standard(n))),
            "{pid}"
        );
    }
    let asym = json!({"calibration":{"smartTracking":{
        "isAsymmetric":true,"trackingDistance":2,"liftOffDistance":13,"landingDistance":12
    }}});
    let legacy = Settings::read(&PRODUCTS[&122], &asym);
    assert!(legacy.skipped > 0);
    assert!(legacy.connections.is_empty());
    let modern = Settings::read(&PRODUCTS[&192], &asym);
    assert_eq!(
        modern.connections[&192]["Smart Tracking"],
        Setting::Tracking(Distances::Asymmetric { lift: 13, land: 12 })
    );
}
#[test]
fn old_calibration_value_round_trips_without_enabling_it_on_other_sensors() {
    let original = r#"{"V2Tracking":{"Asymmetric":{"lift":13,"land":12}}}"#;
    let distance: Setting = serde_json::from_str(original).unwrap();
    let restored: Setting =
        serde_json::from_str(&serde_json::to_string(&distance).unwrap()).unwrap();
    assert_eq!(restored, distance);
    assert!(crate::catalog::saved::accepts(
        NAGA_V2,
        "Smart Tracking",
        restored
    ));
    assert!(!crate::catalog::saved::accepts(
        122,
        "Smart Tracking",
        restored
    ));
}

#[test]
fn imported_wheel_keeps_the_selected_mode_cycle_mask_and_independent_levels() {
    use crate::catalog::scroll::{Cycle, Field};
    let mut data = json!({"scrollWheel":{
        "scrollMode":"MicroTactile", "disabledModes":["FreeSpin"],
        "smartReelLevel":2, "accelerationLevel":3, "smartReelEnabled":true, "accelerationEnabled":false
    }});
    let read = |d: &Value| Settings::read(&PRODUCTS[&226], d);
    let settings = read(&data);
    assert_eq!(settings.connections.len(), 2);
    for controls in settings.connections.values() {
        assert_eq!(
            controls[Field::Mode.label()],
            Setting::WheelModes(Cycle {
                active: 2,
                enabled: 5
            })
        );
        assert_eq!(controls[Field::Reel.label()], Setting::WheelLevel(2));
        assert_eq!(
            controls[Field::Acceleration.label()],
            Setting::WheelLevel(3)
        );
        assert_eq!(controls["Smart-Reel"], Setting::Toggle(true));
        assert_eq!(controls["Scroll acceleration"], Setting::Toggle(false));
    }
    // A partial or inconsistent cycle cannot replace the current hardware mask.
    for invalid in [json!(["PrecisionTactile"]), Value::Null] {
        data["scrollWheel"]["disabledModes"] = invalid;
        assert!(
            read(&data)
                .connections
                .values()
                .all(|controls| !controls.contains_key(Field::Mode.label()))
        );
    }
}

#[test]
fn keyboard_timings_import_only_the_models_own_mode_and_transport_rate() {
    for (model, key) in [
        (619, "keySwitchMode"),
        (620, "keySwitchMode"),
        (716, "debounceMode"),
        (724, "debounceMode"),
        (727, "debounceMode"),
    ] {
        for mode in [0, 1, 2] {
            let data = json!({(key):mode, "pollingRate":500, "pollingRateWireless":1000});
            let settings = Settings::read(&PRODUCTS[&model], &data);
            for p in PRODUCTS.values().filter(|p| p.model == model) {
                if p.variant == "BLE" {
                    assert!(!settings.connections.contains_key(&p.pid));
                    continue;
                }
                let values = &settings.connections[&p.pid];
                assert_eq!(
                    values["Polling"],
                    Setting::Polling(if p.variant == "Receiver" { 1000 } else { 500 })
                );
                assert_eq!(
                    values.get(Control::SwitchOptimization.label()).copied(),
                    (mode < 2).then_some(Setting::SwitchOptimization(mode == 1))
                );
            }
        }
    }
}

#[test]
fn software_stages_survive_import_without_inventing_a_hardware_table() {
    let mut example = example();
    example["dpiStages"]["stages"] = json!([{"x":800,"y":800},{"x":1600,"y":1600}]);
    let mut count = 0;
    for (&pid, p) in PRODUCTS
        .iter()
        .filter(|(id, _)| crate::catalog::local_stages(**id))
    {
        let settings = Settings::read(p, &example);
        let mut set = Profiles::default();
        assert!(settings.merge(&mut set, "Desktop", Layers::default()).1);
        assert_eq!(
            set.settings["Desktop"][&pid]["DPI"],
            Setting::Dpi(1600, 1600)
        );
        assert!(!set.settings["Desktop"][&pid].contains_key("DPI stages"));
        let opts = &set.stage_options["Desktop"][&pid];
        assert_eq!(opts.local, [[800; 2], [1600; 2]]);
        assert_eq!(opts.active, 1);
        assert!(
            !Settings::read(p, &example)
                .merge(&mut set, "Desktop", Layers::default())
                .1
        );
        count += 1;
    }
    assert_eq!(count, 10);
}

#[test]
fn desktop_pairs_import_old_and_new_lists_without_substitution() {
    use crate::game_keys::{Pairs, field};
    let p = &PRODUCTS[&599];
    let read = |list| Settings::read(p, &json!({"snapTap":{"isEnabled":true,"keyList":list}}));
    let toggle = preference_key("Customize", "Snap Tap", "Enabled");
    let key = field("Customize");
    let first = json!({"id":1,"key1":"KEY_W","key2":"KEY_S"});
    let second = json!({"id":2,"key1":"KEY_UP_ARROW","key2":"KEY_DOWN_ARROW","mode":"LAST_INPUT"});
    assert_eq!(
        read(first.clone()).local[&key],
        Preference::KeyPairs(Pairs(vec![[26, 22]]))
    );
    let imported = read(json!([first, second]));
    assert_eq!(
        imported.local[&key],
        Preference::KeyPairs(Pairs(vec![[26, 22], [82, 81]]))
    );
    assert_eq!(imported.local[&toggle], Preference::Toggle(true));
    for invalid in [
        json!([first, first]),
        json!({"key1":"KEY_E","key2":"KEY_F","mode":"PRIO_LEFT"}),
        json!([]),
        json!({"key1":"KEY_W","key2":"KEY_ESC"}),
    ] {
        let ignored = read(invalid);
        assert_eq!(ignored.local[&key], Preference::KeyPairs(Pairs(vec![])));
        assert_eq!(ignored.local[&toggle], Preference::Toggle(false));
        assert!(ignored.skipped > 0);
    }
}

#[test]
fn imports_mic_frequency_objects_in_any_order_and_modern_inactive_presets() {
    let bands = [31, 63, 125, 250, 500, 1000, 2000, 4000, 8000, 16000]
        .into_iter()
        .rev()
        .enumerate()
        .map(|(n, hz)| json!({"frequency":hz,"decibel":n as i32-4}))
        .collect::<Vec<_>>();
    let src = json!({"micEqualizer":{"mode":"broadcast","currentBands":bands},
        "renderEQData":{"selectedPresetId":"movie","presets":[
            {"id":"movie","current":[1,1,1,1,1,1,1,1,1,1]},
            {"id":"game","current":[2,2,2,2,2,2,2,2,2,2]}]}});
    let result = Settings::read(&PRODUCTS[&1398], &src);
    assert_eq!(result.skipped, 0);
    assert_eq!(
        result.local[&preference_key("Mic", "Mic Equalizer", "31Hz")],
        Preference::Number(5)
    );
    let mut eq = crate::equalizer::Editor::open("Sound", &panels::for_tab(1398, "Sound")[0], |k| {
        result.local.get(k)
    })
    .unwrap();
    assert_eq!(eq.title(), "Movie");
    assert_eq!(eq.gains(), [1; 10]);
    assert!(eq.select("standard", "Game"));
    assert_eq!(eq.gains(), [2; 10]);
}

#[test]
fn power_timers_transfer_on_both_keyboard_links_and_preserve_legacy_minutes() {
    let s = Settings::read(
        &PRODUCTS[&0x2d5],
        &json!({"dimLighting":{"isEnabled":true,"value":3},"powerSaving":{"isEnabled":false,"value":10}}),
    );
    for pid in [0x2d5, 0x2d7] {
        let values = &s.connections[&pid];
        assert_eq!(values["Dim lighting when idle"], Setting::Toggle(true));
        assert_eq!(values["Dim after"], Setting::Sleep(180));
        assert_eq!(values["Enter sleep mode when idle"], Setting::Toggle(false));
        assert_eq!(values["Sleep after"], Setting::Sleep(600));
    }
    let s = Settings::read(
        &PRODUCTS[&0x75],
        &json!({"dimLighting":{"isEnabled":true,"value":2},"powerSavingValue":9}),
    );
    assert_eq!(s.connections[&0x75]["Sleep after"], Setting::Sleep(540));
    let invalid = Settings::read(
        &PRODUCTS[&0x2b3],
        &json!({"dimLighting":{"isEnabled":false,"value":4},"powerSaving":{"value":72}}),
    );
    assert_eq!(invalid.skipped, 2);
    assert_eq!(invalid.connections[&0x2b3].len(), 1);
}

#[test]
fn prompts_are_distinct_from_microphone_enablement_and_sidetone() {
    let s = Settings::read(
        &PRODUCTS[&0x5b3],
        &json!({"configurableVoicePrompt":{"micMute":true,"volume":11},"micVolume":{"isEnabled":false}}),
    );
    for pid in [0x5b2, 0x5b3] {
        assert_eq!(
            s.connections[&pid]["Mic Mute / Unmute"],
            Setting::Toggle(true)
        );
        assert_eq!(
            s.connections[&pid]["Prompt Volume"],
            Setting::MonitorLevel(11)
        );
    }
    let s = Settings::read(
        &PRODUCTS[&0xa64],
        &json!({"audioVoicePromptControl":{"isEnabled":false}}),
    );
    assert_eq!(
        s.connections[&0xa64]["Voice prompts"],
        Setting::Toggle(false)
    );
}

#[test]
fn cancellation_import_keeps_ambient_level_and_legacy_strength() {
    use crate::catalog::noise::GROUP;
    let j = json!({"noiseCancellation":{"isEnabled":true,"status":255,"level":7}});
    let s = Settings::read(&PRODUCTS[&0x576], &j);
    for pid in [0x576, 0x577] {
        assert_eq!(
            s.connections[&pid][GROUP],
            Setting::Cancellation {
                state: 80,
                level: 7
            }
        );
    }
    let s = Settings::read(
        &PRODUCTS[&0x539],
        &json!({"noiseCancellation":{"isEnabled":true,"status":10,"level":4}}),
    );
    assert_eq!(
        s.connections[&0x539][GROUP],
        Setting::Cancellation { state: 1, level: 4 }
    );
}

#[test]
fn monitor_slider_import_uses_only_the_intended_microphone_scale() {
    let j = json!({"micSideTone":{"isEnabled":true,"value":50}});
    for pid in [0x539, 0x574, 0x587] {
        let s = Settings::read(&PRODUCTS[&pid], &j);
        assert_eq!(
            s.connections[&pid]["Sidetone level"],
            Setting::MonitorLevel(7)
        );
    }
    let s = Settings::read(&PRODUCTS[&0x576], &json!({"micSideTone":{"value":9}}));
    assert_eq!(
        s.connections[&0x576]["Sidetone level"],
        Setting::MonitorLevel(9)
    );
}

#[test]
fn listening_import_projects_to_valid_interfaces_and_skips_input_sources() {
    use crate::catalog::listening::{Field, Mode};
    let d = json!({"ultraLowLatencyMode":"smartSwitcher","hyperSpeedMode":1,"simultaneousAudioOutput":{"mode":2},
        "audioGestureControl":{"isEnabled":false},"audioAutoPauseControl":{"isEnabled":true},"inputSource":3});
    for p in PRODUCTS.values().filter(|p| {
        p.controls
            .iter()
            .any(|c| matches!(c, Control::Listening(_)))
    }) {
        let s = Settings::read(p, &d);
        for c in &p.controls {
            let Control::Listening(f) = c else { continue };
            let actual = s
                .connections
                .get(&p.pid)
                .and_then(|r| r.get(c.label()))
                .copied();
            let expected = match f {
                Field::Gestures => Some(Setting::Toggle(false)),
                Field::AutoPause => Some(Setting::Toggle(true)),
                Field::Latency => Some(Setting::AudioMode(Mode::Smart)),
                Field::Call => Some(Setting::AudioMode(Mode::Mute)),
                Field::Source
                | Field::NommoSource
                | Field::BluetoothSwitch
                | Field::Normalize
                | Field::Spatial
                | Field::Output => None,
            };
            assert_eq!(actual, expected, "{:x} {f:?}", p.pid);
        }
    }
}

#[test]
fn system_logo_import_does_not_mix_power_banks_or_import_charge_policy() {
    use crate::catalog::system::{HEALTH, Logo};
    for (both, effect) in [(true, Logo::Off), (false, Logo::Breathing)] {
        let d = json!({"brightness":{"isTwoMode":both},
                     "logoLighting":{"plugged":{"effectId":2},"battery":{"effectId":1},"twoMode":{"effectId":0}},
                     "batteryOptimizer":{"isEnabled":true,"value":55,"batteryChargingOverrideEnabled":true}});
        let result = Settings::read(&PRODUCTS[&0x2c7], &d);
        assert_eq!(
            result.connections[&0x2c7]["Logo Effect"],
            Setting::Logo(effect)
        );
        assert!(!result.connections[&0x2c7].contains_key(HEALTH));
    }
}

#[test]
fn system_lighting_import_keeps_three_sources_and_independent_idle_settings() {
    use crate::catalog::system::{banks, dual_power};
    let d = json!({
        "brightness":{"isTwoMode":false,"plugged":{"isEnabled":true,"value":90},"battery":{"isEnabled":true,"value":35},"twoMode":{"isEnabled":false,"value":70}},
        "switchOffLighting":{"isTwoMode":true,"twoMode":{"isDisplayOn":true},"battery":{"isIdleEnabled":true,"idleMinutes":7,"isLowBatteryPercent":true,"lowBatteryPercent":17}},
        "vcLighting":{"battery":{"isEnabled":true,"isEnabledOnSleep":true,"isSleepDurationEnabled":true,"enabledOnSleepDuration":19}}
    });
    let mut tested = 0;
    for p in PRODUCTS.values().filter(|p| dual_power(p.pid)) {
        let settings = Settings::read(p, &d);
        let Preference::SystemLighting(b) = &settings.local[&banks::key()] else {
            panic!()
        };
        b.validate(p.pid).unwrap();
        assert!(b.off_linked && !b.linked && b.shared.off.display);
        assert_eq!(b.battery.off.low, Some(17));
        assert_eq!(b.battery.off.idle, Some(7));
        assert_eq!(b.battery.lights.keyboard.unwrap().level, 35);
        assert!(!b.shared.lights.keyboard.unwrap().enabled);
        assert_eq!(
            settings.connections[&p.pid]["Keyboard brightness"],
            Setting::Brightness(230)
        );
        assert_eq!(
            b.battery.lights.sleep.map(|s| s.minutes),
            (p.pid == 0x2c7).then_some(19)
        );
        tested += 1;
    }
    assert_eq!(tested, 41);
}

#[test]
fn cooling_import_requires_a_supported_custom_cpu_and_gpu_pair() {
    use crate::catalog::system::cooling::profile;
    for (pid, cpu, gpu, expected) in [
        (0x02b7, 3, 2, Some([3, 2])),
        (0x029f, 3, 0, Some([3, 0])),
        (0x02b7, 4, 2, None),
        (0x02b7, 1, 3, None),
        (0x02c6, 3, 1, None),
        (0x02c5, 2, 2, None),
        (0x02c6, 2, 2, None),
        (0x02e0, 2, 2, None),
        (0x02c5, 2, 1, Some([2, 1])),
        (0x02c6, 1, 2, Some([1, 2])),
        (0x02e0, 1, 1, Some([1, 1])),
        (0x02c7, 2, 2, Some([2, 2])),
        (0x0234, 1, 2, Some([1, 2])),
        (0x0245, 0, 1, Some([0, 1])),
        (0x024c, 2, 2, Some([2, 2])),
        (0x0245, 3, 1, None),
        (0x02c7, 3, 3, Some([3, 3])),
        (0x02e1, 1, 3, Some([1, 3])),
        (0x02e1, 3, 4, None),
    ] {
        let data = json!({"performance":{"plugged":{"mode":"custom",
            "custom":{"cpu":cpu,"gpu":gpu}}}});
        let settings = Settings::read(&PRODUCTS[&pid], &data);
        let Preference::Cooling(plan) = &settings.local[&profile::key()] else {
            panic!("Missing cooling plan for {pid:04X}")
        };
        plan.validate(pid).unwrap();
        assert_eq!(plan.plugged.tuning().levels, expected, "{pid:04X}");
        assert_eq!(settings.skipped, usize::from(expected.is_none()));
    }
}

#[test]
fn cooling_import_never_maps_external_override_or_component_controls_to_a_preset() {
    use crate::catalog::system::cooling::profile;
    let data = json!({"performance":{"plugged":{"mode":"custom",
        "custom":{"cpu":4,"gpu":2,"cpuPowerLimit":60,
            "cpuVoltageOptimizer":-5,"isCpuOptimizeEnabled":true,
            "nvidiaGpuOc":true,"maxFanSpeedModeEnabled":true}
    }}});
    // Preserve only the independently selected Custom operating mode.
    let mut expected = profile::Plan::default();
    expected.plugged.mode = 4;
    for pid in [
        0x029d, 0x029f, 0x02a0, 0x02b6, 0x02b7, 0x02b8, 0x02c5, 0x02c6, 0x02c7, 0x02e0, 0x02e1,
    ] {
        let settings = Settings::read(&PRODUCTS[&pid], &data);
        let Preference::Cooling(plan) = &settings.local[&profile::key()] else {
            panic!()
        };
        assert_eq!(**plan, expected, "{pid:04X}");
        assert_eq!(settings.skipped, 1);
    }
}

#[test]
fn cooling_import_keeps_both_power_sources_inactive_tunings_and_curves() {
    use crate::catalog::system::cooling::profile;
    let points = json!([{"temperature":50,"cpuFanSpeedValue":2800,"gpuFanSpeedValue":2600},{"temperature":75,"cpuFanSpeedValue":4500,"gpuFanSpeedValue":4300}]);
    let d = json!({"performance":{"plugged":{"mode":"custom","custom":{"active":"smartFanCurve","cpu":1,"gpu":2,"smartFanCurve":{"useBothTemperatures":true,"cpu":points,"gpu":points}},"balanced":{"active":"manual","manualFanSpeed":3900}},"battery":{"mode":"batterySaver"}}});
    let settings = Settings::read(&PRODUCTS[&710], &d);
    let Preference::Cooling(plan) = &settings.local[&profile::key()] else {
        panic!()
    };
    plan.validate(710).unwrap();
    assert_eq!(plan.plugged.mode, 4);
    assert_eq!(plan.battery.mode, 3);
    assert_eq!(plan.plugged.settings[&0].fixed, Some(3900));
    assert_eq!(plan.plugged.tuning().levels, Some([1, 2]));
    let curve = plan.plugged.tuning().curve.unwrap();
    assert_eq!(curve.source, profile::Sensor::Both);
    assert_eq!(curve.gpu[1].gpu, 4300);
}

#[test]
fn watermark_import_preserves_all_six_positions_when_visibility_is_off() {
    let pid = 0xe08;
    for (n, (position, label)) in [
        ("right-bottom", "Bottom Right"),
        ("left-top", "Top Left"),
        ("right-top", "Top Right"),
        ("left-bottom", "Bottom Left"),
        ("center-top", "Top Center"),
        ("center-bottom", "Bottom Center"),
    ]
    .into_iter()
    .enumerate()
    {
        let imported = Settings::read(
            &PRODUCTS[&pid],
            &json!({"camera":{"watermark":{"isEnabled":false,"position":position}}}),
        );
        assert_eq!(
            imported.local[&preference_key("Image", "Image", "Watermark Position")],
            Preference::Choice(label.to_owned())
        );
        if cfg!(any(windows, target_os = "linux")) {
            for (k, v) in [("Watermark", 0), ("Watermark Position", n as i32)] {
                assert!(
                    matches!(imported.connections[&pid].get(k),Some(Setting::Optics(d)) if d.value==v),
                    "{k} {position}"
                );
            }
        }
    }
}
#[test]
fn old_camera_manual_focus_imports_one_combined_value() {
    for pid in [0xe03, 0xe05, 0xe06] {
        for camera in [
            json!({"cameraMode":"manual","cameraValue":68}),
            json!({"autoFocus":{"isEnabled":false,"manualFocus":68}}),
        ] {
            let imported = Settings::read(&PRODUCTS[&pid], &json!({"camera":camera}));
            let key = |k| preference_key("Customize", "Camera", k);
            assert_eq!(
                imported.local[&key("Auto Focus")],
                Preference::Toggle(false)
            );
            assert_eq!(imported.local[&key("Manual Focus")], Preference::Number(68));
            #[cfg(any(windows, target_os = "linux"))]
            assert!(
                matches!(imported.connections[&pid].get("Focus"),Some(Setting::Optics(d)) if d.auto==Some(false) && d.value==68)
            );
        }
    }
}
#[test]
fn v2_pro_shutter_guard_imports_an_exposure_limit_only() {
    let key = preference_key("Camera", "Camera", "Shutter Guard");
    for (mode, enabled) in [("normal", false), ("bright", true)] {
        let data =
            json!({"camera":{"autoExposure":{"isEnabled":false,"shutterLimitControl":mode}}});
        for pid in [0xe08, 0xe0a, 0xe0b, 0xe0c] {
            let imported = Settings::read(&PRODUCTS[&pid], &data);
            if pid == 0xe0a {
                assert_eq!(imported.local[&key], Preference::Toggle(enabled));
                #[cfg(any(windows, target_os = "linux"))]
                assert!(
                    matches!(imported.connections[&pid].get("Auto exposure limit"), Some(Setting::Optics(d)) if d.value == i32::from(enabled))
                );
            } else {
                assert!(!imported.local.contains_key(&key));
            }
        }
    }
    for value in [json!(1), json!(true), json!("manual"), json!(null)] {
        let imported = Settings::read(
            &PRODUCTS[&0xe0a],
            &json!({"camera":{"autoExposure":{"shutterLimitControl":value}}}),
        );
        assert!(!imported.local.contains_key(&key));
        assert!(imported.skipped > 0);
    }
}

#[test]
fn camera_presets_and_processing_survive_reordered_source_rows() {
    use crate::catalog::camera::{Framing, Views};
    let data = json!({"camera":{"viewPresets":{"viewMode":2,"data":[
        {"mode":5,"pan":2,"tilt":-1,"zoom":"1.30"},
        {"mode":2,"pan":4,"tilt":1,"zoom":2.4},
        {"mode":1,"pan":5,"tilt":-1,"zoom":2.2},
        {"mode":3,"pan":50,"tilt":1,"zoom":2.4}
    ]},"autoFocus":{"tracking":1,"lightingType":1},"autoExposure":{"metering":5,"compensation":-0.4},"antiFlicker":1,"hdr":{"mode":1,"isEnabled":true},"mirrorVideo":true}});
    let pid = 0xe08;
    let imported = Settings::read(&PRODUCTS[&pid], &data);
    let bank = Views::get(pid, Some(&imported.local));
    let base = Framing::draft(pid).unwrap();
    assert_eq!(bank.active(base).unwrap().axes[0].value, 240);
    assert_eq!(bank.recall(base, 5).unwrap().axes[0].value, 130);
    assert_eq!(bank.recall(base, 3).unwrap().axes[0].value, 100);
    assert!(imported.skipped > 0);
    #[cfg(any(windows, target_os = "linux"))]
    for (key, n) in [
        ("Zoom", 240),
        ("Pan", 4),
        ("Tilt", 1),
        ("Metering", 2),
        ("Tracking", 1),
        ("Focus Lighting", 1),
        ("Compensation", -4),
        ("HDR Mode", 1),
        ("HDR", 1),
        ("Mirror Video", 1),
        ("Anti-Flicker", 1),
    ] {
        assert!(
            matches!(imported.connections[&pid].get(key),Some(Setting::Optics(v)) if v.value==n),
            "{key} {:?}",
            imported.connections
        );
    }
}

#[cfg(any(windows, target_os = "linux"))]
#[test]
fn camera_import_separates_fixed_quality_auto_presets_and_view_angles() {
    let data = json!({"camera":{"autoFocus":{"manualFocus":127,"isEnabled":false},"mjpegQuality":{"autoQuality":false,"manualQuality":67,"mode":7}}});
    for pid in [0xe08, 0xe0b] {
        let imported = Settings::read(&PRODUCTS[&pid], &data);
        let get = |id: &str| {
            let Setting::Optics(v) = imported.connections[&pid][id] else {
                unreachable!()
            };
            v
        };
        assert_eq!(get("MJPEG Quality").value, 67);
        assert_eq!((get("Focus").value, get("Focus").auto), (127, Some(false)));
        let mut auto = data.clone();
        auto["camera"]["mjpegQuality"]["autoQuality"] = json!(true);
        let imported = Settings::read(&PRODUCTS[&pid], &auto);
        assert!(
            matches!(imported.connections[&pid]["MJPEG Quality"],Setting::Optics(v) if v.value==7)
        );
    }
    let imported = Settings::read(
        &PRODUCTS[&0xe05],
        &json!({"camera":{"cameraMode":"manual","cameraValue":450,"fieldOfViewActive":2}}),
    );
    assert!(
        matches!(imported.connections[&0xe05]["Field of View"],Setting::Optics(v) if v.value==2)
    );
    assert!(
        matches!(imported.connections[&0xe05]["Focus"],Setting::Optics(v) if v.value==450 && v.auto==Some(false))
    );
}

#[test]
fn soma_regions_follow_their_ids_and_skip_conflicting_or_out_of_range_entries() {
    let data = json!({"audioHapticIntensity":{"regions":[
        {"id":126,"isEnabled":false,"percentage":75},
        {"id":226,"isEnabled":true,"percentage":47},
        {"id":340,"isEnabled":true,"percentage":110},
        {"id":325,"isEnabled":false},
        {"id":325,"isEnabled":true,"percentage":50}
    ]}});
    for pid in [0xf66, 0xf6d] {
        let imported = Settings::read(&PRODUCTS[&pid], &data);
        let values = &imported.connections[&pid];
        assert_eq!(values["Left leg intensity"], Setting::Monitor(47));
        assert_eq!(values["Right leg intensity"], Setting::Monitor(0));
        assert!(!values.contains_key("Upper back intensity"));
        assert!(!values.contains_key("Lower back intensity"));
        assert_eq!(imported.skipped, 2);
    }
    assert!(
        Settings::read(&PRODUCTS[&0xf64], &data)
            .connections
            .is_empty()
    );
}

#[test]
fn haptics_import_is_bound_to_the_actual_controller() {
    use crate::catalog::vibration::Profile;
    let data = json!({
        "hapticIntensity":{"isEnabled":true,"value":3},
        "audioHapticIntensity":{"isEnabled":false,"value":5},
        "audioToHaptics":{"profileID":4,"band":{"min":20,"max":153,"gain":67}}
    });
    let read = |pid| Settings::read(&PRODUCTS[&pid], &data);
    let key = "Haptic Intensity";
    let group = "Audio-to-Haptics Profile";
    assert_eq!(
        read(0x533).connections[&0x533][key],
        Setting::Haptics {
            enabled: true,
            level: 3
        }
    );
    let pro = read(0x567);
    for pid in [0x567, 0x568] {
        assert_eq!(
            pro.connections[&pid][key],
            Setting::Haptics {
                enabled: false,
                level: 0
            }
        );
        assert_eq!(
            pro.connections[&pid][group],
            Setting::HapticProfile(Profile::Custom {
                upper: 153,
                gain: 67
            })
        );
    }
    assert_eq!(
        read(0x59f).connections[&0x59f][group],
        Setting::HapticProfile(Profile::StoredCustom)
    );
}

#[test]
fn basic_and_advanced_cycling_preserve_the_entire_active_table() {
    for pid in [0xc7, 0xd0] {
        for enable in [false, true] {
            let data = json!({"dpi":{"x":950,"y":950},"dpiStages":{"enable":enable,"count":3,"active":2,"stages":[{"x":400,"y":400},{"x":1700,"y":1700},{"x":6400,"y":6400}]}});
            let s = Settings::read(&PRODUCTS[&pid], &data);
            assert_eq!(
                s.local.get(&preference_key(
                    "Performance",
                    "Sensitivity",
                    "Sensitivity Stages"
                )),
                Some(&Preference::Toggle(enable)),
                "{pid:04X}: enable={enable}"
            );
            assert!(
                !s.local
                    .contains_key(&preference_key("Performance", "Sensitivity", "Mode"))
            );
            for route in [pid, pid + 1] {
                assert_eq!(s.connections[&route]["DPI"], Setting::Dpi(1700, 1700));
                assert_eq!(
                    s.connections[&route]["DPI stages"],
                    Setting::Stages {
                        active: 2,
                        count: 3,
                        dpi: [[400; 2], [1700; 2], [6400; 2], [0; 2], [0; 2]]
                    }
                );
                assert!(s.axes.get(&route).is_none_or(|o| o.disabled.is_empty()));
            }
        }
    }
}

#[test]
fn gaming_sleep_import_uses_only_the_boards_own_fn_chord() {
    use crate::product::preference_key;
    for pid in [
        0x0257, 0x02d1, 0x02e3, 0x02e4, 0x02f4, 0x02d0, 0x02cc, 0x02f0,
    ] {
        let label = match pid {
            0x0257 => Some("Disable FN + Z"),
            0x02d1 | 0x02e3 | 0x02e4 | 0x02f4 => Some("Disable FN + U"),
            _ => None,
        };
        for on in [true, false] {
            for data in [
                json!({"gamingMode":{"state":1,"isFnSleepEnabled":on}}),
                json!({"gamingMode":{"state":1,"isFnZDisabled":on,"isFnUDisabled":on}}),
                json!({"gamingMode":{"state":1,"isFnZDisabled":!on,"isFnUDisabled":!on,"isFnSleepEnabled":on}}),
            ] {
                let imported = Settings::read(&PRODUCTS[&pid], &data);
                for name in ["Disable FN + Z", "Disable FN + U"] {
                    let got = ["Gaming mode", "Gaming Mode"]
                        .into_iter()
                        .find_map(|group| {
                            imported
                                .local
                                .get(&preference_key("Customize", group, name))
                        });
                    assert_eq!(
                        got,
                        (Some(name) == label).then_some(&Preference::Toggle(on)),
                        "{pid:04X} · {name}"
                    );
                }
            }
        }
    }
}

#[test]
fn gaming_modes_remain_distinct_on_a_keyboard_laptop_and_local_profile() {
    use crate::catalog::{Value as V, gaming};
    for pid in [515, 710, 689] {
        let p = &PRODUCTS[&pid];
        for (state, enable_in_game, want) in [
            (0, true, V::Toggle(false)),
            (1, false, V::Toggle(true)),
            (1, true, V::GameOnly),
            (2, true, V::GameOnly),
        ] {
            let data = json!({"gamingMode":{"state":state,"enableInGame":enable_in_game}});
            let settings = Settings::read(p, &data);
            assert_eq!(
                gaming::local(&settings.local),
                Some(want),
                "{pid} {state} {enable_in_game}"
            );
            if let Some(c) = gaming::control(p) {
                let key = crate::catalog::saved::setting_key(c);
                assert!(
                    p.profile_values(&settings.local)
                        .any(|(name, v)| name == key && v == want)
                );
            }
        }
    }
}

#[test]
fn cosplay_effect_and_main_lighting_use_separate_banks() {
    use crate::catalog::{
        presets::{Palette, Preset},
        sound,
    };
    let key = Control::Sound(sound::Setting::Cosplay).label();
    let mut d = json!({"cosplayEffects":{"selectedEffectId":2,"selectedEffectSetting":{"color1":"#123456","color2":"#998877"}},"quickEffects":{"selectedEffectId":1,"selectedEffectSetting":{"color1":"#010203"}}});
    for pid in [0x521, 0x554, 0x5b6] {
        let s = Settings::read(&PRODUCTS[&pid], &d);
        assert_eq!(
            s.connections.get(&pid).and_then(|e| e.get(key)),
            Some(&Setting::Preset(Preset::Breathing(Palette::Pair(
                [18, 52, 86],
                [153, 136, 119]
            )))),
            "{pid:x}"
        );
    }
    d["cosplayEffects"]["selectedEffectSetting"]["color2"] = json!("bad-color");
    let s = Settings::read(&PRODUCTS[&0x521], &d);
    assert!(!s.connections.values().any(|row| row.contains_key(key)));
    d["cosplayEffects"]["selectedEffectId"] = json!(3);
    let s = Settings::read(&PRODUCTS[&0x5a4], &d);
    assert!(!s.connections.values().any(|row| row.contains_key(key)));
}
