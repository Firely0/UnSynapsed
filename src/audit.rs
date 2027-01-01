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

fn session_actions(p: &Product) -> Vec<&'static str> {
    let mut actions = p.separate_actions().to_vec();
    if p.family == "Laptop" && catalog::system::cooling::hyperboost::host_supported(p.pid) {
        actions.push(
            "HyperBoost (requires a compatible GPU, firmware, AC power and Laptop Cooling Pad)",
        );
    }
    #[cfg(any(windows, target_os = "linux"))]
    if crate::product::function_row::software_media(p) {
        actions.push(if p.family == "Keyboard" {
            "Multimedia keys (F1–F10 shortcuts while UnSynapsed runs)"
        } else {
            "Multimedia keys (F1–F11 shortcuts while UnSynapsed runs)"
        });
    }
    actions
}

fn connection(p: &Product) -> Value {
    let dedicated = ROUTES.iter().find(|r| r.pid == p.pid);
    let mut local = vec![];
    let mut matched = vec![];
    let mut empty = vec![];
    let fast = p.switching();
    let mut unreachable = vec![];
    let mut unavailable = vec![];
    let tabs = p.tabs();
    // Keep the captured field total even when a connection has no
    // editor. Its PC-only fields are neither controls nor preferences.
    let source = LAYOUTS.get(&p.model).unwrap_or_else(|| p.layout());
    for tab in &source.tabs {
        let list = panels::for_tab(p.model, tab);
        if !tabs.contains(&tab.as_str()) && !matches!(tab.as_str(), "Help" | "Overview") {
            unreachable.push(tab);
        }
        for panel in list {
            if p.panel_unavailable(&panel.title) {
                unavailable.extend(
                    panel
                        .fields
                        .iter()
                        .map(|f| format!("{tab} / {} / {}", panel.title, f.label)),
                );
                continue;
            }
            if panel.fields.is_empty() {
                empty.push(format!("{tab} / {}", panel.title));
            }
            if dedicated.is_some() {
                continue;
            }
            for field in &panel.fields {
                let label = format!("{tab} / {} / {}", panel.title, field.label);
                if panel.title == "Effects"
                    && p.bluetooth_presets().is_some()
                    && field.label != "Quick Effect"
                {
                    unavailable.push(label);
                    continue;
                }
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
                Route::Special(_) => "special",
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
        "separate_actions": session_actions(p),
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
        "controls": p.controls.iter().map(|c| c.label()).collect::<Vec<_>>(),
        "reports": p.support(),
        "editable_inputs": inputs.len(),
        "catalog_buttons_with_physical_id": mapped,
        "local_playback": playback,
        "windows_filter_inputs": windows_filter,
        "report4_codes": codes,
        "onboard_tuning": tuning,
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
    result["unavailable_fields"] = json!(unavailable);
    result["snap_tap"] = json!(if catalog::onboard::actuation::priority::Feature::Tap
        .available(p.pid)
    {
        Some("firmware")
    } else if crate::game_keys::snap_tap_edit_only(p) {
        Some("edit-only")
    } else if crate::game_keys::software_snap_tap(p) {
        Some("software")
    } else {
        None
    });
    add_connection_details(p, &mut result);
    add_blade_capabilities(p, &mut result);
    if p.controls.contains(&catalog::Control::SmartDimming)
        && let Some(route) = catalog::smart_dimming::experimental_route(p.pid)
    {
        use catalog::smart_dimming::ExperimentalRoute;
        result["experimental_smart_dimming"] = match route {
            ExperimentalRoute::UsbConfiguration => json!({"route": "usb-configuration"}),
            ExperimentalRoute::Dock(id) => json!({
                "route": "dock", "receiver": format!("{id:04X}"), "name": PRODUCTS[&id].name
            }),
        };
    }
    let components = catalog::components::related(p.pid);
    if !components.is_empty() {
        result["component_ids"] = json!(
            components
                .iter()
                .map(|id| format!("{id:04X}"))
                .collect::<Vec<_>>()
        );
    }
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
    if p.controller_mode_only() {
        result["input_test"] = catalog::gamepad::input::supported(p.pid).into();
    }
    add_media_features(p, &mut result);
    result
}

fn add_media_features(p: &Product, result: &mut Value) {
    let app_audio = crate::ui::product_page::settings::app_audio_routes(p, &p.tabs());
    result["pipewire_app_audio"] = if cfg!(target_os = "linux") {
        json!(app_audio)
    } else {
        json!([])
    };
    result["installed_cable_app_audio"] = if cfg!(any(windows, target_os = "macos")) {
        json!(app_audio)
    } else {
        json!([])
    };
    result["chroma_game_candidate"] =
        (ROUTES.iter().any(|r| r.pid == p.pid) || catalog::scenes::game_candidate(p.pid)).into();
    if let Some(guid) = crate::chroma::model_guid(p.model) {
        result["chroma_model_guid"] = guid.into();
        result["chroma_model_route"] = if catalog::scenes::game_candidate(p.pid) {
            "candidate"
        } else if catalog::quick_lighting::matrix::supported(p.pid) {
            "preset-only"
        } else {
            "unavailable"
        }
        .into();
    }
    result["chroma_link_stream"] =
        (p.pid == catalog::emote::PID || catalog::room_lights::supports_stream(p.pid)).into();
}

fn add_connection_details(p: &Product, result: &mut Value) {
    if let Some(children) = crate::pairing::fixed_children(p.pid) {
        result["fixed_children"] = json!(children.map(|id| format!("{id:04X}")));
    }
    result["pairing_receiver"] = crate::pairing::is_receiver(p.pid).into();
    result["keyboard_pairing"] = p.keyboard_pairing().into();
    result["pairing_by_firmware"] = (p.pid == crate::pairing::HYPERPOLLING).into();
    result["mouse_pairing"] = crate::pairing::MICE
        .iter()
        .any(|m| crate::pairing::supports(p.pid, m.0))
        .into();
    let a = p.assignment_support();
    if a.inputs > 0 {
        result["assignment_support"] = json!({
            "inputs": a.inputs, "device": a.device,
            "local": a.local, "linked": a.linked, "offline": a.offline
        });
    }
    let pc = p
        .pc_routes()
        .map(|q| format!("{:04X}", q.pid))
        .collect::<Vec<_>>();
    if !pc.is_empty() {
        result["pc_connections"] = json!(pc);
    }
    // Compiled Linux support. Focus and input permissions are checked at activation.
    if crate::game_keys::wayland_usb_game_input(p) {
        result["wayland_usb_game_input"] = true.into();
    }
    #[cfg(target_os = "linux")]
    if catalog::ble::wayland_input(p.pid)
        && (a.linked > 0 || crate::game_keys::software_snap_tap(p))
    {
        result["wayland_bluetooth_game_input"] = true.into();
    }
}

// Derived from the same per-controller rows as the editor. No machine
// identity, sensor values, permissions or eligibility checks in the audit.
fn add_blade_capabilities(p: &Product, result: &mut Value) {
    use catalog::system::{self, cooling};
    let rows = cooling::modes(p.pid);
    if rows.is_empty() {
        return;
    }
    let modes = rows
        .iter()
        .map(|m| {
            let mut row = json!({
                "name":m.name, "plugged_in":m.shown(false), "on_battery":m.shown(true),
                "fixed_fan_on_ac":m.fixed && m.shown(false) && !m.pad,
                "fan_curve_on_ac":cooling::profile::factory(p.pid,m.code(false)).is_some(),
                "requires_cooling_pad":m.pad,
            });
            if m.levels {
                row["cpu_presets"] = json!(m.level_names(0));
                row["gpu_presets"] = json!(m.level_names(1));
                row["single_high"] = json!(!m.allows_levels([2, 2]));
            }
            row
        })
        .collect::<Vec<_>>();
    let mut blade = json!({"modes":modes});
    if p.controls.contains(&Control::System(system::Field::Charge)) {
        blade["charge_limits_percent"] = json!(system::CHARGE_LIMITS);
        blade["one_full_charge"] = json!(system::one_full_charge(p.pid));
    }
    result["blade"] = blade;
}

fn desktop_inputs(p: &Product) -> impl Iterator<Item = &crate::product::Input> {
    p.layout()
        .buttons
        .iter()
        .filter(|b| crate::game_keys::assignments::available(p, b))
}

// Classic layouts include protected keys and the primary mouse button.
// Count only assignable inputs on those routes, just as the website does.
pub fn catalog_input_count(p: &Product) -> usize {
    if p.variant == "Other" && crate::game_keys::assignments::supported(p) {
        desktop_inputs(p).count()
    } else {
        p.layout().buttons.len()
    }
}

// Some legacy devices use a Bluetooth transport instead of the "Other"
// variant. Keep that detail without inventing a dashboard model or inheriting
// commands from the USB connection.
fn additional_connection(p: &Product) -> bool {
    matches!(p.variant, "Shared" | "Other") || (p.bluetooth && !LAYOUTS.contains_key(&p.model))
}

// Keep these separate from the vendor dashboard totals and the per-model
// onboard table, neither of which covers all historical connections.
fn additional(p: &Product) -> Value {
    use crate::game_keys::mouse_ports;
    // Keep the complete editable list for older readers. A separate subset
    // requires an explicit session. Only the listed wheel directions also
    // have a separate foreground Disable action.
    let local = desktop_inputs(p).map(|b| b.id.as_str()).collect::<Vec<_>>();
    let scoped = desktop_inputs(p)
        .filter(|b| mouse_ports::physical_only(p, b))
        .map(|b| b.id.as_str())
        .collect::<Vec<_>>();
    let mut result = json!({
        "pid": format!("{:04X}", p.pid),
        "name": p.name,
        "family": p.family,
        "transport": p.variant,
        "connection": p.connection_id(),
        "reports": p.support(),
        "hardware": p.has_hardware(),
        "writable": p.can_write(),
        "has_controls": p.has_controls(),
        "desktop_inputs": local,
        "input_test": p.controller_test_only(),
        "system_audio": catalog::levels::standalone(p.pid),
    });
    if crate::game_keys::snap_tap_edit_only(p) {
        result["snap_tap"] = "edit-only".into();
    }
    if !scoped.is_empty() {
        result["mouse_session"] = json!({
            "inputs": scoped,
            "wayland": mouse_ports::wayland(p.pid),
            "switch_123": mouse_ports::basic_switch(p.pid),
        });
        let wheel: Vec<_> = scoped
            .iter()
            .filter(|id| mouse_ports::dock_wheel(p.pid, id))
            .collect();
        if !wheel.is_empty() {
            result["mouse_session"]["disable_scroll"] = json!(wheel);
        }
    }
    add_connection_details(p, &mut result);
    add_media_features(p, &mut result);
    result
}

/// Count transports once each, even when they share a dashboard entry.
/// Separate session actions may change a device without saving a setting.
#[derive(Default, serde::Serialize)]
struct ConnectionCounts {
    total: usize,
    writable: usize,
    separate_actions_only: usize,
    readings_only: usize,
    without_hardware: usize,
}

impl ConnectionCounts {
    fn record(&mut self, p: &Product) {
        self.total += 1;
        if p.can_write() {
            self.writable += 1;
        } else if !session_actions(p).is_empty() {
            self.separate_actions_only += 1;
        } else if p.has_hardware() {
            self.readings_only += 1;
        } else {
            self.without_hardware += 1;
        }
    }
}

pub fn report() -> Value {
    let mut rows = vec![];
    let mut devices = 0;
    let mut writable = 0;
    let mut actions = 0;
    let mut connections = ConnectionCounts::default();
    for (&model, layout) in LAYOUTS.iter() {
        let variants = PRODUCTS
            .values()
            .filter(|p| p.model == model && !additional_connection(p))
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
            usize::from(can_write || variants.iter().any(|p| !session_actions(p).is_empty()));
        for p in &variants {
            connections.record(p);
        }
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
        .filter(|p| {
            additional_connection(p)
                && crate::game_keys::software_snap_tap(p)
                && !crate::game_keys::snap_tap_edit_only(p)
        })
        .map(|p| format!("{:04X}", p.pid))
        .collect::<Vec<_>>();
    json!({
        "products": rows.len(),
        "platform": std::env::consts::OS,
        "writable_models": writable,
        "read_only_models": devices - writable,
        "hardware_paths": devices,
        "models_with_commands_including_sessions": actions,
        "dashboard_connections": connections,
        "without_hardware": rows.len() - devices,
        "shared_ids": shared_ids,
        "legacy_software_snap_tap": legacy_software_snap_tap,
        "additional_connections": PRODUCTS.values()
            .filter(|p| additional_connection(p))
            .map(additional).collect::<Vec<_>>(),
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
    fn experimental_dimming_follows_the_writer_and_distinguishes_usb_from_the_dock() {
        use crate::catalog::smart_dimming::available;
        let usb = connection(&PRODUCTS[&0x00aa]);
        let wireless = connection(&PRODUCTS[&0x00ab]);
        assert_eq!(
            usb["experimental_smart_dimming"],
            json!({"route":"usb-configuration"})
        );
        assert!(available(0x00aa, None) && !available(0x00aa, Some(0x00a4)));
        assert_eq!(
            wireless["experimental_smart_dimming"],
            json!({
                "route":"dock", "receiver":"00A4", "name":"Mouse Dock Pro"
            })
        );
        assert!(available(0x00ab, Some(0x00a4)));
        assert!(!available(0x00ab, None));
        assert!(!available(0x00ab, Some(0x00cf)));
        assert!(
            connection(&PRODUCTS[&0x00af])
                .get("experimental_smart_dimming")
                .is_none()
        );
    }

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
                        assert!(matches!(
                            value.as_str(),
                            "firmware" | "software" | "edit-only"
                        ));
                        assert!(routes.insert(pid, value.as_str()).is_none());
                    }
                    _ => panic!("Invalid Snap Tap capability for {pid}"),
                }
            }
        }
        for c in audit["additional_connections"].as_array().unwrap() {
            if c["snap_tap"] == "edit-only" {
                assert!(
                    routes
                        .insert(c["pid"].as_str().unwrap(), "edit-only")
                        .is_none()
                );
            }
        }
        for pid in legacy {
            let pid = pid.as_str().unwrap();
            let p = &PRODUCTS[&u16::from_str_radix(pid, 16).unwrap()];
            assert!(additional_connection(p) && p.variant != "Shared");
            assert!(routes.insert(pid, "software").is_none());
        }
        for p in PRODUCTS.values() {
            let expected = if catalog::onboard::actuation::priority::Feature::Tap.available(p.pid) {
                Some("firmware")
            } else if cfg!(windows) && p.pid == 0x0206 {
                Some("edit-only")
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
        assert_eq!(
            routes["0206"],
            if cfg!(windows) {
                "edit-only"
            } else {
                "software"
            }
        );
    }

    #[test]
    fn blade_audit_uses_both_power_banks_and_excludes_legacy_entries() {
        let mut counts = [0; 8];
        for p in PRODUCTS.values() {
            let mut info = json!({});
            add_blade_capabilities(p, &mut info);
            let Some(blade) = info.get("blade") else {
                assert!(!p.controls.contains(&Control::PerformanceMode));
                continue;
            };
            assert_eq!((p.family, p.variant), ("Laptop", "Main"));
            let modes = blade["modes"].as_array().unwrap();
            for bank in ["plugged_in", "on_battery"] {
                assert!(
                    modes
                        .iter()
                        .any(|row| row["name"] == "Balanced" && row[bank] == true)
                );
            }
            counts[0] += 1;
            counts[1] += modes.len();
            for row in modes {
                if row["cpu_presets"][3] == "Boost" {
                    counts[2] += 1;
                }
                if row["gpu_presets"][3] == "Max" {
                    assert_eq!(row["cpu_presets"][3], "Max");
                    counts[3] += 1;
                }
                if row["single_high"] == true {
                    counts[4] += 1;
                }
                if row["fan_curve_on_ac"] == true {
                    counts[5] += 1;
                }
                if row.get("cpu_presets").is_some() {
                    assert_eq!(row["name"], "Custom");
                    assert_eq!(row["on_battery"], false);
                }
            }
            if let Some(limits) = blade.get("charge_limits_percent") {
                counts[6] += 1;
                assert_eq!(*limits, json!([50, 55, 60, 65, 70, 75, 80]));
                counts[7] += usize::from(blade["one_full_charge"] == true);
            }
        }
        assert_eq!(counts, [41, 127, 16, 2, 3, 22, 15, 8]);
        assert_eq!(
            connection(&PRODUCTS[&0x02b7])["blade"]["one_full_charge"],
            true
        );
    }

    #[test]
    fn desktop_sessions_describe_the_host_without_promising_hardware_fn_writes() {
        let mut boost = Vec::new();
        let mut media = 0;
        for p in PRODUCTS.values() {
            let actions = session_actions(p);
            if actions.iter().any(|a| a.starts_with("HyperBoost (")) {
                boost.push(p.pid);
            }
            if actions.iter().any(|a| a.starts_with("Multimedia keys (")) {
                if matches!(p.pid, 0x0277 | 0x027b) {
                    assert!(
                        actions
                            .iter()
                            .any(|a| a.starts_with("Multimedia keys (F1–F10"))
                    );
                } else {
                    assert_eq!(p.family, "Laptop");
                }
                assert!(
                    p.controls
                        .iter()
                        .all(|c| !matches!(c, Control::FunctionRow { .. }))
                );
                media += 1;
            }
        }
        if cfg!(any(windows, target_os = "linux")) {
            boost.sort_unstable();
            assert_eq!(boost, [0x29f, 0x2b7, 0x2c6, 0x2e0]);
            assert_eq!(media, 38);
        } else {
            assert!(boost.is_empty() && media == 0);
        }
    }

    #[test]
    fn wayland_input_cannot_spread_to_other_connections_or_platforms() {
        let audit = report();
        let current = audit["models"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|m| m["connections"].as_array().unwrap());
        let mut ids = std::collections::BTreeSet::new();
        let mut bluetooth = std::collections::BTreeSet::new();
        for route in current.chain(audit["additional_connections"].as_array().unwrap()) {
            if let Some(supported) = route.get("wayland_bluetooth_game_input") {
                let pid = route["pid"].as_str().unwrap();
                assert_eq!(supported.as_bool(), Some(true));
                assert_eq!(route["connection"], format!("Bluetooth {pid}"));
                assert_eq!(route["transport"], "BLE");
                assert!(route.get("wayland_usb_game_input").is_none());
                bluetooth.insert(pid);
            }
            if let Some(supported) = route.get("wayland_usb_game_input") {
                assert_eq!(supported.as_bool(), Some(true));
                let pid = route["pid"].as_str().unwrap();
                assert_eq!(route["connection"], format!("USB 1532:{pid}"));
                assert_ne!(route["transport"], "Shared");
                ids.insert(pid);
            }
        }
        if cfg!(target_os = "linux") {
            assert!(ids.contains("010D") && ids.contains("0113"));
            assert!(!ids.contains("02D6"));
            assert!(bluetooth.contains("02D6") && bluetooth.contains("00B5"));
            assert!(!bluetooth.contains("0A65"));
        } else {
            assert!(ids.is_empty() && bluetooth.is_empty());
        }
    }

    #[test]
    fn dashboard_and_additional_inventory_cover_each_id_once() {
        let audit = report();
        let mut ids = std::collections::BTreeSet::new();
        for model in audit["models"].as_array().unwrap() {
            for c in model["connections"].as_array().unwrap() {
                assert!(ids.insert(c["pid"].as_str().unwrap()));
            }
        }
        for c in audit["additional_connections"].as_array().unwrap() {
            let pid = c["pid"].as_str().unwrap();
            assert!(ids.insert(pid), "{pid}");
            let inputs = c["desktop_inputs"].as_array().unwrap().len();
            if pid == "0A65" {
                assert_eq!(c["connection"], "Bluetooth 0A65");
                assert_eq!(c["transport"], "Shared");
            }
            if c["transport"] == "Shared" || c["input_test"] == true {
                assert_eq!(c["has_controls"], false, "{pid}");
                assert_eq!(inputs, 0);
            }
            if inputs > 0 {
                let p = &PRODUCTS[&u16::from_str_radix(pid, 16).unwrap()];
                assert_eq!(catalog_input_count(p), inputs, "{pid}");
            }
            if inputs > 0 || c["system_audio"] == true {
                assert_eq!(c["has_controls"], true, "{pid}");
            }
        }
        assert_eq!(ids.len(), PRODUCTS.len());
        assert_eq!(
            additional(&PRODUCTS[&0x0111])["desktop_inputs"]
                .as_array()
                .unwrap()
                .len(),
            13
        );
        assert_eq!(catalog_input_count(&PRODUCTS[&0x0001]), 4);
        assert_eq!(catalog_input_count(&PRODUCTS[&0x0111]), 13);
        assert_eq!(catalog_input_count(&PRODUCTS[&0x0116]), 10);
        assert_eq!(additional(&PRODUCTS[&0x0900])["input_test"], true);
        for pid in [0x1010, 0x1011] {
            let pc = additional(&PRODUCTS[&pid]);
            assert_eq!(pc["reports"], "Identification only");
            assert_eq!(pc["input_test"], false);
            assert_eq!(pc["has_controls"], false);
            assert_eq!(pc["desktop_inputs"], json!([]));
        }
        assert_eq!(additional(&PRODUCTS[&0x000e])["system_audio"], true);
    }

    #[test]
    fn mouse_session_inputs_are_a_subset_of_each_editable_layout() {
        let mut scoped = std::collections::BTreeMap::new();
        for p in PRODUCTS.values().filter(|p| additional_connection(p)) {
            let row = additional(p);
            if let Some(session) = row.get("mouse_session") {
                let inputs = row["desktop_inputs"].as_array().unwrap();
                let selected = session["inputs"].as_array().unwrap();
                assert!(selected.iter().all(|b| inputs.contains(b)));
                if matches!(p.pid, 0x0025 | 0x003f | 0x0045) {
                    assert_eq!(session["disable_scroll"], json!(["ScrollUp", "ScrollDown"]));
                } else {
                    assert!(session.get("disable_scroll").is_none());
                }
                scoped.insert(
                    p.pid,
                    (
                        inputs.len(),
                        selected.len(),
                        session["wayland"].as_bool().unwrap(),
                        session["switch_123"].as_bool().unwrap(),
                    ),
                );
            }
        }
        assert_eq!(scoped[&0x003e], (20, 14, true, false));
        assert_eq!(scoped[&0x003f], (20, 20, true, false));
        assert_eq!(scoped[&0x0040], (20, 14, true, false));
        assert_eq!(scoped[&0x0044], (8, 2, true, false));
        assert_eq!(scoped[&0x0045], (8, 8, true, false));
        assert_eq!(scoped[&0x0025], (6, 6, true, false));
        assert_eq!(scoped[&0x002e], (18, 12, false, true));
        assert_eq!(scoped[&0x0036], (12, 6, false, true));
    }
    #[test]
    fn receiver_pairing_labels_follow_the_compatible_radio_classes() {
        for (pid, keyboard) in [
            (0x00f1, true),
            (0x00cf, true),
            (0x00a4, false),
            (0x00b3, true),
        ] {
            let receiver = connection(&PRODUCTS[&pid]);
            assert_eq!(receiver["pairing_receiver"], true);
            assert_eq!(receiver["keyboard_pairing"], keyboard);
            let labels = receiver["reports"].as_str().unwrap();
            assert_eq!(receiver["pairing_by_firmware"], pid == 0x00b3);
            if pid == 0x00b3 {
                assert!(labels.contains("Mouse or keyboard pairing"));
                assert!(!labels.contains("Multi-Device Pairing"));
                continue;
            }
            assert_eq!(labels.contains("Keyboard + mouse"), keyboard);
            assert_eq!(labels.contains("Multi-Device Pairing"), keyboard);
            assert_eq!(labels.contains("Mouse pairing"), !keyboard);
        }
        for (pid, keyboard) in [
            (0x00e8, true),
            (0x025c, false),
            (0x009a, true),
            (0x027b, false),
        ] {
            let receiver = connection(&PRODUCTS[&pid]);
            assert_eq!(receiver["pairing_receiver"], true);
            assert_eq!(receiver["keyboard_pairing"], keyboard);
            assert_eq!(receiver["mouse_pairing"], !keyboard);
        }
        for pid in [0x00c1, 0x025a] {
            let child = connection(&PRODUCTS[&pid]);
            assert_eq!(child["pairing_receiver"], false);
            assert_eq!(child["keyboard_pairing"], false);
        }
    }

    #[test]
    fn raptor_stands_export_usb_addresses_separately_from_video_inputs() {
        use crate::i18n::{Language, notice, tr};
        use catalog::display;
        let previous = Language::current();
        for (pid, first) in [(display::STANDARD, 0x1400), (display::FAST, 0x1405)] {
            let stand = connection(&PRODUCTS[&pid]);
            assert_eq!(stand["transport"], "Main");
            let address = format!("1532:{pid:04X}");
            let label = stand["connection"].as_str().unwrap();
            assert!(label.contains(&address));
            if display::supported(pid) {
                let heading = "Display · DDC/CI and USB lighting";
                assert_eq!(label, format!("{heading}: {address}"));
                for &lang in Language::ALL {
                    lang.activate();
                    assert_eq!(notice(label), format!("{}: {address}", tr(heading)));
                }
                previous.activate();
            }
            for input in first..first + 3 {
                let panel = connection(&PRODUCTS[&input]);
                assert_eq!(panel["transport"], "Monitor");
                let code = panel["connection"].as_str().unwrap();
                assert!(code.starts_with(&format!("RZR{input:04X} · ")));
                assert!(!code.contains("1532:"));
            }
        }
    }

    #[test]
    fn game_lighting_and_app_audio_follow_the_actual_connection() {
        let audit = report();
        let routes = audit["models"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|m| m["connections"].as_array().unwrap())
            .chain(audit["additional_connections"].as_array().unwrap())
            .map(|c| {
                (
                    u16::from_str_radix(c["pid"].as_str().unwrap(), 16).unwrap(),
                    c,
                )
            })
            .collect::<std::collections::BTreeMap<_, _>>();
        for (&pid, c) in &routes {
            assert_eq!(
                c["chroma_game_candidate"],
                ROUTES.iter().any(|r| r.pid == pid) || catalog::scenes::game_candidate(pid),
                "{pid:04X}"
            );
            assert_eq!(
                c["chroma_link_stream"],
                matches!(pid, 0x030d..=0x0310 | 0x0316 | 0x0317 | 0x0f1b),
                "{pid:04X}"
            );
            assert!(c["pipewire_app_audio"].is_array(), "{pid:04X}");
            assert!(c["installed_cable_app_audio"].is_array(), "{pid:04X}");
        }
        for pid in [
            0x005c, 0x00e8, 0x00f1, 0x0504, 0x0510, 0x0527, 0x052c, 0x052d, 0x055a, 0x055c, 0x0560,
            0x0568, 0x0f43,
        ] {
            assert_eq!(routes[&pid]["chroma_game_candidate"], true, "{pid:04X}");
        }
        for pid in [0x0567, 0x0572] {
            assert_eq!(routes[&pid]["chroma_game_candidate"], false, "{pid:04X}");
        }
        for pid in [0x02a8, 0x055b, 0x055e] {
            let c = routes[&pid];
            assert_eq!(c["chroma_game_candidate"], false, "{pid:04X}");
            assert_eq!(c["pipewire_app_audio"], json!([]));
            assert_eq!(c["installed_cable_app_audio"], json!([]));
        }
        let headset = routes[&0x0555];
        assert_eq!(headset["chroma_game_candidate"], false);
        assert_eq!(routes[&0x005c]["chroma_model_route"], "candidate");
        assert_eq!(routes[&0x0203]["chroma_model_route"], "preset-only");
        assert_eq!(routes[&0x0056]["chroma_model_route"], "unavailable");
        assert_eq!(
            routes[&0x0056]["chroma_model_guid"],
            "52C15681-4ECE-4DD9-8A52-A1418459EB34"
        );
        assert_eq!(
            routes[&0x0056]["chroma_model_guid"],
            routes[&0x0048]["chroma_model_guid"]
        );
        assert!(routes[&0x00e8].get("chroma_model_guid").is_none());
        assert_eq!(
            routes
                .values()
                .filter(|route| route.get("chroma_model_guid").is_some())
                .count(),
            43
        );
        #[cfg(target_os = "linux")]
        assert_eq!(
            headset["pipewire_app_audio"],
            json!(["playback", "microphone"])
        );
        #[cfg(not(target_os = "linux"))]
        assert_eq!(headset["pipewire_app_audio"], json!([]));
        #[cfg(any(windows, target_os = "macos"))]
        assert_eq!(
            headset["installed_cable_app_audio"],
            json!(["playback", "microphone"])
        );
        #[cfg(target_os = "linux")]
        assert_eq!(headset["installed_cable_app_audio"], json!([]));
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
    fn bluetooth_inputs_never_inherit_wired_polling_or_the_usb_studio_controls() {
        let mut inputs = 0;
        let mut batteries = 0;
        let mut presets = 0;
        for p in PRODUCTS.values().filter(|p| p.bluetooth) {
            let row = connection(p);
            if matches!(p.family, "Mouse" | "Keyboard") {
                inputs += 1;
                batteries += usize::from(p.battery_control().is_some());
                assert_eq!(row["polling_rates"], json!([]), "{:04X}", p.pid);
                for key in ["registered_fields", "profile_fields"] {
                    assert!(
                        !row[key].to_string().contains("Polling Rate"),
                        "{:04X}",
                        p.pid
                    );
                }
                assert!(!p.matches_setting("polling rate"), "{:04X}", p.pid);
            }
            if p.bluetooth_presets().is_some() {
                presets += 1;
                let live = row["registered_fields"].to_string();
                assert!(live.contains("Effects / Quick Effect"), "{:04X}", p.pid);
                assert!(
                    !row["profile_fields"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|f| f.as_str().unwrap().starts_with("Lighting / ")),
                    "{:04X}",
                    p.pid
                );
                assert!(p.matches_setting("breathing"));
                // The BlackWidow V4 Pro 75% has an unrelated OLED preference.
                assert_eq!(
                    p.matches_setting("audio meter"),
                    p.model == 0x02b3,
                    "{:04X}",
                    p.pid
                );
            }
        }
        assert_eq!((inputs, batteries, presets), (44, 40, 14));
    }

    #[test]
    fn controller_modes_account_for_unavailable_fields_without_publishing_pc_settings() {
        for p in PRODUCTS.values().filter(|p| p.controller_mode_only()) {
            let row = connection(p);
            for field in [
                "registered_fields",
                "profile_fields",
                "polling_rates",
                "separate_actions",
            ] {
                assert_eq!(row[field], json!([]));
            }
            assert_eq!(row["input_test"], !p.bluetooth);
            assert_eq!(row["profile_route"], "none");
            assert_eq!(row["editable_inputs"], 0);
            assert_eq!(row["import"], false);
            assert!(!row["unavailable_fields"].as_array().unwrap().is_empty());
        }
        for pid in [0xa59, 0xa78, 0xa79, 0x1027, 0x1032] {
            let row = connection(&PRODUCTS[&pid]);
            assert_eq!(
                row["unavailable_fields"].as_array().unwrap().len(),
                if matches!(pid, 0xa78 | 0xa79) { 2 } else { 1 }
            );
            assert!(
                !row["profile_fields"]
                    .to_string()
                    .contains("Wireless Power Saving")
            );
        }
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
        let counts = &v["dashboard_connections"];
        let routes = rows
            .iter()
            .flat_map(|r| r["connections"].as_array().unwrap());
        assert_eq!(counts["total"], routes.clone().count());
        assert_eq!(
            counts["writable"],
            routes.clone().filter(|c| c["writable"] == true).count()
        );
        assert_eq!(
            counts["without_hardware"],
            routes.filter(|c| c["hardware"] == false).count()
        );
        #[cfg(any(windows, target_os = "linux"))]
        assert_eq!(
            counts,
            &json!({
                "total": 489, "writable": 440, "separate_actions_only": 3,
                "readings_only": 2, "without_hardware": 44
            })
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
                            + c["profile_fields"].as_array().unwrap().len()
                            + c["unavailable_fields"].as_array().unwrap().len(),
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
