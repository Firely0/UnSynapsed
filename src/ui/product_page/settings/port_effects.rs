use super::*;
#[cfg(test)]
use crate::ui::studio::ambient_notice;
use crate::{
    catalog::{
        Control, Value, hanbo, oled,
        presets::{self, LINK_PORTS, port_key},
        scenes::Monitor,
        speakers::v2,
        strips,
    },
    studio::{
        Output,
        quick::{self, SIZE_KEYS},
    },
    ui::preset::Editor,
};

// Scope a held Start to the actual port wiring, including turns or fans
// that keep the very same LED count and screen bounds.
fn mapping_scope(form: &Form, ids: &[u8], layout: Option<&crate::studio::layout::Layout>) -> Id {
    let linked = form.get(&port_key(None, LINK_PORTS)) != Some(&Preference::Toggle(false));
    std::iter::once(None)
        .chain(ids.iter().copied().map(Some))
        .fold(Id::new((linked, layout)), |scope, port| {
            let mapped =
                form.get(&port_key(port, quick::MAP_KEY)) == Some(&Preference::Toggle(true));
            scope.with((port, mapped))
        })
}
fn fields(
    ui: &mut Ui,
    p: &Product,
    form: &mut Form,
    ids: &[(u8, String)],
    monitor: Option<Monitor>,
    native_mask: Option<u16>,
) {
    let k = port_key(None, LINK_PORTS);
    let mut global = p.pid == oled::RECEIVER || form.get(&k) != Some(&Preference::Toggle(false));
    let link_label = if v2::lighting(p.pid) {
        "Use the same effect on both speakers"
    } else {
        LINK_PORTS
    };
    if p.pid != oled::RECEIVER && check_option(ui, &mut global, tr(link_label)).changed() {
        form.set(k, Preference::Toggle(global));
    }
    let mut zone = None;
    if !global {
        let id = ui.id().with(("port", p.pid));
        let mut current = ui
            .data(|d| d.get_temp::<u8>(id))
            .filter(|n| ids.iter().any(|(i, _)| i == n))
            .unwrap_or(ids[0].0);
        ui.horizontal_wrapped(|ui| {
            for (port, name) in ids {
                ui.selectable_value(&mut current, *port, name.as_str());
            }
        });
        ui.data_mut(|d| d.insert_temp(id, current));
        zone = Some(current);
    }
    let source = zone.filter(|_| form.get(&port_key(zone, "Quick Effect")).is_some());
    let get = |k: &str| form.get(&port_key(source, k));
    let mut ed = Editor::read(get);
    for k in SIZE_KEYS.into_iter().chain([
        "Color boost",
        quick::FPS_KEY,
        quick::MAP_KEY,
        quick::ARGB_FPS_KEY,
    ]) {
        if let Some(v) = get(k) {
            ed.0.insert(k, v.clone());
        }
    }
    let old = ed.clone();
    ui.push_id(zone, |ui| {
        ed.show_port(
            ui,
            presets::quick_field(p.pid),
            p.pid,
            monitor,
            if global { native_mask } else { None },
        );
    });
    if old != ed {
        for (k, v) in ed.0 {
            form.set(port_key(zone, k), v);
        }
    }
}
fn zones(
    p: &Product,
    form: &Form,
    active: Option<&crate::studio::layout::Layout>,
    inventory: Option<strips::Ports>,
) -> Vec<(u8, String)> {
    if p.pid == oled::RECEIVER {
        return vec![(0, tr("Headset").into())];
    }
    if v2::lighting(p.pid) {
        return vec![
            (17, tr("Left speaker").into()),
            (16, tr("Right speaker").into()),
        ];
    }
    if p.pid == hanbo::PID {
        return vec![
            (4, tr("Pump cap").into()),
            (129, tr("Fan 1").into()),
            (130, tr("Fan 2").into()),
        ];
    }
    let Some((_, count, _)) = strips::spec(p.pid) else {
        return Vec::new();
    };
    (0..count)
        .filter(|i| {
            inventory.is_none_or(|ports| ports.length(usize::from(*i)) > 0)
                && active.is_none_or(|m| m.cells.iter().any(|c| c.region == 26 + *i))
        })
        .map(|i| {
            let name = match form.get(strips::KEY) {
                Some(Preference::Wiring(w)) => w.0[i as usize].name.clone(),
                _ => String::new(),
            };
            (
                26 + i,
                if name.is_empty() {
                    trf!("Port {0}", i + 1)
                } else {
                    name
                },
            )
        })
        .collect()
}
// A cached Studio layout must still match every configured live LED count.
// Inventory alone can hide empty port tabs, but never authorizes playback.
fn matches_port_inventory(map: &crate::studio::layout::Layout, ports: strips::Ports) -> bool {
    (0..6).all(|i| {
        map.cells
            .iter()
            .filter(|c| c.region == 26 + i as u8)
            .count()
            == usize::from(ports.length(i))
    })
}

// Compare effective programs rather than unrelated saved fields or edits
// to a disconnected port. Only a real effect change should restart output.
fn port_program_changed(
    pid: u16,
    ids: &[u8],
    map: Option<&crate::studio::layout::Layout>,
    before: &Preferences,
    program: &crate::studio::Program,
) -> bool {
    quick::make(pid, ids, map, |k| before.get(k)).as_ref().ok() != Some(program)
}

pub(super) fn linked_argb_value<'a>(get: impl Fn(&str) -> Option<&'a Preference>) -> Option<Value> {
    if get(&port_key(None, LINK_PORTS)) == Some(&Preference::Toggle(false)) {
        return None;
    }
    presets::from_preferences(|k| get(&port_key(None, k)))
        .ok()
        .flatten()
}

impl App {
    pub(super) fn argb_native_plan(
        &self,
        p: &Product,
        form: &Form,
    ) -> Option<crate::catalog::quick_lighting::Plan> {
        if p.pid != strips::USB || self.catalog_preview(p.pid) {
            return None;
        }
        self.prepared_panel(p.model)?
            .argb_native_plan(linked_argb_value(|k| form.get(k))?)
    }

    pub(super) fn port_software_selected(&self, p: &Product, form: &Form) -> bool {
        if self.argb_native_plan(p, form).is_some() {
            return false;
        }
        let selected = |port| {
            matches!(form.get(&port_key(port, "Quick Effect")),
            Some(Preference::Choice(name)) if !name.is_empty())
        };
        if form.get(&port_key(None, LINK_PORTS)) != Some(&Preference::Toggle(false)) {
            return selected(None);
        }
        zones(p, form, None, None)
            .iter()
            .any(|(port, _)| selected(Some(*port)) || selected(None))
    }

    pub(super) fn edit_port_effects(&mut self, ui: &mut Ui, p: &Product, form: &mut Form) {
        let target = Output::Product(p.model);
        let inventory = if p.pid == strips::USB
            && self.hardware.selected == Some(p.pid)
            && self.hardware.connected.contains(&p.pid)
            && !self.catalog_preview(p.pid)
            && !self.hardware.pending_read(p.pid)
        {
            self.hardware
                .display_rows()
                .iter()
                .find_map(|(c, value, _)| match (c, value) {
                    (Control::Ports, Ok(Value::Ports(ports))) if ports.limits(p.pid).is_ok() => {
                        Some(*ports)
                    }
                    _ => None,
                })
        } else {
            None
        };
        let map = self
            .studio_map(target)
            .and_then(|m| m.frames.ok().and(m.ports));
        let stale_map = map
            .as_ref()
            .is_some_and(|m| inventory.is_some_and(|ports| !matches_port_inventory(m, ports)));
        let map = map.filter(|_| !stale_map);
        let items = zones(p, form, map.as_ref(), inventory);
        let before = form.saved.clone();
        let monitor = self.studio.ambient_monitor();
        let native_mask = (!stale_map && inventory.is_some())
            .then(|| self.prepared_panel(p.model)?.argb_native_mask())
            .flatten();
        if !items.is_empty() {
            let edit_ready = native_mask.is_none() || self.scene_ready();
            // Rewiring can leave the same tabs visible. Bind the gesture to
            // the actual layout and disable its release along with the fields.
            let wiring = inventory.map(|ports| (ports.physical, ports.configured));
            ui.push_id(("port-effects", wiring, &map, native_mask), |ui| {
                if !edit_ready {
                    ui.disable();
                }
                self.local_gesture(ui, p, form, |ui, form| {
                    fields(ui, p, form, &items, monitor, native_mask)
                });
            });
        }
        let started = self.scene_on_connection(target, p.pid);
        let occupied = self.playing_on(target);
        let arrival = self.hardware.arrival(p.pid);
        let ready = self.scene_ready();
        let can_play = self.can_play_target(target) && !self.catalog_preview(p.pid);
        if let Some(plan) = self.argb_native_plan(p, form) {
            let changed =
                linked_argb_value(|k| before.get(k)) != linked_argb_value(|k| form.get(k));
            let unsaved = form
                .draft
                .keys()
                .any(|k| k.starts_with("Lighting\u{1f}Effects\u{1f}"));
            if changed
                && ready
                && can_play
                && !unsaved
                && !stale_map
                && native_mask.is_some()
                && (!occupied || self.quick_port_playing(target, p.pid))
            {
                self.forget_argb_quick_startup(target);
                self.send(Job::QuickLighting(plan));
            }
            return;
        }
        if p.pid == strips::USB {
            self.argb_startup_controls(ui, target);
        }
        if started {
            self.studio.live_regions(ui, target);
        }
        let mut restart = false;
        if started
            && ui
                .push_id(
                    (
                        "stop-ports",
                        self.studio.playback_scope(),
                        p.pid,
                        target,
                        arrival,
                    ),
                    |ui| {
                        if p.pid != strips::USB {
                            return primary(ui, tr("Stop live effect"), ready);
                        }
                        ui.horizontal_wrapped(|ui| {
                            let stop = primary(ui, tr("Stop live effect"), ready);
                            let screen = quick::make(
                                p.pid,
                                &items.iter().map(|(n, _)| *n).collect::<Vec<_>>(),
                                map.as_ref(),
                                |k| form.get(k),
                            )
                            .is_ok_and(|program| program.screen());
                            if !screen && self.quick_port_playing(target, p.pid) {
                                restart = ui
                                    .add_enabled(ready, Button::new(tr("Restart effect")))
                                    .clicked();
                            }
                            stop
                        })
                        .inner
                    },
                )
                .inner
        {
            self.stop_playing_on(target);
            return;
        }
        if items.is_empty() {
            caption(ui, tr("Connect a strip or fan to edit effects."));
            return;
        }
        let ids = items.iter().map(|(n, _)| *n).collect::<Vec<_>>();
        let mut program = match quick::make(p.pid, &ids, map.as_ref(), |k| form.get(k)) {
            Ok(prog) => prog,
            Err(err) => {
                caption(ui, notice(err.to_string()));
                return;
            }
        };
        let ambient = program.screen();
        if ambient && !self.studio.ambient_source(ui, &mut program) {
            return;
        }
        if !can_play
            || (ambient
                && (arrival.is_none()
                    || self.hardware.selected != Some(p.pid)
                    || !self.product.opened(p.pid)
                    || self
                        .prepared_panel(p.model)
                        .is_none_or(|panel| panel.pid != p.pid)))
        {
            if !self.catalog_preview(p.pid)
                && self.hardware.allows_lighting(p.pid)
                && self.show_panel_error(ui, p.pid)
            {
                return;
            }
            caption(
                ui,
                tr("Connect the device and refresh its lighting controls to start playback."),
            );
            return;
        }
        if strips::spec(p.pid).is_some() && map.is_none() {
            caption(
                ui,
                tr("Check the connected strips and refresh to confirm the LED layout first."),
            );
            if stale_map && !started && primary(ui, tr("Check lighting again"), ready) {
                self.studio.refresh_panel(p.pid);
            }
            return;
        }
        if !self.scene_supported(&program, target) {
            if program.audio() && !crate::meter::AVAILABLE {
                caption(ui, tr("Audio Meter needs a compatible system audio meter."));
            } else {
                caption(
                    ui,
                    tr(
                        "The current device layout can’t play this effect. Refresh and check the connected ports.",
                    ),
                );
            }
            return;
        }
        let unsaved = form
            .draft
            .keys()
            .any(|k| k.starts_with("Lighting\u{1f}Effects\u{1f}"));
        // The Kraken needs a verified mode change on the hub. Editing a
        // saved color alone must never take control of the headset.
        // USB ARGB may take controller-wide effect ownership even when
        // editing one port. Require an explicit first Play, like the hub.
        let auto = (started || (!matches!(p.pid, oled::RECEIVER | strips::USB) && !occupied))
            && ready
            && !ambient
            && !unsaved
            && before != form.saved
            && (p.pid != strips::USB
                || (self.quick_port_playing(target, p.pid)
                    && port_program_changed(p.pid, &ids, map.as_ref(), &before, &program)));
        let start = if ambient {
            crate::ui::studio::requested_regions(ui, std::iter::once(&program), false);
            ui.push_id(
                (
                    self.studio.ambient_start_scope(&program),
                    self.scene_scope(target),
                    p.pid,
                    target,
                    arrival,
                    mapping_scope(form, &ids, map.as_ref()),
                ),
                |ui| primary(ui, tr("Start Ambient"), ready && !unsaved),
            )
            .inner
        } else if p.pid == strips::USB && started {
            restart && ready && !unsaved
        } else {
            ui.push_id(
                (
                    "play-ports",
                    self.studio.playback_scope(),
                    self.scene_scope(target),
                    p.pid,
                    arrival,
                    mapping_scope(form, &ids, map.as_ref()),
                ),
                |ui| {
                    primary(
                        ui,
                        if started {
                            tr("Restart effect")
                        } else {
                            tr("Play effect")
                        },
                        ready && !unsaved,
                    )
                },
            )
            .inner
        };
        if start && restart && started && p.pid == strips::USB {
            self.restart_quick_lighting(target, p.pid, program);
        } else if start || auto {
            self.run_port_lighting(target, program);
        }
    }
}

#[test]
fn a_port_effect_drag_expires_when_its_controller_is_busy_or_rewired() {
    use crate::catalog::{scenes::Panel, units::Unit};
    use crate::ui::test_input::{drag, frame, handle};

    for (busy, count) in [(true, 12), (false, 22), (false, 12)] {
        let dir = tempfile::tempdir().unwrap();
        unsynapsed_engine::simulation::with_library_root(dir.path(), || {
            let ctx = Context::default();
            let pid = strips::USB;
            let p = &PRODUCTS[&pid];
            let unit = Unit::new(pid, b"argb", 1);
            let (mut app, script) = App::scripted(&ctx);
            app.test_desktop(&dir);
            app.hardware.connected.push(pid);
            app.hardware.arrivals.insert(pid, unit);
            app.hardware.select(pid);
            let read = |app: &mut App, count| {
                let ports = strips::Ports {
                    physical: [count, 0, 0, 0, 0, 0],
                    configured: [0; 6],
                };
                app.hardware
                    .received(pid, Ok(vec![(Control::Ports, Ok(Value::Ports(ports)))]));
                app.studio.test_panel(pid, unit, Panel::argb_sample(ports));
                assert!(
                    app.prepared_panel(p.model)
                        .unwrap()
                        .argb_native_mask()
                        .is_some()
                );
            };
            read(&mut app, 12);
            let mut form = Form::default();
            let duration = port_key(None, "Duration");
            form.saved.insert(
                port_key(None, "Quick Effect"),
                Preference::Choice("Starlight".into()),
            );
            form.saved.insert(duration.clone(), Preference::Number(2));
            let draw = |app: &mut App, form: &mut Form, events| {
                frame(&ctx, 480., events, |ui| app.edit_port_effects(ui, p, form))
            };
            let before = app.library.clone();
            super::tests::click_label(
                &mut |events| draw(&mut app, &mut form, events),
                "Additional effect settings",
            );
            let start = handle(&draw(&mut app, &mut form, vec![]), 8.);
            let [hover, press, moved, release] =
                drag(start, start + vec2(180., 0.), PointerButton::Primary);
            draw(&mut app, &mut form, vec![hover, press]);
            let held = draw(&mut app, &mut form, vec![moved]);
            assert!(handle(&held, 8.).x > start.x + 100.);
            assert_eq!(app.library, before);
            assert_eq!(form.saved[&duration], Preference::Number(2));
            app.stopped = busy;
            read(&mut app, count);
            draw(&mut app, &mut form, vec![release]);
            assert!(form.draft.is_empty() && script.next_request().is_none());
            if busy || count != 12 {
                assert_eq!(form.saved[&duration], Preference::Number(2));
                assert_eq!(app.library, before);
            } else {
                assert_eq!(form.saved[&duration], Preference::Number(3));
                assert_ne!(app.library, before);
            }
        });
    }
}

#[test]
fn usb_argb_port_tabs_follow_live_inventory_and_reject_stale_maps() {
    let p = &PRODUCTS[&strips::USB];
    let ports = strips::Ports {
        physical: [3, 0, 0, 8, 6, 74],
        configured: [6, 12, 12, 8, 6, 24],
    };
    let form = Form::default();
    let map = strips::Wiring::default()
        .layout(p.pid, Some(&ports))
        .unwrap();
    let ids = |map, inventory| {
        zones(p, &form, map, inventory)
            .into_iter()
            .map(|(id, _)| id)
            .collect::<Vec<_>>()
    };
    assert_eq!(ids(None, None), [26, 27, 28, 29, 30, 31]);
    assert_eq!(ids(None, Some(ports)), [26, 29, 30, 31]);
    assert_eq!(ids(Some(&map), Some(ports)), [26, 29, 30, 31]);
    assert!(matches_port_inventory(&map, ports));
    let mut changed = ports;
    changed.configured[5] = 25;
    assert!(!matches_port_inventory(&map, changed));
    changed = ports;
    changed.physical[4] = 0;
    assert!(!matches_port_inventory(&map, changed));
}

#[test]
fn usb_argb_only_restarts_for_an_effective_port_change() {
    let pid = strips::USB;
    let ids = [26, 29, 30, 31];
    let mut prefs = Preferences::from([
        (port_key(None, LINK_PORTS), Preference::Toggle(false)),
        (
            port_key(None, "Quick Effect"),
            Preference::Choice("Static".into()),
        ),
        (port_key(None, "Color"), Preference::Color([255, 0, 0])),
    ]);
    let original = prefs.clone();
    let program = |prefs: &Preferences| quick::make(pid, &ids, None, |k| prefs.get(k)).unwrap();
    prefs.insert(
        port_key(Some(27), "Quick Effect"),
        Preference::Choice("Static".into()),
    );
    prefs.insert(port_key(Some(27), "Color"), Preference::Color([0, 0, 255]));
    assert!(!port_program_changed(
        pid,
        &ids,
        None,
        &original,
        &program(&prefs)
    ));
    prefs.insert(
        port_key(Some(31), "Quick Effect"),
        Preference::Choice("Static".into()),
    );
    prefs.insert(port_key(Some(31), "Color"), Preference::Color([0, 0, 255]));
    assert!(port_program_changed(
        pid,
        &ids,
        None,
        &original,
        &program(&prefs)
    ));
    let crate::studio::Program::Layers(t) = program(&prefs) else {
        panic!("Expected port layers");
    };
    assert_eq!(t.layers.len(), 4);
    assert_eq!(t.layers[0].stops[&0], [255, 0, 0]);
    assert_eq!(t.layers[3].stops[&0], [0, 0, 255]);
}

#[test]
fn kraken_live_color_card_is_single_zone_and_waits_for_a_verified_hub() {
    let p = &PRODUCTS[&oled::RECEIVER];
    let ctx = Context::default();
    let mut app = App::workspace(&ctx);
    app.open_product(p.pid);
    app.load_error = Some("No library I/O in an offscreen test".into());
    let group = groups(&app, p, "Lighting")
        .into_iter()
        .find(|g| g.name == "Effects")
        .unwrap();
    let mut form = Form {
        saved: Preferences::from([
            (
                port_key(None, "Quick Effect"),
                Preference::Choice("Static".into()),
            ),
            (port_key(None, "Color"), Preference::Color([255, 0, 0])),
        ]),
        ..Default::default()
    };
    assert_eq!(zones(p, &form, None, None), [(0, tr("Headset").to_owned())]);
    for connected in [false, true] {
        if connected {
            app.hardware.connected.push(p.pid);
            app.hardware.selected = Some(p.pid);
        }
        let frame = crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
            ui.set_width(360.);
            app.render_group(ui, p, "Lighting", &group, &mut form, true);
        });
        let has_label = |label: &str| {
            frame
                .shapes
                .iter()
                .any(|s| matches!(&s.shape, Shape::Text(t) if t.galley.text() == tr(label)))
        };
        assert!(has_label("Static"));
        assert!(has_label(
            "Connect the device and refresh its lighting controls to start playback."
        ));
        assert!(!has_label(LINK_PORTS));
        assert!(!has_label("Play effect"));
        assert!(form.draft.is_empty() && app.pending.is_none());
    }
}

#[test]
fn wayland_ambient_notice_wraps_and_localizes_without_opening_a_portal() {
    use crate::i18n::Language;
    let ctx = Context::default();
    let previous = Language::current();
    Language::English.activate();
    let english = ambient_notice(true);
    assert!(ambient_notice(false).contains("selected display"));
    for &language in Language::ALL {
        language.activate();
        crate::ui::style::configure_fonts(&ctx);
        let message = ambient_notice(true);
        assert_ne!(message, ambient_notice(false));
        if language != Language::English {
            assert_ne!(message, english, "{language:?}");
        }
        for (width, scale) in [(280., 1.5), (520., 1.)] {
            ctx.set_pixels_per_point(scale);
            let frame = crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
                ui.set_width(width);
                caption(ui, message);
            });
            assert!(
                frame
                    .shapes
                    .iter()
                    .any(|s| matches!(&s.shape, Shape::Text(t)
                    if t.galley.text() == message && t.galley.size().x <= width + 1.)),
                "{language:?} at {width}"
            );
        }
    }
    previous.activate();
}

#[test]
fn only_strip_quick_effects_offer_a_lamp_map() {
    let ctx = Context::default();
    for pid in [strips::USB, strips::WIRELESS, oled::RECEIVER] {
        let p = &PRODUCTS[&pid];
        let saved = Preferences::from([
            (
                port_key(None, "Quick Effect"),
                Preference::Choice("Ambient".into()),
            ),
            (port_key(None, quick::MAP_KEY), Preference::Toggle(true)),
        ]);
        let mut form = Form {
            saved: saved.clone(),
            ..Default::default()
        };
        let ids = zones(p, &form, None, None);
        let mut draw = |events| {
            crate::ui::offscreen_frame(
                &ctx,
                RawInput {
                    events,
                    ..Default::default()
                },
                |ui| {
                    ui.set_width(330.);
                    ui.push_id(pid, |ui| fields(ui, p, &mut form, &ids, None, None));
                },
            )
        };
        super::tests::click_label(&mut draw, tr("Additional effect settings"));
        let frame = draw(vec![]);
        let label = |name| {
            frame.shapes.iter().any(|s| {
                matches!(&s.shape,
            Shape::Text(t) if t.galley.text()==tr(name))
            })
        };
        assert!(label("Screen region"));
        assert_eq!(label(quick::MAP_KEY), pid != oled::RECEIVER);
        assert!(form.draft.is_empty());
        assert_eq!(form.saved, saved);
    }
}

#[test]
fn a_start_press_cannot_follow_changed_wiring_with_identical_light_ids() {
    let ports = strips::Ports {
        physical: [12, 0, 0, 0, 0, 0],
        configured: [0; 6],
    };
    for pid in [strips::USB, strips::WIRELESS] {
        let mut wiring = strips::Wiring::default();
        let strip = wiring.layout(pid, Some(&ports)).unwrap();
        wiring.0[0] = strips::Port {
            fan: true,
            lengths: vec![12],
            ..Default::default()
        };
        let fan = wiring.layout(pid, Some(&ports)).unwrap();
        assert_eq!(strip.all(), fan.all());
        let mut form = Form::default();
        let scope = |form: &Form, layout| mapping_scope(form, &[26], Some(layout));
        let base = scope(&form, &strip);
        form.set(port_key(None, quick::MAP_KEY), Preference::Toggle(true));
        let linked = scope(&form, &strip);
        assert_ne!(base, linked);
        assert_ne!(scope(&form, &fan), linked);
        form.set(port_key(None, LINK_PORTS), Preference::Toggle(false));
        assert_ne!(scope(&form, &strip), linked);
    }
}

#[test]
fn linked_argb_native_value_never_uses_independent_port_settings() {
    let mut prefs = Preferences::from([
        (
            port_key(None, "Quick Effect"),
            Preference::Choice("Static".into()),
        ),
        (port_key(None, "Color"), Preference::Color([1, 2, 3])),
        (port_key(Some(26), "Color"), Preference::Color([4, 5, 6])),
    ]);
    assert_eq!(
        linked_argb_value(|k| prefs.get(k)),
        Some(Value::Effect(1, [1, 2, 3]))
    );
    prefs.insert(port_key(None, LINK_PORTS), Preference::Toggle(false));
    assert_eq!(linked_argb_value(|k| prefs.get(k)), None);
}
