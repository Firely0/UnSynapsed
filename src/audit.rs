//! A read-only inventory of compiled capabilities. Never opens a device,
//! touches profiles or interprets an exported catalog as a protocol.
use crate::{
    catalog::{self, Control, PRODUCTS, Product},
    model::ROUTES,
    panels,
    product::LAYOUTS,
    ui::{
        hardware::control_group,
        product_page::settings::{group_name, superseded},
    },
};
use serde_json::{Value, json};

fn connection(p: &Product) -> Value {
    let dedicated = ROUTES.iter().find(|r| r.pid == p.pid);
    let mut local = vec![];
    let mut matched = vec![];
    let mut empty = vec![];
    let fast = p.switching();
    let mut unreachable = vec![];
    let tabs = p.tabs();
    #[cfg(target_os = "linux")]
    let app_audio = crate::ui::product_page::settings::app_audio_routes(p, &tabs);
    #[cfg(not(target_os = "linux"))]
    let app_audio: [&str; 0] = [];
    for tab in &p.layout().tabs {
        let list = panels::for_tab(p.model, tab);
        if !tabs.contains(&tab.as_str()) && !matches!(tab.as_str(), "Help" | "Overview") {
            unreachable.push(tab);
        }
        for panel in list {
            if panel.fields.is_empty() {
                empty.push(format!("{tab} / {}", panel.title));
            }
            if dedicated.is_some() {
                continue;
            }
            for field in &panel.fields {
                let label = format!("{tab} / {} / {}", panel.title, field.label);
                let hw = p.controls.iter().any(|&c| {
                    let g = control_group(c);
                    c.tab_for(p.pid) == tab
                        && g.eq_ignore_ascii_case(group_name(&panel.title))
                        && superseded(p, g, &field.label, fast)
                });
                if hw {
                    matched.push(label)
                } else {
                    local.push(label)
                }
            }
        }
    }
    let inputs = p
        .layout()
        .buttons
        .iter()
        .filter(|b| b.editable(p))
        .collect::<Vec<_>>();
    let mapped = inputs
        .iter()
        .filter(|b| {
            catalog::buttons::physical(p, &b.input, &b.view).is_some()
                || catalog::headset::input(p, &b.id)
                    .is_some_and(|s| p.controls.contains(&catalog::Control::Headset(s)))
        })
        .count();
    let playback = inputs
        .iter()
        .filter(|_| catalog::onboard::local::supported(p.pid))
        .filter_map(|b| {
            use catalog::onboard::inputs::Route;
            let control = match catalog::onboard::inputs::route(p, b)? {
                Route::Stick(false) => "stick-4",
                Route::Stick(true) => "stick-8",
                Route::Special => "special",
                Route::Cooling(_) => "cooling-button",
                Route::Pod(_) => "pod-gesture",
                r @ Route::Keypad(_) if r.pulse() => "keypad-wheel",
                Route::Keypad(_) if catalog::onboard::keypad::side(p.pid) => "mouse-side-button",
                Route::Keypad(_) => "keypad-button",
                Route::Volume(_) => "wheel",
                Route::Paired | Route::Fixed | Route::StickGroup => return None,
            };
            Some((&b.id, control))
        })
        .collect::<std::collections::BTreeMap<_, _>>();
    let windows_filter = inputs
        .iter()
        .filter(|b| playback.contains_key(&b.id))
        .filter(|b| catalog::onboard::inputs::route(p, b).is_some_and(|r| r.windows_filter(p.pid)))
        .map(|b| &b.id)
        .collect::<std::collections::BTreeSet<_>>();
    let codes = playback
        .keys()
        .filter_map(|id| catalog::onboard::reports::code(p.model, id).map(|v| (*id, v)))
        .collect::<std::collections::BTreeMap<_, _>>();
    let rates = dedicated.map(|r| r.rates.to_vec()).unwrap_or_else(|| {
        p.controls
            .iter()
            .flat_map(|c| c.rates_for(p.pid).iter().copied())
            .collect()
    });
    let limit = dedicated.map(|r| r.model.max_dpi).or_else(|| {
        p.controls.iter().find_map(|c| {
            if let Control::Dpi { max, .. } = c {
                Some(*max)
            } else {
                None
            }
        })
    });
    let profile_route = if dedicated.is_some() {
        "dedicated"
    } else if let Some(spec) = catalog::onboard::spec(p.pid) {
        spec.protocol
    } else if catalog::onboard::bluetooth(p.pid) {
        "ble-selection"
    } else {
        "none"
    };
    let acknowledgment_only = p
        .controls
        .iter()
        .filter(|c| matches!(c, Control::StreamBrightness))
        .map(|c| c.label())
        .collect::<Vec<_>>();
    let read_only = p
        .controls
        .iter()
        .filter(|c| c.read_only())
        .map(|c| c.label())
        .collect::<Vec<_>>();
    let tuning = catalog::onboard::analog::fields(p.pid)
        .map(|(group, field)| format!("Customize / {group} / {field}"))
        .collect::<Vec<_>>();
    let mappings = dedicated.map(|route| {
        let model = route.model;
        model.buttons.len() + model.plates.iter().map(|v| usize::from(v.1)).sum::<usize>()
    });
    let zones = dedicated.map(|r| r.model.zones.iter().map(|v| v.1).collect::<Vec<_>>());
    let mut result = json!({
        "pid": format!("{:04X}", p.pid),
        "transport": p.variant,
        "connection": p.connection_id(),
        "profile_route": profile_route,
        "hardware": p.has_hardware(),
        "writable": p.can_write(),
        "separate_actions": p.separate_actions(),
        "headset_restore": if catalog::restore::headset(p.pid) {
            p.controls.iter().copied().filter(|&c| catalog::restore::audio_setting(c)
                && catalog::restore::eligible(p.pid, c)
                && !catalog::restore::firmware_setting(p.model, c))
                .map(|c|c.label()).collect::<Vec<_>>()
        } else { vec![] },
        "headset_presence": catalog::audio_presence::supported(p.pid),
        "catalog_live_brightness": catalog::scenes::adaptive::candidate(p.pid),
        "catalog_scene_candidate": catalog::scenes::candidate(p.pid),
        "acknowledgment_only": acknowledgment_only,
        "read_only": read_only,
        "dedicated": dedicated.is_some(),
        "import": crate::synapse::profiles::can_import(p) || dedicated.is_some(),
        "wifi": crate::catalog::room_lights::supported(p.pid),
        "hue_bridge": p.pid == 0x301,
        "pairing_receiver": crate::pairing::RECEIVERS.iter().any(|x| x.0 == p.pid),
        "controls": p.controls.iter().map(|c| c.label()).collect::<Vec<_>>(),
        "reports": p.support(),
        "editable_inputs": inputs.len(),
        "catalog_buttons_with_physical_id": mapped,
        "local_playback": playback,
        "windows_filter_inputs": windows_filter,
        "report4_codes": codes,
        "onboard_tuning": tuning,
        "snap_tap": if catalog::onboard::actuation::priority::Feature::Tap.available(p.pid) {
            Some("firmware")
        } else if crate::game_keys::software_snap_tap(p) {
            Some("software")
        } else { None },
        "keymap_selection": p.pid == catalog::onboard::joystick::PID,
        "naga_v2_wheel": crate::wheel::supports_haptics(p.pid),
        "dedicated_mouse": dedicated.map(|r| r.model.name),
        "requires_paired_id": dedicated.and_then(|r| r.paired()).map(|id| format!("{id:04X}")),
        "dedicated_mappings": mappings,
        "dedicated_lighting_zones": zones,
        "resizable_dpi_stages": dedicated.is_some() || catalog::can_resize_stages(p.pid),
        "automatic_polling": fast || dedicated.is_some(),
        "registered_fields": matched,
        "profile_fields": local,
        "panels_without_generic_fields": empty,
        "tabs_outside_generic_editor": unreachable,
        "polling_rates": rates,
        "dpi_limit": limit
    });
    result["pipewire_app_audio"] = json!(app_audio);
    result["firmware_profiles"] = catalog::restore::firmware_profiles(p.model).into();
    result["firmware_settings"] = json!(
        p.controls
            .iter()
            .copied()
            .filter(|&c| catalog::restore::firmware_setting(p.model, c))
            .map(|c| c.label())
            .collect::<Vec<_>>()
    );
    let (device, profile): (Vec<_>, Vec<_>) = p
        .controls
        .iter()
        .copied()
        .filter(|&c| {
            catalog::restore::eligible(p.pid, c) && !catalog::restore::firmware_setting(p.model, c)
        })
        .partition(|&c| catalog::restore::device_setting(p.pid, c));
    result["profile_restore"] = json!(profile.into_iter().map(|c| c.label()).collect::<Vec<_>>());
    result["device_restore"] = json!(device.into_iter().map(|c| c.label()).collect::<Vec<_>>());
    result["device_sleep_timer"] = catalog::power::device_sleep_timer(p.model).into();
    result["chroma_game_candidate"] =
        (dedicated.is_some() || catalog::scenes::game_candidate(p.pid)).into();
    result
}

pub fn report() -> Value {
    let mut rows = vec![];
    let mut devices = 0;
    let mut writable = 0;
    let mut actions = 0;
    for (&model, layout) in LAYOUTS.iter() {
        let variants = PRODUCTS
            .values()
            .filter(|p| p.model == model && !matches!(p.variant, "Shared" | "Other"))
            .collect::<Vec<_>>();
        let main = &PRODUCTS[&model];
        let fields = layout
            .tabs
            .iter()
            .flat_map(|t| panels::for_tab(model, t))
            .map(|g| g.fields.len())
            .sum::<usize>();
        let hardware = variants.iter().any(|p| p.has_hardware());
        let can_write = variants.iter().any(|p| p.can_write());
        devices += usize::from(hardware);
        writable += usize::from(can_write);
        actions +=
            usize::from(can_write || variants.iter().any(|p| !p.separate_actions().is_empty()));
        let memory = catalog::onboard::MODELS[&model];
        let mut addresses = std::collections::BTreeMap::new();
        let mut excluded = vec![];
        let mut exceptions = std::collections::BTreeMap::new();
        if catalog::onboard::spec(model).is_some() {
            for b in main.layout().buttons.iter().filter(|b| b.editable(main)) {
                if let Some(r) = catalog::onboard::inputs::route(main, b) {
                    exceptions.insert(&b.id, r.description());
                    if r != catalog::onboard::inputs::Route::Paired {
                        excluded.push(&b.id);
                    }
                } else if let Some(id) = catalog::buttons::stored_address(main, b) {
                    addresses.insert(&b.id, id);
                } else {
                    excluded.push(&b.id);
                }
            }
        }
        let paired_dial = catalog::onboard::knob::model(model)
            .map(|m| json!({ "inputs": m.inputs, "presets": m.modes }));
        let stored_macros =
            memory.slots > 0 && memory.feature("macroGroup") && !memory.feature("noMacros");
        let sensitivity = panels::sensitivity(model).map(|f| {
            let grid = f
                .grid
                .map(|g| format!("{g:?}"))
                .unwrap_or_else(|| "Linear".to_owned());
            json!({
                "min": f.min,
                "max": f.max,
                "slider_step": f.step,
                "input_step": f.input_step.map(i32::from).unwrap_or(f.step),
                "xy": f.xy.unwrap_or(true),
                "grid": grid
            })
        });
        rows.push(json!({
            "onboard": {
                "slots": memory.slots,
                "reported_slots_only": memory.controller(),
                "protocol": memory.protocol,
                "navigation": memory.navigation,
                "source": memory.source,
                "stored_input_ids": addresses,
                "excluded_inputs": excluded,
                "special_inputs": exceptions,
                "paired_dial": paired_dial,
                "stored_macros": stored_macros,
                "hardware_switch": memory.slots > 1 && memory.feature("hasHardwareProfileSwitch")
            },
            "model": format!("{model:04X}"),
            "name": main.name,
            "family": main.family,
            "hardware": hardware,
            "writable": can_write,
            "layout_inputs": layout.buttons.len(),
            "captured_tabs": layout.tabs,
            "captured_fields": fields,
            "sensitivity_editor": sensitivity,
            "connections": variants.into_iter().map(connection).collect::<Vec<_>>()
        }));
    }
    let shared_ids = PRODUCTS
        .values()
        .filter(|p| p.variant == "Shared")
        .map(|p| format!("{:04X}", p.pid))
        .collect::<Vec<_>>();
    // Legacy IDs are listed by --catalog, outside the dashboard model counts.
    // Publish their software capability without changing their hardware scope.
    let legacy_software_snap_tap = PRODUCTS
        .values()
        .filter(|p| p.variant == "Other" && crate::game_keys::software_snap_tap(p))
        .map(|p| format!("{:04X}", p.pid))
        .collect::<Vec<_>>();
    json!({
        "products": rows.len(),
        "platform": std::env::consts::OS,
        "writable_models": writable,
        "read_only_models": devices - writable,
        "hardware_paths": devices,
        "models_with_commands_including_sessions": actions,
        "without_hardware": rows.len() - devices,
        "shared_ids": shared_ids,
        "legacy_software_snap_tap": legacy_software_snap_tap,
        "scope": concat!(
            "Compiled support only. Check each connection for writable controls, separate commands ",
            "and sessions. Generic field matching excludes dedicated editors and dynamic zones. ",
            "No hardware or profile data was read."
        ),
        "models": rows
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn snap_tap_follows_the_connection_including_legacy_ids() {
        let audit = report();
        let legacy = audit["legacy_software_snap_tap"].as_array().unwrap();
        let mut routes = std::collections::BTreeMap::new();
        for model in audit["models"].as_array().unwrap() {
            for route in model["connections"].as_array().unwrap() {
                let pid = route["pid"].as_str().unwrap();
                let backend = route.get("snap_tap").expect("Missing Snap Tap capability");
                match backend {
                    Value::Null => {}
                    Value::String(value) => {
                        assert!(matches!(value.as_str(), "firmware" | "software"));
                        assert!(routes.insert(pid, value.as_str()).is_none());
                    }
                    _ => panic!("Invalid Snap Tap capability for {pid}"),
                }
            }
        }
        for pid in legacy {
            let pid = pid.as_str().unwrap();
            assert_eq!(
                PRODUCTS[&u16::from_str_radix(pid, 16).unwrap()].variant,
                "Other"
            );
            assert!(routes.insert(pid, "software").is_none());
        }
        for p in PRODUCTS.values() {
            let expected = if catalog::onboard::actuation::priority::Feature::Tap.available(p.pid) {
                Some("firmware")
            } else if crate::game_keys::software_keyboard(p) && p.variant != "Shared" {
                Some("software")
            } else {
                None
            };
            let pid = format!("{:04X}", p.pid);
            assert_eq!(routes.get(pid.as_str()).copied(), expected, "{pid}");
        }
        // Same keyboard over USB, receiver and Bluetooth, then a fixed native
        // table without onboard profiles, and a legacy keypad without a map.
        assert_eq!(routes["02D7"], "firmware");
        assert_eq!(routes["02D5"], "firmware");
        assert_eq!(routes["02D6"], "software");
        assert_eq!(routes["02E3"], "firmware");
        assert_eq!(routes["0113"], "software");
    }

    #[test]
    fn game_lighting_and_app_audio_follow_the_actual_connection() {
        for pid in [0x00e8, 0x00f1, 0x052c, 0x052d, 0x055a, 0x055c, 0x0f43] {
            assert_eq!(
                connection(&PRODUCTS[&pid])["chroma_game_candidate"],
                true,
                "{pid:04X}"
            );
        }
        for pid in [0x02a8, 0x055b, 0x055e] {
            let c = connection(&PRODUCTS[&pid]);
            assert_eq!(c["chroma_game_candidate"], false, "{pid:04X}");
            assert_eq!(c["pipewire_app_audio"], json!([]));
        }
        let headset = connection(&PRODUCTS[&0x0555]);
        assert_eq!(headset["chroma_game_candidate"], false);
        #[cfg(target_os = "linux")]
        assert_eq!(
            headset["pipewire_app_audio"],
            json!(["playback", "microphone"])
        );
        #[cfg(not(target_os = "linux"))]
        assert_eq!(headset["pipewire_app_audio"], json!([]));
    }

    #[test]
    fn only_the_expected_replacements_require_an_accessory_driver() {
        let report = report();
        let mut filtered = std::collections::BTreeSet::new();
        let mut models = std::collections::BTreeSet::new();
        for row in report["models"].as_array().unwrap() {
            let model = row["model"].as_str().unwrap();
            for c in row["connections"].as_array().unwrap() {
                for input in c["windows_filter_inputs"].as_array().unwrap() {
                    let name = input.as_str().unwrap();
                    assert!(matches!(
                        c["local_playback"][name].as_str(),
                        Some(
                            "wheel"
                                | "stick-4"
                                | "stick-8"
                                | "keypad-wheel"
                                | "keypad-button"
                                | "mouse-side-button"
                        )
                    ));
                    filtered.insert((model, name));
                    models.insert(model);
                }
            }
        }
        assert_eq!((filtered.len(), models.len()), (145, 31));
        assert!(!models.contains("00E7") && !models.contains("00F1"));
    }
    #[test]
    fn audit_covers_every_model_and_distinguishes_connections() {
        let v = report();
        let rows = v["models"].as_array().unwrap();
        assert_eq!(rows.len(), 336);
        let dock = rows.iter().find(|x| x["model"] == "00F1").unwrap();
        let route = dock["connections"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["pid"] == "00F1")
            .unwrap();
        assert_eq!(route["requires_paired_id"], "00E8");
        assert_eq!(route["dpi_limit"], 50000);
        assert!(
            route["polling_rates"]
                .as_array()
                .unwrap()
                .iter()
                .any(|v| v == 8000)
        );
        assert!(
            rows.iter()
                .all(|x| x["connections"].as_array().is_some_and(|a| !a.is_empty()))
        );
        assert_eq!(
            v["hardware_paths"].as_u64().unwrap(),
            v["writable_models"].as_u64().unwrap() + v["read_only_models"].as_u64().unwrap()
        );
        for x in rows {
            let connections = x["connections"].as_array().unwrap();
            assert_eq!(
                x["writable"],
                connections.iter().any(|c| c["writable"] == true)
            );
            if x["writable"] == true {
                assert_eq!(x["hardware"], true);
            }
            for c in x["connections"].as_array().unwrap() {
                if c["dedicated"] == false {
                    assert_eq!(
                        c["registered_fields"].as_array().unwrap().len()
                            + c["profile_fields"].as_array().unwrap().len(),
                        x["captured_fields"].as_u64().unwrap() as usize
                    );
                }
            }
        }
        assert!(
            rows.iter()
                .any(|x| x["model"] == "00E7" && x["hardware"] == true)
        );
        assert!(
            rows.iter()
                .any(|x| x["model"] == "02A8" && x["hardware"] == false)
        );
    }
}
