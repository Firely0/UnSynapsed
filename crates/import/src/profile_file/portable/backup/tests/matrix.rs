//! Exercise the shipping control registry without device discovery or IO.
use super::*;
use crate::{
    catalog::{
        Control, gaming, polling,
        presets::{LINK_PORTS, port_key},
        scenes::adaptive,
        sensitivity, strips,
    },
    equalizer::Editor,
    game_keys,
};
use unsynapsed_engine::studio::quick;

fn round_trip(lib: &Library) -> Result<Library> {
    let export = prepare(lib.clone(), BTreeMap::new(), BTreeMap::new())?;
    let restored = archive::decode(&export.bytes)?
        .stage(&Names::default())?
        .library;
    for (model, set) in &lib.products {
        let Some(out) = restored.products.get(model) else {
            panic!("missing model {model:04X}")
        };
        for (name, fields) in &set.preferences {
            for (key, value) in fields {
                assert_eq!(
                    out.preferences.get(name).and_then(|v| v.get(key)),
                    Some(value),
                    "{model:04X} {name} {key:?}"
                );
            }
        }
        assert!(out == set, "{model:04X} profile changed");
    }
    assert_eq!(export.report.omitted, Omissions::default());
    assert_eq!(&restored, lib);
    Ok(restored)
}

#[test]
fn catalog_layers_settings_and_registered_fields_keep_their_stable_keys() -> Result<()> {
    let mut lib = Library::default();
    let (mut routes, mut fields, mut buttons, mut rates) = (0, 0, 0, 0);
    for p in PRODUCTS.values().filter(|p| !p.dedicated()) {
        routes += 1;
        let set = lib.products.entry(p.model).or_default();
        for &c in p.controls.iter().filter(|c| !c.read_only()) {
            let key = saved::setting_key(c);
            if let Some(v) = saved::starting_value(p.pid, c)
                && saved::accepts(p.pid, &key, v)
            {
                set.settings
                    .entry("Default".into())
                    .or_default()
                    .entry(p.pid)
                    .or_default()
                    .insert(key, v);
            }
            if p.switching()
                && c.switchable_polling(p.pid)
                && let Some(&hz) = c.rates_for(p.pid).last()
            {
                set.preferences
                    .entry("Default".into())
                    .or_default()
                    .insert(polling::preference(p.pid), Preference::Number(hz.into()));
                if p.family == "Mouse" {
                    set.preferences.get_mut("Default").unwrap().insert(
                        polling::imported_switch(),
                        Preference::Toggle(p.pid.is_multiple_of(2)),
                    );
                }
                rates += 1;
            }
        }
        if policy::product(p.model).is_none_or(|main| main.pid != p.pid) {
            continue;
        }
        for (tab, panel) in crate::panels::registered(p.model) {
            for f in &panel.fields {
                let v = match f.kind.as_str() {
                    "toggle" => Preference::Toggle(true),
                    "choice" if !f.options.is_empty() => Preference::Choice(f.options[0].clone()),
                    "range" => Preference::Number(f.max),
                    _ => continue,
                };
                let key = preference_key(tab, &panel.title, &f.label);
                if (p.model == NAGA_V2 && key == crate::wheel::option("Browser Detection"))
                    || matches!(
                        panel.title.as_str(),
                        "Seamless Auto-Pairing" | "Battery Health Optimizer"
                    )
                {
                    continue; // Private app detection and device-wide settings are tested separately.
                }
                set.preferences
                    .entry("Default".into())
                    .or_default()
                    .insert(key, v);
                fields += 1;
            }
        }
        let layers = set.entries.get_mut("Default").unwrap();
        for b in &p.layout().buttons {
            for shift in [false, true] {
                if b.layer_editable(p, shift)
                    && let Some(a) = crate::product::defaults::assignment(p, &b.id, shift)
                {
                    layers[usize::from(shift)].insert(b.id.clone(), a);
                    buttons += 1;
                }
            }
        }
    }
    assert!(
        routes > 600 && lib.products.len() > 500 && fields > 5000 && buttons > 25000 && rates > 150
    );
    round_trip(&lib)?;
    Ok(())
}

#[test]
fn hue_level_and_disabled_state_round_trip_without_an_area_or_output() -> Result<()> {
    use crate::product::hue::{Brightness, MODEL, levels};
    let mut lib = Library::default();
    let level = Brightness {
        enabled: false,
        value: 68,
    };
    level.save(
        lib.products
            .entry(MODEL)
            .or_default()
            .preferences
            .entry("Default".into())
            .or_default(),
    );
    let restored = round_trip(&lib)?;
    let set = &restored.products[&MODEL];
    assert_eq!(levels(Some(set)).collect::<Vec<_>>(), [("Default", level)]);
    assert!(set.settings.is_empty() && set.onboard.is_empty());
    Ok(())
}

#[test]
fn emote_reference_pairs_survive_without_creating_an_audio_adapter_profile() -> Result<()> {
    use crate::catalog::{
        emote::{
            PID,
            reference::{AUDIO, Level, levels},
        },
        levels::Flow,
    };
    let mut lib = Library::default();
    let prefs = lib
        .products
        .entry(PID)
        .or_default()
        .preferences
        .entry("Default".into())
        .or_default();
    let mic = Level {
        enabled: false,
        percent: 81,
    };
    let speakers = Level {
        enabled: true,
        percent: 31,
    };
    mic.save(prefs, Flow::Capture);
    speakers.save(prefs, Flow::Playback);
    let restored = round_trip(&lib)?;
    let set = &restored.products[&PID];
    assert_eq!(
        levels(Some(set)).collect::<Vec<_>>(),
        [
            ("Default", Flow::Capture, mic),
            ("Default", Flow::Playback, speakers),
        ]
    );
    assert!(set.settings.is_empty() && !restored.products.contains_key(&AUDIO));
    Ok(())
}

#[test]
fn software_snap_tap_keeps_its_enable_switch_and_both_gaming_restrictions() -> Result<()> {
    let mut lib = Library::default();
    let mut snap = vec![];
    let mut gaming = vec![];
    for p in PRODUCTS.values().filter(|p| !p.dedicated()) {
        let mut prefs = Preferences::default();
        if let Some(tab) = game_keys::section(p) {
            prefs.insert(
                game_keys::field(tab),
                Preference::KeyPairs(game_keys::Pairs(vec![[4, 7]])),
            );
            prefs.insert(
                preference_key(tab, game_keys::PANEL, "Enabled"),
                Preference::Toggle(true),
            );
            prefs.insert(game_keys::gaming_only_field(), Preference::Toggle(true));
            snap.push(p);
        }
        if gaming::software(p) {
            for field in [
                "Enabled",
                gaming::ONLY,
                gaming::FULLSCREEN,
                "Disable Windows Key",
            ] {
                prefs.insert(
                    preference_key("Customize", gaming::TITLE, field),
                    Preference::Toggle(field != "Disable Windows Key"),
                );
            }
            gaming.push(p);
        }
        if !prefs.is_empty() {
            lib.products
                .entry(p.model)
                .or_default()
                .preferences
                .entry("Default".into())
                .or_default()
                .extend(prefs);
        }
    }
    assert!(snap.len() >= 145 && gaming.len() >= 82);
    let lib = round_trip(&lib)?;
    for p in snap {
        let prefs = &lib.products[&p.model].preferences["Default"];
        assert_eq!(
            game_keys::active_pairs(p, prefs),
            Some(game_keys::Pairs(vec![[4, 7]]))
        );
        assert!(game_keys::gaming_only(prefs));
    }
    for p in gaming {
        assert_eq!(
            gaming::local(&lib.products[&p.model].preferences["Default"]),
            Some(Value::FullscreenOnly)
        );
    }
    Ok(())
}

#[test]
fn software_lighting_timing_and_meter_preferences_survive_backup() -> Result<()> {
    let mut library = Library::default();
    let prefs = library
        .products
        .entry(0x28d)
        .or_default()
        .preferences
        .entry("Default".into())
        .or_default();
    for (label, value) in [
        ("Quick Effect", Preference::Choice("Fire".into())),
        (quick::FIRE_SPEED_KEY, Preference::Number(1)),
        (quick::ARGB_FPS_KEY, Preference::Number(20)),
        ("Color boost", Preference::Number(800)),
    ] {
        prefs.insert(preference_key("Lighting", "Effects", label), value);
    }
    let port = library
        .products
        .entry(strips::USB)
        .or_default()
        .preferences
        .entry("Default".into())
        .or_default();
    port.insert(port_key(None, quick::ARGB_FPS_KEY), Preference::Number(45));
    port.insert(port_key(Some(26), "Color boost"), Preference::Number(800));
    port.insert(port_key(None, "Color boost"), Preference::Number(133));
    round_trip(&library)?;
    Ok(())
}

#[test]
fn audio_meter_boost_survives_portable_presets_and_timelines() -> Result<()> {
    let mut light = Light {
        effect: 10,
        ..Default::default()
    };
    light.playback.set_audio_gain(800);
    let mut timeline = Timeline::default();
    timeline.layers[0].change(unsynapsed_engine::studio::Kind::Audio);
    timeline.layers[0].motion.set_audio_gain(475);
    let export = prepare(
        Library::default(),
        [("Quiet".into(), light)].into(),
        [("Meter".into(), timeline.clone())].into(),
    )?;
    let restored = archive::decode(&export.bytes)?.stage(&Names::default())?;
    assert_eq!(restored.scenes["Quiet"], light);
    assert_eq!(restored.studio["Meter"], timeline);
    Ok(())
}

#[test]
fn supplemental_lighting_and_sensor_rules_follow_their_connection() -> Result<()> {
    let mut lib = Library::default();
    let mut routes = vec![];
    let mut sensors = BTreeSet::new();
    let off = |label| preference_key("Lighting", "Switch Off Lighting", label);
    let dim = |label| preference_key("Lighting", "Smart Dimming", label);
    for p in PRODUCTS.values().filter(|p| !p.dedicated()) {
        let mut prefs = Preferences::default();
        if adaptive::power_rule(p.pid) {
            prefs.insert(off("Sleep or Shutdown"), Preference::Toggle(true));
        }
        if p.pid == 0x0f59
            || adaptive::playback_only(p.pid)
            || adaptive::companion_switch(p.model).is_some()
        {
            prefs.insert(adaptive::display_key(p.pid), Preference::Toggle(true));
        }
        if p.pid == 0x0f19 {
            prefs.insert(off("Idle"), Preference::Toggle(true));
            prefs.insert(off("Idle Timeout"), Preference::Number(2));
        }
        if adaptive::idle_fallback(p.pid) {
            prefs.insert(off("Idle"), Preference::Toggle(true));
            prefs.insert(off("Idle Timeout"), Preference::Number(12));
        }
        if adaptive::unofficial_dimming(p.pid) {
            prefs.insert(dim("Enabled"), Preference::Toggle(true));
            prefs.insert(dim("Dimming"), Preference::Choice("50%".into()));
        }
        if !prefs.is_empty() {
            routes.push(p);
        }
        if let Some(s) = sensitivity::Sensor::new(p.pid)
            && s.accepts(sensitivity::Action::OnTheFly)
            && let Some(f) = crate::panels::sensitivity(s.model)
            && sensitivity::wheel_choices(f).any(|n| n == 500)
        {
            sensors.insert(p.model);
            prefs.insert(sensitivity::FLY_ENABLED.into(), Preference::Toggle(false));
            prefs.insert(sensitivity::FLY_STEP.into(), Preference::Number(500));
        }
        if !prefs.is_empty() {
            lib.products
                .entry(p.model)
                .or_default()
                .preferences
                .entry("Default".into())
                .or_default()
                .extend(prefs);
        }
    }
    assert!(routes.len() >= 190 && sensors.len() >= 76);
    let staged = round_trip(&lib)?;
    for p in routes {
        let options = |x: &Library| {
            adaptive::options(p.pid, &x.products[&p.model].preferences["Default"], true)
        };
        assert_eq!(options(&lib), options(&staged), "{:04x}", p.pid);
    }
    Ok(())
}

#[test]
fn shortcut_choices_can_survive_without_hybrid_hardware_approval() -> Result<()> {
    use gaming::hybrid;
    let mut lib = Library::default();
    let model = 0x02b3;
    let prefs = lib
        .products
        .entry(model)
        .or_default()
        .preferences
        .entry("Default".into())
        .or_default();
    let key = |field| preference_key("Customize", gaming::TITLE, field);
    for field in [
        hybrid::ENABLED,
        hybrid::WIRELESS_ENABLED,
        hybrid::ALT_TAB,
        hybrid::ALT_F4,
    ] {
        prefs.insert(key(field), Preference::Toggle(true));
    }
    let export = prepare(lib, BTreeMap::new(), BTreeMap::new())?;
    assert_eq!(export.report.omitted.settings, 2);
    let staged = archive::decode(&export.bytes)?.stage(&Names::default())?;
    let prefs = &staged.library.products[&model].preferences["Default"];
    assert_eq!(hybrid::shortcuts(prefs), (true, true));
    for id in [model, 0x02b4] {
        assert!(!hybrid::enabled_for(id, prefs));
    }
    Ok(())
}

#[test]
fn locked_gamepad_layers_do_not_gain_macro_bindings() -> Result<()> {
    let mut lib = sample()?;
    let id = 0x0a4c;
    let pad = lib.products.entry(id).or_default();
    let assignment = Assignment {
        binding: local_macro(),
        name: Some("Play".into()),
    };
    pad.entries.get_mut("Default").unwrap()[1].insert("BUTTON_M1".into(), assignment.clone());
    let export = prepare(lib, BTreeMap::new(), BTreeMap::new())?;
    assert_eq!(export.report.omitted.assignments, 1);
    let mut decoded = archive::decode(&export.bytes)?;
    let (_, Item::Controls(item)) = decoded
        .profiles
        .iter_mut()
        .find(|(pid, _)| *pid == id)
        .unwrap()
    else {
        unreachable!()
    };
    assert!(item.buttons[1].is_empty());
    item.buttons[1].insert("BUTTON_M1".into(), assignment);
    assert!(decoded.stage(&Names::default()).is_err());
    Ok(())
}

#[test]
fn every_equalizer_keeps_modified_active_and_inactive_curves() -> Result<()> {
    let mut lib = Library::default();
    let mut editors = 0;
    for product in PRODUCTS
        .values()
        .filter(|p| p.pid == p.model && !p.dedicated())
    {
        for (tab, panel) in crate::panels::registered(product.model) {
            let Some(mut eq) = Editor::open(tab, panel, |_| None) else {
                continue;
            };
            for mode in 0..eq.spec.modes.len() {
                eq.set_mode(mode);
                assert!(eq.set_curve(eq.bands.iter().map(|b| b.max).collect()));
                eq.choose((eq.index() + 1) % eq.group().curves.len());
                assert!(eq.set_curve(eq.bands.iter().map(|b| b.min).collect()));
            }
            lib.products
                .entry(product.model)
                .or_default()
                .preferences
                .entry("Default".into())
                .or_default()
                .extend(eq.preferences());
            editors += 1;
        }
    }
    assert!(editors >= 94);
    round_trip(&lib)?;
    Ok(())
}

#[test]
fn port_overrides_and_ambient_crop_are_kept_together_or_omitted_together() -> Result<()> {
    let mut lib = Library::default();
    for id in [strips::USB, strips::WIRELESS] {
        let prefs = lib
            .products
            .entry(id)
            .or_default()
            .preferences
            .entry("Default".into())
            .or_default();
        prefs.insert(port_key(None, LINK_PORTS), Preference::Toggle(false));
        prefs.insert(
            port_key(None, "Quick Effect"),
            Preference::Choice("Ambient".into()),
        );
        for (label, n) in quick::SIZE_KEYS.into_iter().zip([10, 20, 60, 70]) {
            prefs.insert(port_key(None, label), Preference::Number(n));
        }
        prefs.insert(port_key(None, quick::FPS_KEY), Preference::Number(10));
        prefs.insert(
            port_key(None, quick::MAP_KEY),
            Preference::Toggle(id == strips::USB),
        );
        prefs.insert(
            port_key(Some(26), "Quick Effect"),
            Preference::Choice("Static".into()),
        );
        prefs.insert(port_key(Some(26), "Color"), Preference::Color([11, 12, 13]));
    }
    let restored = round_trip(&lib)?;
    for set in restored.products.values() {
        let prefs = &set.preferences["Default"];
        let (area, rate) = quick::ambient_settings(|k| prefs.get(&port_key(None, k)))?;
        assert_eq!(area.0, [10, 20, 60, 70]);
        assert_eq!(rate.fps(), 10);
    }
    for set in lib.products.values_mut() {
        let prefs = set.preferences.get_mut("Default").unwrap();
        prefs.insert(port_key(None, "Right"), Preference::Number(5));
    }
    let export = prepare(lib, BTreeMap::new(), BTreeMap::new())?;
    assert_eq!(export.report.omitted.settings, 20);
    let staged = archive::decode(&export.bytes)?.stage(&Names::default())?;
    assert!(
        staged
            .library
            .products
            .values()
            .all(|p| p.preferences.is_empty())
    );
    Ok(())
}

#[test]
fn microphone_mixer_and_usb_fields_round_trip_independently() -> Result<()> {
    let mut lib = Library::default();
    let mut physical = 0;
    for pid in [0x529, 0x52d, 0x58c] {
        let p = &PRODUCTS[&pid];
        let set = lib.products.entry(p.model).or_default();
        let local = set.preferences.entry("Default".into()).or_default();
        local.insert(
            preference_key("Mic", "Microphone", "Microphone Volume"),
            Preference::Number(23),
        );
        if pid != 0x529 {
            local.insert(
                preference_key("Mic", "Microphone", "Enabled"),
                Preference::Toggle(false),
            );
        }
        assert!(p.profile_values(local).next().is_none());
        for (control, value) in [
            (Control::MicrophoneVolume, Value::MicrophoneVolume(78)),
            (Control::MicrophoneMute, Value::Toggle(false)),
        ] {
            if p.controls.contains(&control) {
                set.settings
                    .entry("Default".into())
                    .or_default()
                    .entry(pid)
                    .or_default()
                    .insert(saved::setting_key(control), value);
                physical += 1;
            }
        }
    }
    if cfg!(any(
        windows,
        all(target_os = "linux", target_pointer_width = "64")
    )) {
        assert_eq!(physical, 6);
    }
    let incoming = round_trip(&lib)?;
    let outgoing = round_trip(&incoming)?;
    // Simulate a target with no USB feature-unit support. Preserve all
    // system preferences and count each unrepresentable USB value.
    let export = prepare(outgoing, BTreeMap::new(), BTreeMap::new())?;
    let trial =
        archive::decode(&export.bytes)?.stage_on(&Names::default(), |_, _, _| false, &|| false)?;
    assert_eq!(trial.report.omitted.settings, physical);
    for (model, original) in &lib.products {
        let restored = &trial.library.products[model];
        assert_eq!(restored.preferences, original.preferences);
        assert!(
            restored
                .settings
                .values()
                .all(|s| s.values().all(BTreeMap::is_empty))
        );
    }
    Ok(())
}

#[test]
fn platform_specific_options_can_be_skipped_without_losing_other_settings() -> Result<()> {
    let mut lib = sample()?;
    let mut fields = 0;
    for p in PRODUCTS.values() {
        for &c in &p.controls {
            let v = match c {
                Control::Display(_) => saved::starting_value(p.pid, c).unwrap(),
                Control::Camera(f) => f.draft(p.pid).unwrap_or(Value::Camera(100)),
                Control::MicrophoneVolume => Value::MicrophoneVolume(75),
                Control::MicrophoneMute => Value::Toggle(true),
                #[cfg(not(target_os = "macos"))]
                Control::BoardColor(_) => Value::BoardColor([12, 34, 56]),
                _ => continue,
            };
            let key = saved::setting_key(c);
            if saved::accepts(p.pid, &key, v) && saved::platform_setting(p.pid, &key, v) {
                fields += 1;
                lib.products
                    .entry(p.model)
                    .or_default()
                    .settings
                    .entry("Default".into())
                    .or_default()
                    .entry(p.pid)
                    .or_default()
                    .insert(key, v);
            }
        }
    }
    #[cfg(windows)]
    assert!(fields >= 108);
    round_trip(&lib)?;
    let export = prepare(lib, BTreeMap::new(), BTreeMap::new())?;
    let trial =
        archive::decode(&export.bytes)?.stage_on(&Names::default(), |_, _, _| false, &|| false)?;
    assert_eq!(trial.report.omitted.settings, fields);
    assert_eq!(trial.report.included, export.report.included);
    assert_eq!(
        trial.library.products[&KEYBOARD],
        sample()?.products[&KEYBOARD]
    );
    for (id, key, v) in [
        (0x030a, "ARGB 1 static color", Value::Toggle(true)),
        (0x030a, "ARGB 3 static color", Value::BoardColor([0; 3])),
        (0x0529, "Microphone Volume", Value::MicrophoneVolume(101)),
        (0x0503, "Mute microphone", Value::Toggle(true)),
        (0x0e03, "unknown", Value::Camera(75)),
    ] {
        assert!(!saved::platform_setting(id, key, v));
    }
    Ok(())
}

#[test]
fn keypad_direction_and_command_dial_choices_survive_the_transfer() -> Result<()> {
    use crate::catalog::onboard::{inputs, knob};
    let mut source = Library::default();
    for pid in [0x022b, 0x0244, 0x02eb] {
        let set = source.products.entry(pid).or_default();
        let layer = &mut set.entries.get_mut("Default").unwrap()[0];
        // The presence of both assignments cannot identify the chosen mode.
        for key in ["KEY_UP_ARROW", "KEY_UP_LEFT_ARROW"] {
            layer.insert(key.into(), Assignment::default());
        }
        inputs::set_stick_preference(set, true);
        set.copy_active("Other".into(), false);
        inputs::set_stick_preference(set, false);
        set.selected = "Default".into();
    }
    for pid in [0x028d, 0x02c4] {
        let set = source.products.entry(pid).or_default();
        inputs::set_preset(set, Some(knob::model(pid).unwrap().modes[5]));
    }
    round_trip(&source)?;
    Ok(())
}
