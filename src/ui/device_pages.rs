use super::*;

fn rates(ui: &mut Ui, o: Pos2, selected: &mut u16, supported: &[u16], smart: bool) -> bool {
    let mut row = child(ui, rect(o, 0., 0., 520., 32.), ("polling-rates", smart));
    if let Some(hz) = hardware::rate_choices(&mut row, supported, u16::MAX, Some(*selected)) {
        let reselected = *selected == hz;
        *selected = hz;
        return reselected;
    }
    false
}
fn surface(ui: &mut Ui, height: f32) -> Pos2 {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    r.center_top() - vec2(610., -20.)
}
impl App {
    pub(super) fn reported_rate(&self) -> String {
        let rate = |value: Option<u16>| {
            value.map_or_else(|| "unknown".to_string(), |hz| format!("{hz} Hz"))
        };
        let mut status = format!("Device reports {}", rate(self.snap.hz));
        if route(self.pid)
            .via(self.hardware.radios.get(&self.pid).copied())
            .receiver_polling()
            && self.snap.slot != 0
        {
            status.push_str(&format!(
                "   •   Slot {} saved rate {}",
                self.snap.slot,
                rate(self.snap.stored_hz)
            ));
        }
        status
    }

    pub(super) fn sensor(&mut self, ui: &mut Ui) {
        let route = route(self.pid);
        let supported = self.hardware.mouse_rates(self.pid);
        let h = sensitivity::height(&self.p);
        let o = surface(ui, 770_f32.max(h + 40.));
        let ruler = sensitivity::Ruler::for_route(route);
        sensitivity::panel(ui, o, &mut self.p, ruler);
        let a = o + vec2(620., 0.);
        panel_at(
            ui,
            rect(a, 0., 0., 600., 301.),
            "POLLING RATE",
            "Smart polling runs while UnSynapsed is open. Use Linked Games for the application filter and … for all rates.",
        );
        label_at(
            ui,
            a,
            40.,
            80.,
            if self.hardware.rate_limit(self.pid) == 1000 {
                "Two devices share this dock. The limit is 1,000 Hz."
            } else {
                "The frequency (Hz) of data updates in a second."
            },
        );
        if rates(
            ui,
            a + vec2(40., 99.),
            self.p.edit_rate(self.pid, false),
            supported,
            false,
        ) {
            self.reselect_rate();
        }
        if self.online {
            label_at(ui, a, 40., 146., self.reported_rate());
        }
        let a = a + vec2(0., 36.);
        text(
            ui,
            a + vec2(40., 159.),
            Align2::LEFT_CENTER,
            "SMART POLLING RATE SWITCHER",
            13.,
            INK,
        );
        toggle(ui, a + vec2(255., 149.), "smart", &mut self.p.smart);
        label_at(
            ui,
            a,
            40.,
            188.,
            "Change the polling rate when running games in full screen mode.",
        );
        if self.p.smart {
            rates(
                ui,
                a + vec2(40., 208.),
                self.p.edit_rate(self.pid, true),
                supported,
                true,
            );
        }
        let a = a + vec2(0., 285.);
        panel_at(
            ui,
            rect(a, 0., 0., 600., 235.),
            "SENSITIVITY MATCHER",
            "Enter a known DPI or compare two mouse movements over the same marked distance.",
        );
        let mut sub = child(ui, rect(a, 40., 68., 520., 155.), "matcher-card");
        self.matcher_controls(&mut sub, None);
        let a = a + vec2(0., 255.);
        panel_at(
            ui,
            rect(a, 0., 0., 600., 146.),
            "MOUSE PROPERTIES",
            "Open the operating system’s mouse preferences.",
        );
        self.properties_icon(ui, a + vec2(62., 94.));
        let pane = crate::launcher::properties::Pane::Mouse;
        if link_at(ui, a + vec2(104., 94.), pane.label())
            && let Err(e) = pane.open()
        {
            self.info(format!("Could not open mouse settings. {e}"))
        }
    }
    pub(super) fn properties_icon(&mut self, ui: &Ui, center: Pos2) {
        if cfg!(windows) {
            for i in 0..4 {
                let at = center - vec2(22., 22.) + vec2((i % 2) as f32 * 23., (i / 2) as f32 * 23.);
                ui.painter()
                    .rect_filled(Rect::from_min_size(at, Vec2::splat(21.)), 0, INK);
            }
        } else {
            self.artwork.symbol(ui, "gear", center, 39.);
        }
    }
    pub(super) fn power(&mut self, ui: &mut Ui) {
        let o = surface(ui, 418.);
        panel_at(
            ui,
            rect(o, 0., 0., 600., 193.),
            "WIRELESS POWER SAVING",
            "The sleep delay is stored on the mouse in seconds.",
        );
        label_at(ui, o, 40., 80., "Enter sleep mode if idle for (minutes)");
        let mut minutes = (self.p.sleep / 60) as u8;
        slider(
            ui,
            o + vec2(40., 99.),
            520.,
            "sleep",
            &mut minutes,
            1..=15,
            true,
        );
        if minutes != (self.p.sleep / 60) as u8 {
            self.p.sleep = u16::from(minutes) * 60;
        }
        let a = o + vec2(620., 0.);
        panel_at(
            ui,
            rect(a, 0., 0., 600., 193.),
            "LOW POWER MODE",
            "Set the stored battery threshold in 5% increments.",
        );
        label_at(
            ui,
            a,
            40.,
            80.,
            "When wireless, enter Low Power Mode if the battery level is below (%)",
        );
        slider(
            ui,
            a + vec2(40., 99.),
            520.,
            "threshold",
            &mut self.p.low,
            5..=100,
            true,
        );
        let cap = a + vec2(0., 213.);
        panel_at(
            ui,
            rect(cap, 0., 0., 600., 158.),
            "POLLING CAP",
            "Reduce polling on battery while UnSynapsed is running. Charging suspends the cap.",
        );
        toggle(ui, cap + vec2(153., 33.), "eco", &mut self.p.eco);
        let info = "Reduce polling at the low battery threshold while on battery.";
        label_at(ui, cap, 40., 80., info);
        if self.p.eco {
            rates(
                ui,
                cap + vec2(40., 103.),
                &mut self.p.eco_hz,
                self.hardware.mouse_rates(self.pid),
                false,
            );
        }
    }
    pub(super) fn lighting_paused(&mut self, ui: &mut Ui) {
        ui.add_space(18.);
        card(ui, |ui| {
            heading(ui, "Device lighting");
            caption(
                ui,
                "UnSynapsed is leaving device lighting to other apps. Enable Manage device lighting to use these controls.",
            );
            if command(ui, "Open device lighting settings").clicked() {
                self.go(Screen::Settings);
            }
        });
    }
    // Legacy dock profiles use Light rather than catalog Preferences. Keep that
    // storage and transport intact while sharing the current card widgets.
    fn dock_lighting_cards(&mut self, ui: &mut Ui) {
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
                        heading(ui, "BRIGHTNESS");
                        caption(ui, "This zone could not be read. Refresh to retry or create a replacement.");
                        if command(ui, "Add unread zone").clicked() { self.p.lights.insert(zone, Light::for_zone(zone)); }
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
                            ui.label(RichText::new("BRIGHTNESS").size(15.).color(GREEN));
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
                        heading(ui, "SWITCH OFF LIGHTING");
                        check_option(ui, &mut p.display, "When display is turned off");
                        check_option(ui, &mut p.idle, "When idle for (minutes)");
                        let mut minutes = p.minutes.max(1);
                        if amount(ui, "dock-idle", &mut minutes, 1..=15, 1, " min", p.idle)
                            || (p.idle && p.minutes == 0)
                        {
                            p.minutes = minutes;
                        }
                        caption(ui, "Lighting rules run while UnSynapsed is open.");
                    });
                };
                // Render sequentially so both columns can edit the same Light.
                let mut right = |ui: &mut Ui, light: &mut Light| {
                    card(ui, |ui| {
                        heading(ui, "EFFECTS");
                        let mut advanced = usize::from(self.desk.advanced);
                        let (r, _) = ui.allocate_exact_size(
                            vec2(ui.available_width().min(272.), 36.),
                            Sense::hover(),
                        );
                        segments(
                            ui,
                            r,
                            "dock-fx-mode",
                            &["Quick Effects", "Advanced Effects"],
                            &mut advanced,
                        );
                        self.desk.advanced = advanced == 1;
                        if self.desk.advanced {
                            caption(
                                ui,
                                "Create custom lighting effects using UnSynapsed Studio.",
                            );
                            studio = command(ui, "Open Studio").clicked();
                        } else {
                            caption(ui, "Quick Effects update the dock.");
                            ComboBox::from_id_salt("dock-effect")
                                .width(ui.available_width().min(150.))
                                .selected_text(if !Light::available(light.effect, true) {
                                    "Select…"
                                } else if light.effect == 3 {
                                    "Spectrum Cycling"
                                } else {
                                    FX.get(light.effect as usize).copied().unwrap_or("Select…")
                                })
                                .show_ui(ui, |ui| {
                                    for (i, name) in FX.iter().enumerate() {
                                        if Light::available(i as u8, true) {
                                            if ui
                                                .selectable_value(
                                                    &mut light.effect,
                                                    i as u8,
                                                    if i == 3 { "Spectrum Cycling" } else { *name },
                                                )
                                                .changed()
                                            {
                                                light.random = false;
                                            }
                                        }
                                    }
                                });
                            if Light::available(light.effect, true) {
                                if light.effect == 2 {
                                    check_option(ui, &mut light.random, "Random colors");
                                }
                                if matches!(light.effect, 1 | 6 | 9 | 10)
                                    || (light.effect == 2 && !light.random)
                                {
                                    preset::dock_color(ui, "Color", &mut light.rgb);
                                }
                                if matches!(light.effect, 6 | 9 | 10) {
                                    preset::dock_color(ui, "Color 2", &mut light.alt);
                                }
                                if light.effect == 4 {
                                    ui.label("Direction");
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
                                    ui.collapsing("Additional effect settings", |ui| {
                                        ui.add(Slider::new(&mut light.speed, 1..=3).text("Speed"));
                                    });
                                }
                                if light.live() {
                                    caption(ui, "Live effect · app must stay open");
                                }
                                if shared && Light::available(light.effect, false) {
                                    copy = ui.link("Copy to mouse and dock zones").clicked();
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
                        heading(ui, "DEVICE CONTROLS");
                        add = command(ui, "Add zone to profile").clicked();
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

    pub(super) fn lights(&mut self, ui: &mut Ui) {
        if self.hardware.lighting_disabled {
            self.lighting_paused(ui);
            return;
        }
        if self.page == Screen::DockLighting {
            self.dock_lighting_cards(ui);
            return;
        }
        let o = surface(ui, 616.);
        let dock = self.page == Screen::DockLighting;
        let zone = if dock { DOCK_ZONE } else { self.zone };
        let connected = self.online && (!dock || route(self.pid).paired().is_some());
        // An offline editor can have a default dock route without any paired
        // hardware or saved profile on the other end.
        let shared = route(self.pid).paired().is_some()
            && self.has_profile_target(if dock { Target::Mouse } else { Target::Dock });
        let mut l = self.p.lights.get(&zone).copied();
        if connected && l.is_none() {
            l = self.snap.profile.lights.get(&zone).copied();
            if l.is_none() {
                panel_at(
                    ui,
                    rect(o, 0., 0., 600., 167.),
                    "BRIGHTNESS",
                    "This zone could not be read. Refresh to retry or create a replacement.",
                );
                let mut sub = child(ui, rect(o, 40., 67., 526., 90.), "unread-zone");
                if !dock {
                    sub.horizontal_wrapped(|ui| {
                        for &(k, name) in route(self.pid).model.zones {
                            ui.selectable_value(&mut self.zone, k, name);
                        }
                    });
                }
                if command(&mut sub, "Add unread zone").clicked() {
                    self.p.lights.insert(zone, Light::for_zone(zone));
                }
                return;
            }
        }
        let mut l = l.unwrap_or_else(|| Light::for_zone(zone));
        let before = l;
        let mut on = !l.disabled;
        panel_at(
            ui,
            rect(o, 0., 0., 600., 167.),
            "BRIGHTNESS",
            if dock {
                "Adjust the brightness of the dock."
            } else {
                "Choose a mouse zone under … or Advanced Effects."
            },
        );
        toggle(ui, o + vec2(140., 33.), "brightness", &mut on);
        l.disabled = !on;
        slider(
            ui,
            o + vec2(40., 73.),
            520.,
            "brightness-level",
            &mut l.level,
            0..=100,
            on,
        );
        let a = o + vec2(0., 187.);
        panel_at(
            ui,
            rect(a, 0., 0., 600., 224.),
            "SWITCH OFF LIGHTING",
            "Display and idle detection run while UnSynapsed is open.",
        );
        let p = &mut self.p.options;
        check(
            ui,
            a + vec2(40., 72.),
            "When display is turned Off",
            &mut p.display,
        );
        check(
            ui,
            a + vec2(40., 102.),
            "When idle for (minutes)",
            &mut p.idle,
        );
        let mut minutes = p.minutes.max(1);
        slider(
            ui,
            a + vec2(70., 130.),
            490.,
            "idle",
            &mut minutes,
            1..=15,
            p.idle,
        );
        if minutes != p.minutes.max(1) || (p.idle && p.minutes == 0) {
            p.minutes = minutes;
        }
        if p.display || p.idle {
            label_at(
                ui,
                a,
                40.,
                207.,
                "Automatic brightness runs while UnSynapsed is open.",
            );
        }
        let a = o + vec2(620., 0.);
        panel_at(
            ui,
            rect(a, 0., 0., 600., 350.),
            "EFFECTS",
            if dock {
                "Choose a lighting effect for the dock."
            } else {
                "Effects are stored per zone. Use Advanced Effects to choose a zone."
            },
        );
        let mut advanced = usize::from(self.desk.advanced);
        segments(
            ui,
            rect(a, 40., 72., 272., 36.),
            "fx-mode",
            &["Quick Effects", "Advanced Effects"],
            &mut advanced,
        );
        self.desk.advanced = advanced == 1;
        let mut open_studio = false;
        if self.desk.advanced {
            let mut sub = child(ui, rect(a, 40., 118., 516., 68.), "zones");
            sub.horizontal_wrapped(|ui| {
                open_studio = command(ui, "Open Studio").clicked();
                if dock {
                    ui.label(route(DOCK).name);
                } else {
                    for &(k, name) in route(self.pid).model.zones {
                        ui.selectable_value(&mut self.zone, k, name);
                    }
                }
            });
        } else {
            label_at(
                ui,
                a,
                40.,
                136.,
                if dock {
                    "Quick Effects update the dock."
                } else {
                    "Quick Effects update all mouse zones. Use Advanced for one zone."
                },
            );
            if shared {
                label_at(
                    ui,
                    a,
                    40.,
                    153.,
                    "Copy a lighting effect to update the mouse and dock together.",
                );
            }
        }
        let mut sub = child(ui, rect(a, 40., 182., 150., 31.), "effects");
        ComboBox::from_id_salt("effect")
            .width(150.)
            .selected_text(FX[l.effect as usize])
            .show_ui(&mut sub, |ui| {
                for (i, s) in FX.iter().enumerate() {
                    if !Light::available(i as u8, dock) {
                        continue;
                    }
                    if ui.selectable_value(&mut l.effect, i as u8, *s).changed() {
                        l.random = false;
                    }
                }
            });
        let c = a + vec2(223., 196.);
        for i in 0..30 {
            let d = Vec2::angled(i as f32 * std::f32::consts::TAU / 30.);
            line(
                ui,
                c + d * 8.,
                c + d * 12.,
                Color32::from(ecolor::Hsva::new(i as f32 / 30., 1., 1., 1.)),
            );
        }
        let both = shared && Light::available(l.effect, !dock);
        if (!dock || both)
            && link_at(
                ui,
                a + vec2(246., 196.),
                if both {
                    "Copy to mouse and dock zones"
                } else {
                    "Copy to mouse zones"
                },
            )
        {
            for &(id, _) in route(self.pid).model.zones {
                if dock {
                    self.desk.dock.lights.insert(id, l);
                } else {
                    self.p.lights.insert(id, l);
                }
            }
            if both {
                if dock {
                    self.p.lights.insert(DOCK_ZONE, l);
                } else {
                    self.desk.dock.lights.insert(DOCK_ZONE, l);
                }
            }
            self.msg = if both {
                "Effect copied to mouse and dock zones."
            } else {
                "Effect copied to mouse zones."
            }
            .into();
        }
        let mut strip = child(
            ui,
            rect(a, 40., 223., 520., 36.),
            (
                "solid",
                self.pid,
                self.snap.slot,
                zone,
                &self.p.name,
                self.desk.advanced,
            ),
        );
        let quick_mouse = !dock && !self.desk.advanced;
        // The last advanced zone can already have the requested color,
        // while other zones still need it. Only mark a shared color active
        // when all the target zones agree.
        let uniform = !quick_mouse
            || self
                .p
                .lights
                .iter()
                .all(|(&id, light)| id == DOCK_ZONE || light.matches_effect(&l));
        let solid = preset::static_color(&mut strip, (uniform && l.effect == 1).then_some(l.rgb));
        if let Some(rgb) = solid {
            l.effect = 1;
            l.rgb = rgb;
            l.random = false;
        }
        if matches!(l.effect, 2 | 5 | 6 | 9 | 10) {
            label_at(ui, a, 40., 276., "Color");
        } else if l.disabled || l.level == 0 {
            label_at(ui, a, 40., 287., "Turn up brightness to see this color.");
        }
        let mut sub = child(ui, rect(a, 40., 292., 535., 42.), "colors");
        sub.horizontal(|ui| {
            if matches!(l.effect, 2 | 5 | 6 | 9 | 10) {
                if l.effect == 2 {
                    ui.checkbox(&mut l.random, "Random colors");
                }
                if l.effect != 2 || !l.random {
                    ui.color_edit_button_srgb(&mut l.rgb);
                }
            }
            if matches!(l.effect, 6 | 9 | 10) {
                ui.label("Second color");
                ui.color_edit_button_srgb(&mut l.alt);
            }
            if matches!(l.effect, 4 | 5) {
                ui.add(Slider::new(&mut l.speed, 1..=3).text("Speed"));
                if l.effect == 4 {
                    ui.checkbox(&mut l.reverse, "Reverse");
                }
            }
            if l.live() {
                ui.label(if l.effect == 10 {
                    "Local playback level · app must stay open"
                } else {
                    "Live effect · app must stay open"
                });
            }
            if !self.p.lights.contains_key(&zone) && ui.button("Add zone to profile").clicked() {
                self.p.lights.insert(zone, l);
            }
        });
        if l != before || solid.is_some() {
            if quick_mouse {
                for (&id, light) in &mut self.p.lights {
                    if id == DOCK_ZONE {
                        continue;
                    }
                    if l.disabled != before.disabled {
                        light.disabled = l.disabled;
                    }
                    if l.level != before.level {
                        light.level = l.level;
                    }
                    if let Some(rgb) = solid {
                        light.effect = 1;
                        light.rgb = rgb;
                        light.random = false;
                    } else if (l.effect, l.rgb, l.alt, l.speed, l.reverse, l.random)
                        != (
                            before.effect,
                            before.rgb,
                            before.alt,
                            before.speed,
                            before.reverse,
                            before.random,
                        )
                    {
                        *light = Light {
                            level: light.level,
                            disabled: light.disabled,
                            ..l
                        };
                    }
                }
            }
            self.p.lights.insert(zone, l);
        }
        if !dock {
            let a = a + vec2(0., 370.);
            panel_at(
                ui,
                rect(a, 0., 0., 600., 207.),
                "SMART DIMMING",
                "Applies a temporary brightness reduction on wireless connections during pointer movement.",
            );
            if on {
                toggle(ui, a + vec2(169., 33.), "dimming", &mut p.dim);
            } else {
                label_at(ui, a, 182., 34., "Brightness off");
            }
            label_at(
                ui,
                a,
                40.,
                80.,
                if self.snap.native_dim.is_some() {
                    "Dim the mouse during wireless use with its onboard sensor."
                } else {
                    "Local fallback uses pointer movement while UnSynapsed is running."
                },
            );
            selectable_segments(
                ui,
                rect(a, 40., 109., 166., 36.),
                "percent",
                &["0%", "25%", "50%"],
                &mut p.percent,
                |_| on && p.dim,
            );
            text(
                ui,
                a + vec2(40., 169.),
                Align2::LEFT_CENTER,
                if p.dim {
                    "Normal brightness returns after 3 seconds without pointer movement."
                } else {
                    "The lighting will revert to normal brightness after 3 seconds of inactivity."
                },
                14.,
                SOFT,
            );
        }
        if open_studio {
            self.open_studio(if dock {
                crate::studio::Output::Dock
            } else {
                crate::studio::Output::Mouse
            });
        }
    }

    pub(super) fn calibration(&mut self, ui: &mut Ui) {
        let o = surface(ui, 545.);
        if !self.desk.banner_closed {
            let r = rect(o, -10., -10., 1240., 114.);
            ui.painter().rect_filled(r, 5, Color32::from_gray(45));
            text(
                ui,
                r.center_top() + vec2(0., 36.),
                Align2::CENTER_CENTER,
                "MOUSE MAT SURFACE CALIBRATION",
                25.,
                GREEN,
            );
            for (y, t) in [
                (
                    68.,
                    "Your Razer gaming mouse delivers immensely accurate tracking straight out of the box. To experience another level of precision, set a tracking distance and use Asymmetric Cut-Off to",
                ),
                (
                    85.,
                    "dynamically adjust its lift-off and landing distance across every surface.",
                ),
            ] {
                text(
                    ui,
                    r.center_top() + vec2(0., y),
                    Align2::CENTER_CENTER,
                    t,
                    14.,
                    INK,
                );
            }
            let c = r.right_top() + vec2(-19., 19.);
            text(ui, c, Align2::CENTER_CENTER, "×", 26., INK);
            if hit(ui, Rect::from_center_size(c, Vec2::splat(30.)), "dismiss").clicked() {
                self.desk.banner_closed = true;
            }
        }
        let a = o + vec2(310., if self.desk.banner_closed { 0. } else { 134. });
        panel_at(
            ui,
            rect(a, 0., 0., 600., 361.),
            "SMART TRACKING",
            "Choose a tracking distance and save the calibration. The sensor is checked again after writing.",
        );
        label_at(
            ui,
            a,
            40.,
            80.,
            "Set a single cut off point to your preferred distance regardless of the surface it is",
        );
        label_at(ui, a, 40., 97., "placed on.");
        let mut asymmetric = self.p.tracking.asymmetric;
        check(
            ui,
            a + vec2(40., 125.),
            "Enable Asymmetric Cut-off",
            &mut asymmetric,
        );
        self.p.switch_tracking(asymmetric);
        let v = &mut self.p.tracking;
        let initial = v.clone();
        *v = v.canonical();
        if v.asymmetric {
            let [mut lift, mut land] = v.rails();
            label_at(ui, a, 40., 160., "LIFT-OFF DISTANCE");
            slider(
                ui,
                a + vec2(40., 172.),
                520.,
                "lift",
                &mut lift,
                2..=26,
                true,
            );
            v.set_rails(lift, land);
            land = v.rails()[1];
            label_at(ui, a, 40., 246., "LANDING DISTANCE");
            slider(
                ui,
                a + vec2(40., 257.),
                520.,
                "land",
                &mut land,
                1..=25,
                true,
            );
            v.set_rails(lift, land);
        } else {
            let mut lift = f32::from(v.lift) / 100.;
            label_at(ui, a, 40., 186., "TRACKING DISTANCE");
            if rail(
                ui,
                rect(a, 40., 203., 520., 20.),
                "lift",
                &mut lift,
                2.,
                true,
            ) {
                v.lift = (lift * 2.).round() as u8 * 50;
            }
            for (x, t) in [(54., "LOW"), (300., "MEDIUM"), (543., "HIGH")] {
                text(ui, a + vec2(x, 235.), Align2::CENTER_CENTER, t, 14., INK);
            }
            if link_at(ui, a + vec2(40., 271.), "RESET") {
                *v = Tracking::default();
            }
        }
        *v = v.canonical();
        self.p.has_tracking |= *v != initial;
        let staged = v.canonical();
        let old = self.snap.tracking.as_ref();
        let message = match old {
            Some(now) if self.online => format!(
                "On mouse  ·  {}     /     Selected  ·  {}",
                now.label(),
                staged.label()
            ),
            _ => format!("{}  ·  Read the sensor to save calibration", staged.label()),
        };
        label_at(ui, a, 40., 339., &message);
        if let Some(before) = old.filter(|_| self.online) {
            if self.ready() && link_at(ui, a + vec2(393., 42.), "Read sensor") {
                self.send(Job::ReadTracking);
                return;
            }
            if *before != staged && self.ready() && link_at(ui, a + vec2(493., 42.), "SAVE") {
                if self.mouse_preview() && !self.live_mouse() {
                    if self.save_profile_tracking() {
                        self.msg = "Saved calibration to the local preview.".into();
                    }
                } else {
                    self.confirmation = Some(Job::Tracking(self.pid, before.clone(), staged));
                }
            }
        } else if self.pending.is_none() && link_at(ui, a + vec2(423., 42.), "Read sensor") {
            self.send(if self.online {
                Job::ReadTracking
            } else {
                Job::Open(0)
            });
        }
    }
    pub(super) fn options(&mut self, ctx: &Context) {
        self.match_dpi(ctx);
        if self.desk.more {
            let m = Modal::new(Id::new("device-options")).show(ctx, |ui| {
                ui.set_width(410.);
                heading(ui, "Device options");
                if self.page == Screen::Performance {
                    sensitivity::options(ui, &mut self.p);
                    let supported = self.hardware.mouse_rates(self.pid);
                    for (label, game) in [("Base", false), ("Game", true)] {
                        ui.label(label);
                        let selected = self.p.edit_rate(self.pid, game);
                        ui.push_id(label, |ui| {
                            if let Some(hz) = hardware::rate_choices(ui, supported, u16::MAX, Some(*selected)) {
                                *selected = hz;
                            }
                        });
                    }
                }
                if self.page == Screen::Power {
                    ui.checkbox(&mut self.p.eco, "Cap polling at the low battery threshold");
                    hz_menu(ui, "cap", &mut self.p.eco_hz, self.hardware.mouse_rates(self.pid));
                }
                if !self.hardware.lighting_disabled && self.page == Screen::Lighting {
                    ui.horizontal(|ui| {
                        for &(k, name) in route(self.pid).model.zones {
                            ui.selectable_value(&mut self.zone, k, name);
                        }
                    });
                }
                if self.page == Screen::Customize
                    && ui
                        .add_enabled(self.ready(), Button::new("Read assignments"))
                        .clicked()
                {
                    self.read_assignments();
                    self.desk.more = false;
                }
                if matches!(
                    self.page,
                    Screen::Customize
                        | Screen::Performance
                        | Screen::Scrolling
                        | Screen::Lighting
                        | Screen::Power
                        | Screen::Calibration
                        | Screen::DockLighting
                        | Screen::Pairing
                ) {
                    self.profile_actions(
                        ui,
                        if matches!(self.page, Screen::Pairing | Screen::DockLighting) {
                            Target::Dock
                        } else {
                            Target::Mouse
                        },
                    );
                    if command(ui, "Save local profile").clicked() {
                        self.desk.more = false;
                        self.save_profile();
                    }
                    if !matches!(self.page, Screen::DockLighting | Screen::Pairing)
                        && self.supports_onboard()
                        && command(ui, "Onboard profiles…").clicked()
                    {
                        self.open_onboard();
                    }
                    if !self.hardware.lighting_disabled
                        && self.page == Screen::Lighting
                        && !self.mouse_preview()
                        && self.needs_apply(Section::Lights)
                        && command(ui, "Replace mouse lighting…").clicked()
                    {
                        self.desk.more = false;
                        self.confirmation = Some(Job::Apply(
                            Section::Lights,
                            Box::new(self.p.clone()),
                            vec![],
                        ));
                    }
                    if self.hardware.lighting_disabled {
                        caption(ui, "Full profile writes include lighting. Enable Manage device lighting in Settings to use them.");
                    } else if matches!(self.page, Screen::DockLighting | Screen::Pairing) {
                        if primary(
                            ui,
                            "Write dock lighting…",
                            self.complete(Section::Lights)
                                && route(self.pid).paired().is_some()
                                && !self.desk.dock.lights.is_empty(),
                        ) {
                            self.desk.more = false;
                            self.confirmation = Some(Job::Apply(
                                Section::Lights,
                                Box::new(self.desk.dock.clone()),
                                vec![],
                            ));
                        }
                    } else if !self.mouse_preview() && self.needs_apply(Section::All)
                        && primary(ui, "Write all settings…", self.complete(Section::All))
                    {
                        self.desk.more = false;
                        self.apply(Section::All);
                    }
                }

                if command(ui, "Manage profiles").clicked() {
                    self.go(Screen::Profiles);
                }
                if !matches!(self.page, Screen::DockLighting | Screen::Pairing)
                    && route(self.pid).model.wheel
                    && command(ui, "Scrolling & Smart-Reel").clicked()
                {
                    self.go(Screen::Scrolling);
                }
                if command(ui, "Close").clicked() {
                    self.desk.more = false;
                }
            });
            if m.should_close() {
                self.desk.more = false;
            }
        }
    }
}
