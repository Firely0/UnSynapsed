use super::*;

impl App {
    // Legacy dock profiles use Light rather than catalog Preferences. Keep that
    // storage and transport intact while sharing the current card widgets.
    pub(super) fn dock_lighting_cards(&mut self, ui: &mut Ui) {
        if self.hardware.connected.contains(&DOCK)
            && !(self.online && route(self.pid).paired().is_some())
        {
            self.standalone_dock_cards(ui);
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
        let mut add = false;
        let mut studio = false;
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
                        software_heading(ui, tr("SWITCH OFF LIGHTING"));
                        check_option(ui, &mut p.display, tr("When display is turned off"));
                        check_option(ui, &mut p.idle, tr("When idle for (minutes)"));
                        let mut minutes = p.minutes.max(1);
                        if amount(ui, "dock-idle", &mut minutes, 1..=15, 1, " min", p.idle)
                            || (p.idle && p.minutes == 0)
                        {
                            p.minutes = minutes;
                        }
                    });
                };
                // Render sequentially so both columns can edit the same Light.
                let mut right = |ui: &mut Ui, light: &mut Light| {
                    card(ui, |ui| {
                        heading(ui, tr("EFFECTS"));
                        let mut advanced = usize::from(self.desk.advanced);
                        let (r, _) = ui.allocate_exact_size(
                            vec2(ui.available_width().min(272.), 36.),
                            Sense::hover(),
                        );
                        segments(
                            ui,
                            r,
                            "dock-fx-mode",
                            &[tr("Quick Effects"), tr("Advanced Effects")],
                            &mut advanced,
                        );
                        self.desk.advanced = advanced == 1;
                        if self.desk.advanced {
                            caption(
                                ui,
                                tr("Create custom lighting effects in UnSynapsed Studio."),
                            );
                            studio = command(ui, tr("Open Studio")).clicked();
                        } else {
                            caption(
                                ui,
                                if light.brightness() == 0 {
                                    tr("Turn up brightness to see this effect.")
                                } else {
                                    tr("Quick Effects update the dock.")
                                },
                            );
                            ComboBox::from_id_salt("dock-effect")
                                .width(ui.available_width().min(150.))
                                .selected_text(tr(if !Light::available(light.effect, true) {
                                    "Select…"
                                } else if light.effect == 3 {
                                    "Spectrum Cycling"
                                } else {
                                    FX.get(light.effect as usize).copied().unwrap_or("Select…")
                                }))
                                .show_ui(ui, |ui| {
                                    for (i, name) in FX.iter().enumerate() {
                                        if Light::available(i as u8, true)
                                            && ui
                                                .selectable_value(
                                                    &mut light.effect,
                                                    i as u8,
                                                    tr(if i == 3 {
                                                        "Spectrum Cycling"
                                                    } else {
                                                        name
                                                    }),
                                                )
                                                .changed()
                                        {
                                            light.random = false;
                                        }
                                    }
                                });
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
                                    ui.collapsing(tr("Additional effect settings"), |ui| {
                                        ui.add(
                                            Slider::new(&mut light.speed, 1..=3).text(tr("Speed")),
                                        );
                                    });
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
                        right(&mut cols[1], &mut light);
                    });
                } else {
                    left(ui, &mut light, &mut self.p.options);
                    right(ui, &mut light);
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
        if studio {
            self.open_studio(crate::studio::Output::Dock);
        }
    }
    fn standalone_dock_cards(&mut self, ui: &mut Ui) {
        let Some(unit) = self.hardware.arrival(DOCK) else {
            self.dock_light = None;
            caption(ui, tr("Refresh the device before changing this setting."));
            return;
        };
        if self.dock_light.is_some_and(|(old, _, _)| old != unit) {
            self.dock_light = None;
        }
        let mut job = None;
        ui.add_enabled_ui(self.pending.is_none(), |ui| {
            if command(ui, tr("Refresh")).clicked() {
                job = Some(Job::DockLight(unit, None));
            }
            if let Some((_, before, mut light)) = self.dock_light {
                card(ui, |ui| {
                    heading(ui, tr("BRIGHTNESS"));
                    let mut on = light.brightness() != 0;
                    if field_switch(ui, &mut on, "").changed() {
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
                    ComboBox::from_id_salt("standalone-dock-effect")
                        .selected_text(tr(FX
                            .get(light.effect as usize)
                            .copied()
                            .unwrap_or("Select…")))
                        .show_ui(ui, |ui| {
                            for effect in [1u8, 2, 3, 4, 6] {
                                if ui
                                    .selectable_value(
                                        &mut light.effect,
                                        effect,
                                        tr(FX[effect as usize]),
                                    )
                                    .changed()
                                {
                                    light.random = false;
                                }
                            }
                        });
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
                    if ui
                        .add_enabled(
                            !light.matches_device(&before.light)
                                && matches!(light.effect, 1..=4 | 6),
                            Button::new(tr("Apply")),
                        )
                        .clicked()
                    {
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
