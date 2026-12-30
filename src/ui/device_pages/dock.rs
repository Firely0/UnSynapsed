use super::*;

impl App {
    // Legacy dock profiles use Light rather than catalog Preferences. Keep that
    // storage and transport intact while sharing the current card widgets.
    pub(super) fn dock_lighting_cards(&mut self, ui: &mut Ui) {
        if self.hardware.connected.contains(&DOCK) && !(self.online && self.pid == DOCK) {
            ui.vertical_centered(|ui| {
                let width = ui.available_width().min(600.);
                ui.allocate_ui_with_layout(vec2(width, 0.), Layout::top_down(Align::Min), |ui| {
                    ui.set_width(width);
                    self.standalone_dock_cards(ui);
                });
            });
            return;
        }
        self.dock_light = None;
        let zone = DOCK_ZONE;
        let connected = self.online && route(self.pid).paired().is_some();
        let saved = self.p.lights.get(&zone).copied();
        let read = saved.or_else(|| {
            if connected {
                self.snap.profile.lights.get(&zone).copied()
            } else {
                None
            }
        });
        if connected && read.is_none() {
            ui.vertical_centered(|ui| {
                ui.allocate_ui_with_layout(vec2(ui.available_width().min(600.), 0.), Layout::top_down(Align::Min), |ui| {
                    card(ui, |ui| {
                        heading(ui, tr("BRIGHTNESS"));
                        caption(ui, tr("This zone could not be read. Refresh to retry or create a replacement."));
                        if command(ui, tr("Add unread zone")).clicked() { self.p.lights.insert(zone, Light::for_zone(zone)); }
                    });
                });
            });
            return;
        }
        let mut light = read.unwrap_or_else(|| Light::for_zone(zone));
        let before = light;
        let sleep_label = self.session_power_label();
        let mut add = false;
        let mut studio = false;
        let entry = self.ambient_entry(crate::studio::Output::Dock, route(self.pid).pid);
        let mut ambient = None;
        let mut copy = false;
        let shared = route(self.pid).paired().is_some() && self.has_profile_target(Target::Mouse);
        let width = ui.available_width().min(1220.);
        ui.vertical_centered(|ui| {
            ui.allocate_ui_with_layout(vec2(width, 0.), Layout::top_down(Align::Min), |ui| {
                ui.set_width(width);
                let left = |ui: &mut Ui, light: &mut Light, p: &mut crate::model::LightOptions| {
                    card(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(tr("BRIGHTNESS")).size(15.).color(GREEN));
                            let mut on = !light.disabled;
                            field_switch(ui, &mut on, "");
                            light.disabled = !on;
                        });
                        amount(
                            ui,
                            "dock-brightness",
                            &mut light.level,
                            0..=100,
                            1,
                            "%",
                            !light.disabled,
                        );
                    });
                    card(ui, |ui| {
                        heading(ui, tr("SWITCH OFF LIGHTING"));
                        check_option(ui, &mut p.display, tr("When display is turned off"));
                        check_option(ui, &mut p.idle, tr("When idle for (minutes)"));
                        let mut minutes = p.minutes.max(1);
                        if amount(ui, "dock-idle", &mut minutes, 1..=15, 1, " min", p.idle)
                            || (p.idle && p.minutes == 0)
                        {
                            p.minutes = minutes;
                        }
                        if let Some(label) = sleep_label {
                            check_option(ui, &mut p.sleep_off, tr(label)).on_hover_text(tr(
                                product_page::settings::power_description(label),
                            ));
                        }
                        caption(ui, tr("Lighting rules run while UnSynapsed is open."));
                    });
                };
                // Render sequentially so both columns can edit the same Light.
                let mut right = |app: &mut App, ui: &mut Ui, light: &mut Light| {
                    card(ui, |ui| {
                        heading(ui, tr("EFFECTS"));
                        let mut advanced = usize::from(app.desk.advanced);
                        if let Some(next) = option_strip(
                            ui,
                            &[tr("Quick Effects"), tr("Advanced Effects")],
                            advanced,
                        ) {
                            advanced = next;
                        }
                        ui.add_space(8.);
                        app.desk.advanced = advanced == 1;
                        ambient = entry.filter(|link| link.clicked(ui));
                        if app.desk.advanced {
                            caption(
                                ui,
                                tr("Create custom lighting effects in UnSynapsed Studio."),
                            );
                            app.device_scene_controls(
                                ui,
                                crate::studio::Output::Dock,
                                route(app.pid).pid,
                            );
                            studio = command(ui, tr("Open Studio")).clicked();
                        } else {
                            if light.brightness() == 0 {
                                caption(ui, tr("Turn up brightness to see this effect."));
                            }
                            let selected = tr(if !Light::available(light.effect, true) {
                                "Select…"
                            } else if light.effect == 3 {
                                "Spectrum Cycling"
                            } else {
                                FX.get(light.effect as usize).copied().unwrap_or("Select…")
                            });
                            preset::effect_combo(ui, "dock-effect", selected, |ui| {
                                for (i, name) in FX.iter().enumerate() {
                                    if Light::available(i as u8, true)
                                        && ui
                                            .selectable_value(
                                                &mut light.effect,
                                                i as u8,
                                                tr(if i == 3 { "Spectrum Cycling" } else { name }),
                                            )
                                            .changed()
                                    {
                                        light.random = false;
                                    }
                                }
                            });
                            ui.add_space(6.);
                            // A direct swatch or hex commit must still switch
                            // Spectrum (or any supported effect) to Static.
                            let current = (light.effect == 1).then_some(light.rgb);
                            if let Some(rgb) = preset::static_color(ui, current) {
                                light.effect = 1;
                                light.rgb = rgb;
                                light.random = false;
                            }
                            if Light::available(light.effect, true) {
                                if light.effect == 2 {
                                    check_option(ui, &mut light.random, tr("Random colors"));
                                }
                                if matches!(light.effect, 6 | 9 | 10)
                                    || (light.effect == 2 && !light.random)
                                {
                                    preset::dock_color(ui, "Color", &mut light.rgb);
                                }
                                if matches!(light.effect, 6 | 9 | 10) {
                                    preset::dock_color(ui, "Color 2", &mut light.alt);
                                }
                                if light.effect == 4 {
                                    ui.label(tr("Direction"));
                                    let mut direction = usize::from(light.reverse);
                                    let (r, _) =
                                        ui.allocate_exact_size(vec2(116., 36.), Sense::hover());
                                    segments(
                                        ui,
                                        r,
                                        "dock-wave-direction",
                                        &["←", "→"],
                                        &mut direction,
                                    );
                                    light.reverse = direction == 1;
                                    expandable_subcard(
                                        ui,
                                        "Additional effect settings",
                                        None,
                                        |ui| {
                                            ui.add(
                                                Slider::new(&mut light.speed, 1..=3)
                                                    .text(tr("Speed")),
                                            );
                                        },
                                    );
                                }
                                if light.effect == 10 {
                                    caption(ui, tr("Local playback level · app must stay open"));
                                } else if light.live() {
                                    caption(ui, tr("Live effect · app must stay open"));
                                }
                                if shared && Light::available(light.effect, false) {
                                    copy = ui.link(tr("Copy to mouse and dock zones")).clicked();
                                }
                            }
                        }
                    });
                };
                if width >= 760. {
                    ui.columns(2, |cols| {
                        left(&mut cols[0], &mut light, &mut self.p.options);
                        right(self, &mut cols[1], &mut light);
                    });
                } else {
                    left(ui, &mut light, &mut self.p.options);
                    right(self, ui, &mut light);
                }
                if saved.is_none() {
                    card(ui, |ui| {
                        heading(ui, tr("Device controls"));
                        add = command(ui, tr("Add zone to profile")).clicked();
                    });
                }
            });
        });
        if add || light != before {
            self.p.lights.insert(zone, light);
        }
        if copy {
            for &(id, _) in route(self.pid).model.zones {
                self.desk.dock.lights.insert(id, light);
            }
            self.p.lights.insert(DOCK_ZONE, light);
            self.msg = "Effect copied to mouse and dock zones.".into();
        }
        if let Some(link) = ambient {
            self.follow_ambient_entry(link);
        } else if studio {
            self.open_studio(crate::studio::Output::Dock);
        }
    }
    pub(in crate::ui) fn retain_dock_light(&mut self, scan: &crate::worker::Inventory) {
        if self.dock_light.is_some_and(|(unit, light, _)| {
            scan.arrivals.get(&DOCK) != Some(&unit)
                || !scan.standalone_dock()
                || !light.matches_inventory(scan.dock_slots())
        }) {
            self.dock_light = None;
        }
    }
    fn standalone_dock_cards(&mut self, ui: &mut Ui) {
        let Some(unit) = self.hardware.arrival(DOCK) else {
            self.dock_light = None;
            card(ui, |ui| {
                caption(ui, tr("Refresh the device before changing this setting."));
            });
            return;
        };
        if self.dock_light.is_some_and(|(old, _, _)| old != unit) {
            self.dock_light = None;
        }
        if !self.hardware.allows_lighting(DOCK) {
            self.dock_light = None;
            self.lighting_paused(ui);
            return;
        }
        let mut job = None;
        ui.add_enabled_ui(self.pending.is_none(), |ui| {
            card(ui, |ui| {
                heading(ui, tr("Dock lighting"));
                caption(
                    ui,
                    tr("Refresh reads the stored lighting. Apply saves changes to the dock only."),
                );
                if command(ui, tr("Refresh")).clicked() {
                    job = Some(Job::DockLight(unit, None));
                }
            });
            if let Some((_, before, mut light)) = self.dock_light {
                card(ui, |ui| {
                    let header = CardHeaderSwitch::reserve(ui, tr("BRIGHTNESS"), None);
                    let mut on = light.brightness() != 0;
                    if header.show(ui, &mut on, tr("BRIGHTNESS")).changed() {
                        light.disabled = !on;
                        if on && light.level == 0 {
                            light.level = Light::for_zone(DOCK_ZONE).level;
                        }
                    }
                    amount(
                        ui,
                        "standalone-dock-level",
                        &mut light.level,
                        0..=100,
                        1,
                        "%",
                        on,
                    );
                });
                card(ui, |ui| {
                    heading(ui, tr("EFFECTS"));
                    if light.brightness() == 0 {
                        caption(ui, tr("Turn up brightness to see this effect."));
                    }
                    let label = |effect| {
                        tr(if effect == 3 {
                            "Spectrum Cycling"
                        } else {
                            FX.get(effect as usize).copied().unwrap_or("Select…")
                        })
                    };
                    preset::effect_combo(ui, "standalone-dock-effect", label(light.effect), |ui| {
                        for effect in [1u8, 2, 3, 4, 6] {
                            if ui
                                .selectable_value(&mut light.effect, effect, label(effect))
                                .changed()
                            {
                                light.random = false;
                            }
                        }
                    });
                    ui.add_space(6.);
                    if light.effect == 2 {
                        check_option(ui, &mut light.random, tr("Random colors"));
                    }
                    if matches!(light.effect, 1 | 6) || (light.effect == 2 && !light.random) {
                        preset::dock_color(ui, "Color", &mut light.rgb);
                    }
                    if light.effect == 6 {
                        preset::dock_color(ui, "Color 2", &mut light.alt);
                    }
                    if light.effect == 4 {
                        ui.label(tr("Direction"));
                        let mut direction = usize::from(light.reverse);
                        let (r, _) = ui.allocate_exact_size(vec2(116., 36.), Sense::hover());
                        segments(
                            ui,
                            r,
                            "standalone-wave-direction",
                            &["←", "→"],
                            &mut direction,
                        );
                        light.reverse = direction == 1;
                        ui.add(Slider::new(&mut light.speed, 1..=3).text(tr("Speed")));
                    }
                    ui.add_space(8.);
                    if primary(
                        ui,
                        tr("Apply"),
                        !light.matches_device(&before.light) && matches!(light.effect, 1..=4 | 6),
                    ) {
                        job = Some(Job::DockLight(unit, Some((before, light))));
                    }
                });
                self.dock_light = Some((unit, before, light));
            }
        });
        if let Some(job) = job {
            self.send(job);
        }
    }
}

#[test]
fn standalone_dock_drafts_stay_out_of_profiles_and_follow_one_arrival() -> anyhow::Result<()> {
    use crate::{catalog::units::Unit, worker::Inventory};
    let ctx = Context::default();
    let mut app = App::workspace(&ctx);
    let unit = Unit::new(DOCK, b"dock", 1);
    let mut dock = unsynapsed_engine::simulation::dock([2, 1, 0, 0xe3, 0, 255, 255]);
    let mut scan = Inventory {
        usb: vec![DOCK, DONGLE],
        arrivals: [(DOCK, unit), (DONGLE, Unit::new(DONGLE, b"mouse", 1))].into(),
        radios: [(0xe3, DOCK)].into(),
        receiver_slots: [(DOCK, crate::pairing::Inventory::read(&mut dock)?)].into(),
        ..Default::default()
    };
    app.hardware.refresh(Ok(scan.clone()), true);
    app.page = Screen::DockLighting;
    app.pid = DONGLE;
    app.online = true;
    let mouse = app.p.clone();
    let saved = app.desk.dock.clone();
    let old = dock.standalone_dock_light(None, || false)?;
    let light = Light {
        effect: 1,
        ..old.light
    };
    let current = dock.standalone_dock_light(Some((old, light)), || true)?;
    let draft = Light {
        effect: 6,
        ..current.light
    };
    app.dock_light = Some((unit, current, draft));
    for &language in Language::ALL {
        language.activate();
        configure(&ctx);
        for width in [480., 1280.] {
            let bounds = Rect::from_min_size(Pos2::ZERO, vec2(width, 900.));
            let frame = offscreen_frame(
                &ctx,
                RawInput {
                    screen_rect: Some(bounds),
                    ..Default::default()
                },
                |ui| app.lights(ui),
            );
            let mut labels = Vec::new();
            for shape in &frame.shapes {
                if let Shape::Text(label) = &shape.shape {
                    let text = label.galley.text();
                    if text == tr("Refresh") || text == tr("Apply") {
                        assert!(!label.galley.elided);
                        assert!(bounds.contains_rect(label.visual_bounding_rect()));
                    }
                    labels.push(text);
                }
            }
            assert!(labels.contains(&tr("Refresh")), "{language:?} {labels:?}");
            assert!(labels.contains(&tr("Apply")), "{language:?} {labels:?}");
            assert!(!labels.contains(&tr("SWITCH OFF LIGHTING")));
        }
    }
    Language::English.activate();
    assert!(app.pending.is_none() && !app.writes.in_progress());
    assert_eq!(app.p, mouse);
    assert_eq!(app.desk.dock, saved);
    app.retain_dock_light(&scan);
    assert_eq!(app.dock_light, Some((unit, current, draft)));
    // The Basilisk leaves the dock. A separate active Naga stays on its
    // own receiver and no longer shares the old dock-lighting review.
    scan.radios.clear();
    scan.receiver_slots.insert(
        DOCK,
        crate::pairing::Inventory::read(&mut unsynapsed_engine::simulation::dock([
            2, 0, 255, 255, 0, 255, 255,
        ]))?,
    );
    app.retain_dock_light(&scan);
    app.hardware.refresh(Ok(scan.clone()), false);
    assert!(app.dock_light.is_none());
    assert!(app.online && app.pid == DONGLE);
    assert_eq!(app.hardware.arrival(DOCK), Some(unit));
    assert_eq!(
        app.hardware.arrival(DONGLE),
        scan.arrivals.get(&DONGLE).copied()
    );
    assert!(!app.hardware.connected.contains(&0xe3));
    app.dock_light = Some((unit, current, draft));
    scan.receiver_slots
        .insert(DOCK, crate::pairing::Inventory::read(&mut dock)?);
    scan.arrivals.insert(DOCK, Unit::new(DOCK, b"dock", 2));
    app.retain_dock_light(&scan);
    assert!(app.dock_light.is_none());
    assert!(app.pending.is_none() && !app.writes.in_progress());
    Ok(())
}
