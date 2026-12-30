use super::*;
mod dock;

fn rates(ui: &mut Ui, o: Pos2, selected: &mut u16, supported: &[u16], smart: bool) -> bool {
    let mut row = child(ui, rect(o, 0., 0., 520., 36.), ("polling-rates", smart));
    if let Some(hz) = hardware::rate_choices(&mut row, supported, u16::MAX, Some(*selected)) {
        let same = *selected == hz;
        *selected = hz;
        return same;
    }
    false
}
fn surface(ui: &mut Ui, height: f32) -> Pos2 {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    r.center_top() - vec2(610., -20.)
}
impl App {
    pub(super) fn mouse_rates(&self) -> &'static [u16] {
        if self.pid == DOCK
            && self.online
            && self.hardware.shared_dock
            && let Some(peer) = self.snap.shared_2k_peer
            && let Some(list) = self.hardware.receiver_slots.get(&DOCK)
            && list.status(DONGLE) == crate::pairing::Status::Awake
            && list.devices().any(|d| d.pid == peer)
        {
            let rates = route(DOCK).rates;
            return &rates[..rates.partition_point(|n| *n <= 2000)];
        }
        self.hardware.mouse_rates(self.pid)
    }

    fn shared_polling_read_only(&self) -> bool {
        self.online
            && self.pid == DOCK
            && (self.snap.shared_hz.is_some()
                || (self.hardware.shared_dock && self.snap.hz.is_none()))
            && !self.mouse_preview()
    }
    pub(super) fn reported_rate(&self) -> String {
        let rate = |value: Option<u16>| {
            value.map_or_else(|| tr("unknown").to_string(), |hz| format!("{hz} Hz"))
        };
        if self.snap.shared_hz.is_some() || self.shared_polling_read_only() {
            return format!(
                "{}   •   {}",
                trf!("Device reports {0}", rate(self.snap.shared_hz)),
                tr("Read only")
            );
        }
        let mut status = trf!("Device reports {0}", rate(self.snap.hz));
        if route(self.pid)
            .via(self.hardware.radios.get(&self.pid).copied())
            .receiver_polling()
            && self.snap.slot != 0
        {
            status.push_str("   •   ");
            status.push_str(&trf!(
                "Slot {0} saved rate {1}",
                self.snap.slot,
                rate(self.snap.stored_hz)
            ));
        }
        status
    }

    fn shared_rate_panel(&self, ui: &mut Ui, a: Pos2, title: &str) {
        let info = tr("Two devices share this dock. The limit is 1,000 Hz.");
        panel_at(ui, rect(a, 0., 0., 600., 158.), title, info);
        fit_label(
            ui,
            rect(a, 40., 60., 520., 40.),
            Align::LEFT,
            info,
            14.,
            INK,
        );
        fit_label(
            ui,
            rect(a, 40., 100., 520., 40.),
            Align::LEFT,
            &self.reported_rate(),
            14.,
            INK,
        );
    }
    fn polling_panel(&mut self, ui: &mut Ui, a: Pos2) -> f32 {
        if self.shared_polling_read_only() {
            self.shared_rate_panel(ui, a, tr("POLLING RATE"));
            return 158.;
        }
        let supported = self.mouse_rates();
        panel_at(
            ui,
            rect(a, 0., 0., 600., 301.),
            tr("POLLING RATE"),
            tr(
                "Smart polling runs while UnSynapsed is open. Use Linked Games for the application filter and … for all rates.",
            ),
        );
        label_at(
            ui,
            a,
            40.,
            80.,
            if supported.last() == Some(&2000) {
                tr("Two devices share this dock. The limit is 2,000 Hz.")
            } else if self.hardware.rate_limit(self.pid) == 1000 {
                tr("Two devices share this dock. The limit is 1,000 Hz.")
            } else {
                tr("The frequency (Hz) of data updates in a second.")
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
            fit_label(
                ui,
                rect(a, 40., 134., 520., 32.),
                Align::LEFT,
                &self.reported_rate(),
                14.,
                INK,
            );
        }
        let a = a + vec2(0., 36.);
        text(
            ui,
            a + vec2(40. + 32. + HEADER_SWITCH_GAP, 159.),
            Align2::LEFT_CENTER,
            tr("SMART POLLING RATE SWITCHER"),
            13.,
            INK,
        );
        toggle(ui, a + vec2(40., 150.), "smart", &mut self.p.smart);
        fit_label(
            ui,
            rect(a, 40., 169., 520., 39.),
            Align::LEFT,
            tr("Change the polling rate when running games in full screen mode."),
            14.,
            INK,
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
        301.
    }
    pub(super) fn sensor(&mut self, ui: &mut Ui) {
        let route = route(self.pid);
        let h = sensitivity::height(&self.p);
        let matcher_height = matcher::controls_height(ui, 520.);
        let status_rows = self.system_mouse_settings(ui, route.pid);
        let extra = if status_rows.is_empty() {
            0.
        } else {
            44. + 24. * status_rows.len() as f32
        };
        let o = surface(ui, (615. + matcher_height + extra).max(h + 40.));
        let ruler = sensitivity::Ruler::for_route(route);
        sensitivity::panel(ui, o, &mut self.p, ruler);
        let a = o + vec2(620., 0.);
        let a = a + vec2(0., self.polling_panel(ui, a) + 20.);
        panel_at(
            ui,
            rect(a, 0., 0., 600., 80. + matcher_height),
            tr("SENSITIVITY MATCHER"),
            &matcher::prompts().join("\n"),
        );
        let mut sub = child(ui, rect(a, 40., 68., 520., matcher_height), "matcher-card");
        self.matcher_controls(&mut sub, None);
        let a = a + vec2(0., 100. + matcher_height);
        panel_at(
            ui,
            rect(a, 0., 0., 600., 146. + extra),
            tr("MOUSE PROPERTIES"),
            tr("Open the operating system’s mouse preferences."),
        );
        self.properties_icon(ui, a + vec2(62., 94.));
        let pane = crate::launcher::properties::Pane::Mouse;
        if link_at(ui, a + vec2(104., 94.), tr(pane.label()))
            && let Err(e) = pane.open()
        {
            self.info(format!("Could not open mouse settings. {e}"))
        }
        if !status_rows.is_empty() {
            let mut sub = child(
                ui,
                rect(a, 40., 130., 520., 60. + 24. * status_rows.len() as f32),
                "mouse-os-status",
            );
            draw_mouse_status(&mut sub, status_rows);
        }
    }
    fn system_mouse_settings(&self, ui: &Ui, pid: u16) -> Vec<(&'static str, String, bool)> {
        let unit = self
            .hardware
            .arrival(pid)
            .filter(|_| self.hardware.inventory_current);
        mouse_status_rows(ui, unit)
    }
    pub(super) fn mouse_status_rows(&self, ui: &mut Ui, pid: u16) {
        let rows = self.system_mouse_settings(ui, pid);
        draw_mouse_status(ui, rows);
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
            tr("WIRELESS POWER SAVING"),
            tr("The sleep delay is stored on the mouse in seconds."),
        );
        label_at(
            ui,
            o,
            40.,
            80.,
            tr("Enter sleep mode if idle for (minutes)"),
        );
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
            tr("LOW POWER MODE"),
            tr("Set the stored battery threshold in 5% increments."),
        );
        fit_label(
            ui,
            rect(a, 40., 59., 520., 40.),
            Align::LEFT,
            tr("When wireless, enter Low Power Mode if the battery level is below (%)"),
            14.,
            INK,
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
        if self.shared_polling_read_only() {
            self.shared_rate_panel(ui, cap, tr("POLLING CAP"));
            return;
        }
        let title = panel_at_switch(
            ui,
            rect(cap, 0., 0., 600., 158.),
            tr("POLLING CAP"),
            tr("Reduce polling on battery while UnSynapsed is running. Charging suspends the cap."),
        );
        toggle(ui, cap + vec2(40., 33.), "eco", &mut self.p.eco);
        let at = pos2(title.right() + 10., title.center().y);
        crate::ui::style::FeatureDisclosure::software_with_origin(true, false).show_compact(
            ui,
            at,
            cap.x + 560. - at.x,
            "polling-cap-backend",
        );
        let info = tr("Reduce polling at the low battery threshold while on battery.");
        fit_label(
            ui,
            rect(cap, 40., 58., 520., 44.),
            Align::LEFT,
            info,
            14.,
            INK,
        );
        if self.p.eco {
            let supported = self.mouse_rates();
            rates(
                ui,
                cap + vec2(40., 103.),
                &mut self.p.eco_hz,
                supported,
                false,
            );
        }
    }
    pub(super) fn lighting_paused(&mut self, ui: &mut Ui) {
        ui.add_space(18.);
        card(ui, |ui| {
            heading(ui, tr("Device lighting"));
            caption(
                ui,
                tr(
                    "UnSynapsed is leaving device lighting to other apps. Enable Manage device lighting to use these controls.",
                ),
            );
            if command(ui, tr("Open device lighting settings")).clicked() {
                self.go(Screen::LightingSettings);
            }
        });
    }
    pub(super) fn lights(&mut self, ui: &mut Ui) {
        if self.hardware.lighting_paused(route(self.pid).pid) {
            self.lighting_paused(ui);
            return;
        }
        if self.page == Screen::DockLighting {
            self.dock_lighting_cards(ui);
            return;
        }
        let ambient = self.ambient_entry(crate::studio::Output::Mouse, route(self.pid).pid);
        let o = surface(ui, 616.);
        let zone = self.zone;
        let connected = self.online;
        // An offline editor can have a default dock route without any paired
        // hardware or saved profile on the other end.
        let shared = route(self.pid).paired().is_some() && self.has_profile_target(Target::Dock);
        let mut l = self.p.lights.get(&zone).copied();
        if connected && l.is_none() {
            l = self.snap.profile.lights.get(&zone).copied();
            if l.is_none() {
                panel_at(
                    ui,
                    rect(o, 0., 0., 600., 167.),
                    tr("BRIGHTNESS"),
                    tr("This zone could not be read. Refresh to retry or create a replacement."),
                );
                let mut sub = child(ui, rect(o, 40., 67., 526., 90.), "unread-zone");
                sub.horizontal_wrapped(|ui| {
                    for &(k, name) in route(self.pid).model.zones {
                        ui.selectable_value(&mut self.zone, k, tr(name));
                    }
                });
                if command(&mut sub, tr("Add unread zone")).clicked() {
                    self.p.lights.insert(zone, Light::for_zone(zone));
                }
                return;
            }
        }
        let mut l = l.unwrap_or_else(|| Light::for_zone(zone));
        let before = l;
        let mut on = !l.disabled;
        panel_at_switch(
            ui,
            rect(o, 0., 0., 600., 167.),
            tr("BRIGHTNESS"),
            tr("Choose a mouse zone under … or Advanced Effects."),
        );
        toggle(ui, o + vec2(40., 33.), "brightness", &mut on);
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
        let sleep_label = self.session_power_label();
        // Leave the full idle slider scale above the final checkbox.
        let off_height = if sleep_label.is_some() { 258. } else { 224. };
        let title = panel_at(
            ui,
            rect(a, 0., 0., 600., off_height),
            tr("SWITCH OFF LIGHTING"),
            tr("Lighting rules run while UnSynapsed is open."),
        );
        let at = pos2(title.right() + 8., title.center().y);
        crate::ui::style::FeatureDisclosure::software_with_origin(true, false).show_compact(
            ui,
            at,
            a.x + 560. - at.x,
            "lighting-rule-backend",
        );
        let p = &mut self.p.options;
        check(
            ui,
            a + vec2(40., 72.),
            tr("When display is turned Off"),
            &mut p.display,
        );
        check(
            ui,
            a + vec2(40., 102.),
            tr("When idle for (minutes)"),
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
        if let Some(label) = sleep_label {
            check(ui, a + vec2(40., 210.), tr(label), &mut p.sleep_off);
        }
        let a = o + vec2(620., 0.);
        panel_at(
            ui,
            rect(a, 0., 0., 600., 350.),
            tr("EFFECTS"),
            tr("Effects are stored per zone. Use Advanced Effects to choose a zone."),
        );
        let mut advanced = usize::from(self.desk.advanced);
        segments(
            ui,
            rect(a, 40., 72., 272., 36.),
            "fx-mode",
            &[tr("Quick Effects"), tr("Advanced Effects")],
            &mut advanced,
        );
        self.desk.advanced = advanced == 1;
        let ambient = ambient.filter(|entry| {
            let mut sub = child(ui, rect(a, 324., 74., 236., 34.), "ambient-button");
            entry.clicked(&mut sub)
        });
        let mut open_studio = false;
        if self.desk.advanced {
            let mut sub = child(ui, rect(a, 40., 118., 516., 68.), "zones");
            sub.horizontal_wrapped(|ui| {
                open_studio = command(ui, tr("Open Studio")).clicked();
                for &(k, name) in route(self.pid).model.zones {
                    ui.selectable_value(&mut self.zone, k, tr(name));
                }
            });
        } else {
            fit_label(
                ui,
                rect(a, 40., 112., 520., 48.),
                Align::LEFT,
                tr("Quick Effects update all mouse zones. Use Advanced for one zone."),
                14.,
                INK,
            );
        }
        // Keep the selector, copy action and effect-specific controls in flow.
        // Quick mode does not reserve the taller advanced zone-picker area.
        let top = if self.desk.advanced { 188. } else { 164. };
        let mut sub = child(ui, rect(a, 40., top, 520., 348. - top), "effects");
        let (copy, both) = sub
            .horizontal_wrapped(|ui| {
                preset::effect_combo_compact(ui, "effect", tr(FX[l.effect as usize]), |ui| {
                    for (i, s) in FX.iter().enumerate() {
                        if !Light::available(i as u8, false) {
                            continue;
                        }
                        if ui.selectable_value(&mut l.effect, i as u8, tr(s)).changed() {
                            l.random = false;
                        }
                    }
                });
                let both = shared && Light::available(l.effect, true);
                let label = if both {
                    tr("Copy to mouse and dock zones")
                } else {
                    tr("Copy to mouse zones")
                };
                (ui.link(label).clicked(), both)
            })
            .inner;
        if copy {
            for &(id, _) in route(self.pid).model.zones {
                self.p.lights.insert(id, l);
            }
            if both {
                self.desk.dock.lights.insert(DOCK_ZONE, l);
            }
            self.msg = if both {
                "Effect copied to mouse and dock zones."
            } else {
                "Effect copied to mouse zones."
            }
            .into();
        }
        let quick_mouse = !self.desk.advanced;
        // The last advanced zone can already have the requested color,
        // while other zones still need it. Only mark a shared color active
        // when all the target zones agree.
        let uniform = !quick_mouse
            || self
                .p
                .lights
                .iter()
                .all(|(&id, light)| id == DOCK_ZONE || light.matches_effect(&l));
        let solid = sub
            .push_id(
                (
                    "solid",
                    self.pid,
                    self.snap.slot,
                    zone,
                    &self.p.name,
                    self.desk.advanced,
                ),
                |ui| preset::static_color(ui, (uniform && l.effect == 1).then_some(l.rgb)),
            )
            .inner;
        if let Some(rgb) = solid {
            l.effect = 1;
            l.rgb = rgb;
            l.random = false;
        }
        if matches!(l.effect, 2 | 5 | 6 | 9 | 10) {
            sub.label(tr("Color"));
        } else if l.disabled || l.level == 0 {
            sub.label(tr("Turn up brightness to see this color."));
        }
        sub.horizontal_wrapped(|ui| {
            if matches!(l.effect, 2 | 5 | 6 | 9 | 10) {
                if l.effect == 2 {
                    ui.checkbox(&mut l.random, tr("Random colors"));
                }
                if l.effect != 2 || !l.random {
                    ui.color_edit_button_srgb(&mut l.rgb);
                }
            }
            if matches!(l.effect, 6 | 9 | 10) {
                ui.label(tr("Second color"));
                ui.color_edit_button_srgb(&mut l.alt);
            }
            if matches!(l.effect, 4 | 5) {
                ui.add(Slider::new(&mut l.speed, 1..=3).text(tr("Speed")));
                if l.effect == 4 {
                    ui.checkbox(&mut l.reverse, tr("Reverse"));
                }
            }
            if !self.p.lights.contains_key(&zone) && ui.button(tr("Add zone to profile")).clicked()
            {
                self.p.lights.insert(zone, l);
            }
        });
        if l.live() {
            sub.label(if l.effect == 10 {
                tr("Local playback level · app must stay open")
            } else {
                tr("Live effect · app must stay open")
            });
        }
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
        {
            let a = a + vec2(0., 370.);
            let title = panel_at_switch(
                ui,
                rect(a, 0., 0., 600., 207.),
                tr("SMART DIMMING"),
                tr(
                    "Applies a temporary brightness reduction on wireless connections during pointer movement.",
                ),
            );
            if on {
                toggle(ui, a + vec2(40., 33.), "dimming", &mut p.dim);
            } else {
                let at = a + vec2(40., 33.);
                ui.painter()
                    .rect_filled(Rect::from_min_size(at, vec2(32., 18.)), 9, EDGE);
                ui.painter().circle_filled(at + vec2(9., 9.), 7., PANEL);
                label_at(ui, a, title.right() + 14. - a.x, 42., tr("Brightness off"));
            }
            fit_label(
                ui,
                rect(a, 40., 55., 520., 51.),
                Align::LEFT,
                if self.snap.native_dim.is_some() {
                    tr("Dim the mouse during wireless use with its onboard sensor.")
                } else {
                    tr("Local fallback uses pointer movement while UnSynapsed is running.")
                },
                14.,
                INK,
            );
            selectable_segments(
                ui,
                rect(a, 40., 109., 166., 36.),
                "percent",
                &["0%", "25%", "50%"],
                &mut p.percent,
                |_| on && p.dim,
            );
            fit_label(
                ui,
                rect(a, 40., 148., 520., 52.),
                Align::LEFT,
                if p.dim {
                    tr("Normal brightness returns after 3 seconds without pointer movement.")
                } else {
                    tr(
                        "The lighting will revert to normal brightness after 3 seconds of inactivity.",
                    )
                },
                14.,
                SOFT,
            );
        }
        if self.desk.advanced {
            // Grow the left column for translated labels and active scenes.
            // Its bounds must also contribute to the page's scroll extent.
            ui.scope_builder(
                UiBuilder::new().max_rect(rect(o, 0., 431., 600., 165.)),
                |ui| {
                    self.device_scene_controls(
                        ui,
                        crate::studio::Output::Mouse,
                        route(self.pid).pid,
                    );
                },
            );
        }
        if let Some(entry) = ambient {
            self.follow_ambient_entry(entry);
        } else if open_studio {
            self.open_studio(crate::studio::Output::Mouse);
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
                tr("MOUSE MAT SURFACE CALIBRATION"),
                25.,
                GREEN,
            );
            fit_label(
                ui,
                r.shrink2(vec2(26., 0.))
                    .with_min_y(r.top() + 52.)
                    .with_max_y(r.bottom() - 8.),
                Align::Center,
                tr(
                    "Your Razer gaming mouse delivers immensely accurate tracking straight out of the box. To experience another level of precision, set a tracking distance and use Asymmetric Cut-Off to dynamically adjust its lift-off and landing distance across every surface.",
                ),
                14.,
                INK,
            );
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
            tr("SMART TRACKING"),
            tr(
                "Choose a tracking distance and save the calibration. The sensor is checked again after writing.",
            ),
        );
        fit_label(
            ui,
            rect(a, 40., 63., 520., 51.),
            Align::LEFT,
            tr(
                "Set a single cut off point to your preferred distance regardless of the surface it is placed on.",
            ),
            14.,
            INK,
        );
        let mut asymmetric = self.p.tracking.asymmetric;
        check(
            ui,
            a + vec2(40., 125.),
            tr("Enable Asymmetric Cut-off"),
            &mut asymmetric,
        );
        self.p.switch_tracking(asymmetric);
        let v = &mut self.p.tracking;
        let initial = v.clone();
        *v = v.canonical();
        if v.asymmetric {
            let [mut lift, mut land] = v.rails();
            label_at(ui, a, 40., 160., tr("LIFT-OFF DISTANCE"));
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
            label_at(ui, a, 40., 246., tr("LANDING DISTANCE"));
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
            label_at(ui, a, 40., 186., tr("TRACKING DISTANCE"));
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
            for (x, t) in [(54., tr("LOW")), (300., tr("MEDIUM")), (543., tr("HIGH"))] {
                text(ui, a + vec2(x, 235.), Align2::CENTER_CENTER, t, 14., INK);
            }
            if link_at(ui, a + vec2(40., 271.), tr("RESET")) {
                *v = Tracking::default();
            }
        }
        *v = v.canonical();
        self.p.has_tracking |= *v != initial;
        let staged = v.canonical();
        let old = self.snap.tracking.as_ref();
        let message = match old {
            Some(now) if self.online => trf!(
                "On mouse  ·  {0}     /     Selected  ·  {1}",
                notice(now.label()),
                notice(staged.label())
            ),
            _ => trf!(
                "{0}  ·  Read the sensor to save calibration",
                notice(staged.label())
            ),
        };
        label_at(ui, a, 40., 339., &message);
        if let Some(before) = old.filter(|_| self.online) {
            if self.ready() && link_at(ui, a + vec2(393., 42.), tr("Read sensor")) {
                self.send(Job::ReadTracking);
                return;
            }
            if *before != staged && self.ready() && link_at(ui, a + vec2(493., 42.), tr("SAVE")) {
                if self.mouse_preview() && !self.live_mouse() {
                    if self.save_profile_tracking() {
                        self.msg = "Saved calibration to the local preview.".into();
                    }
                } else {
                    self.confirmation = Some(Job::Tracking(self.pid, before.clone(), staged));
                }
            }
        } else if self.pending.is_none() && link_at(ui, a + vec2(423., 42.), tr("Read sensor")) {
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
                heading(ui, tr("Device options"));
                if self.page == Screen::Performance {
                    sensitivity::options(ui, &mut self.p);
                }
                let shared = self.shared_polling_read_only();
                if shared && matches!(self.page, Screen::Performance | Screen::Power) {
                    ui.label(self.reported_rate());
                } else if self.page == Screen::Performance {
                    let supported = self.mouse_rates();
                    for (label, game) in [(tr("Base"), false), (tr("Game"), true)] {
                        ui.label(label);
                        let selected = self.p.edit_rate(self.pid, game);
                        ui.push_id(label, |ui| {
                            if let Some(hz) = hardware::rate_choices(ui, supported, u16::MAX, Some(*selected)) {
                                *selected = hz;
                            }
                        });
                    }
                }
                if self.page == Screen::Power && !shared {
                    ui.checkbox(&mut self.p.eco, tr("Cap polling at the low battery threshold"));
                    let supported = self.mouse_rates();
                    hz_menu(ui, "cap", &mut self.p.eco_hz, supported);
                }
                if !self.hardware.lighting_paused(route(self.pid).pid) && self.page == Screen::Lighting {
                    ui.horizontal(|ui| {
                        for &(k, name) in route(self.pid).model.zones {
                            ui.selectable_value(&mut self.zone, k, tr(name));
                        }
                    });
                }
                if self.page == Screen::Customize
                    && ui
                        .add_enabled(self.ready(), Button::new(tr("Read assignments")))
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
                    if command(ui, tr("Save local profile")).clicked() {
                        self.desk.more = false;
                        self.save_profile();
                    }
                    if !matches!(self.page, Screen::DockLighting | Screen::Pairing)
                        && self.supports_onboard()
                        && command(ui, tr("Onboard profiles…")).clicked()
                    {
                        self.open_onboard();
                    }
                    if !self.hardware.lighting_paused(route(self.pid).pid)
                        && self.page == Screen::Lighting
                        && !self.mouse_preview()
                        && self.needs_apply(Section::Lights)
                        && command(ui, tr("Replace mouse lighting…")).clicked()
                    {
                        self.desk.more = false;
                        self.confirmation = Some(Job::Apply(
                            Section::Lights,
                            Box::new(self.p.clone()),
                            vec![],
                        ));
                    }
                    if self.hardware.lighting_paused(route(self.pid).pid) {
                        caption(ui, tr("Full profile writes include lighting. Enable Manage device lighting in Settings to use them."));
                    } else if matches!(self.page, Screen::DockLighting | Screen::Pairing) {
                        if primary(
                            ui,
                            tr("Write dock lighting…"),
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
                        && primary(ui, tr("Write all settings…"), self.complete(Section::All))
                    {
                        self.desk.more = false;
                        self.apply(Section::All);
                    }
                }

                if command(ui, tr("Manage profiles")).clicked() {
                    self.go(Screen::Profiles);
                }
                if !matches!(self.page, Screen::DockLighting | Screen::Pairing)
                    && route(self.pid).model.wheel
                    && command(ui, tr("Scrolling & Smart-Reel")).clicked()
                {
                    self.go(Screen::Scrolling);
                }
                if command(ui, tr("Close")).clicked() {
                    self.desk.more = false;
                }
            });
            if m.should_close() {
                self.desk.more = false;
            }
        }
    }
}

#[test]
fn shared_dock_polling_without_inventory_distinguishes_live_reads_from_local_edits() {
    let ctx = Context::default();
    let mut app = App::workspace(&ctx);
    app.pid = DOCK;
    app.online = true;
    app.snap.slot = 1;
    app.snap
        .update_polling(Some(crate::device::PollingReading::SharedDock(1000)));
    assert!(app.shared_polling_read_only());
    assert!(app.reported_rate().contains("1000 Hz"));
    assert!(app.reported_rate().contains(tr("Read only")));
    app.preview_mouse = true;
    assert!(!app.shared_polling_read_only());
    app.preview_mouse = false;
    app.snap.update_polling(None);
    assert!(!app.shared_polling_read_only());
    assert!(!app.reported_rate().contains("1000 Hz"));
}

#[test]
fn shared_dock_polling_distinguishes_live_reads_from_local_edits() {
    let ctx = Context::default();
    let mut app = App::workspace(&ctx);
    app.pid = DOCK;
    app.online = true;
    app.hardware.shared_dock = true;
    app.snap.slot = 1;
    app.snap
        .update_polling(Some(crate::device::PollingReading::SharedDock(1000)));
    assert!(app.shared_polling_read_only());
    let bounds = Rect::from_min_size(Pos2::ZERO, vec2(1280., 720.));
    for &language in Language::ALL {
        language.activate();
        configure(&ctx);
        for page in [Screen::Performance, Screen::Power] {
            app.page = page;
            let frame = offscreen_frame(
                &ctx,
                RawInput {
                    screen_rect: Some(bounds),
                    ..Default::default()
                },
                |ui| match page {
                    Screen::Performance => app.sensor(ui),
                    _ => app.power(ui),
                },
            );
            let mut seen = false;
            for shape in frame.shapes {
                if let Shape::Text(label) = shape.shape {
                    let text = label.galley.text();
                    assert_ne!(text, tr("SMART POLLING RATE SWITCHER"));
                    assert_ne!(text, "500 Hz");
                    if text.contains("1000 Hz") && text.contains(tr("Read only")) {
                        assert!(!label.galley.elided);
                        assert!(bounds.contains_rect(label.visual_bounding_rect()));
                        seen = true;
                    }
                }
            }
            assert!(seen, "{language:?}");
        }
    }
    Language::English.activate();
    app.preview_mouse = true;
    assert!(!app.shared_polling_read_only());
    app.preview_mouse = false;
    app.snap.update_polling(None);
    assert!(app.shared_polling_read_only());
    assert!(!app.reported_rate().contains("1000 Hz"));
    app.hardware.shared_dock = false;
    assert!(!app.shared_polling_read_only());
}

#[test]
fn localized_mouse_lighting_keeps_zone_names_and_effect_controls_visible() {
    let ctx = Context::default();
    let mut app = App::workspace(&ctx);
    app.pid = DOCK;
    app.page = Screen::Lighting;
    #[cfg(any(target_os = "windows", target_os = "macos"))]
    {
        app.hardware.desktop_power_capabilities = unsynapsed_base::power_events::Capabilities {
            sleep: true,
            shutdown: cfg!(windows),
        };
    }
    app.zone = route(DOCK).model.zones[0].0;
    app.library.profiles.push(Profile {
        target: Target::Dock,
        ..Default::default()
    });
    let bounds = Rect::from_min_size(Pos2::ZERO, vec2(1280., 720.));
    for &language in Language::ALL {
        language.activate();
        configure(&ctx);
        // Unread zone, static swatches, dual color, and live level meter.
        for effect in [None, Some(1), Some(6), Some(10)] {
            app.p.lights.clear();
            app.snap.profile.lights.clear();
            app.online = effect.is_none();
            app.desk.advanced = effect == Some(6);
            if let Some(effect) = effect {
                app.p.lights.insert(
                    app.zone,
                    Light {
                        effect,
                        ..Default::default()
                    },
                );
            }
            let frame = offscreen_frame(
                &ctx,
                RawInput {
                    screen_rect: Some(bounds),
                    ..Default::default()
                },
                |ui| app.lights(ui),
            );
            let mut labels = Vec::new();
            for s in &frame.shapes {
                if let Shape::Text(text) = &s.shape {
                    let label = text.galley.text();
                    if !label.is_empty() {
                        assert!(
                            s.clip_rect
                                .intersect(bounds)
                                .expand(3.)
                                .contains_rect(text.visual_bounding_rect())
                                && !text.galley.elided,
                            "{} {label:?}",
                            language.code()
                        );
                        labels.push(label);
                    }
                }
            }
            if !app.online
                && let Some(label) = app.session_power_label()
            {
                assert!(labels.contains(&tr(label)), "{} {label}", language.code());
                let bounds_for = |value: &str| {
                    frame
                        .shapes
                        .iter()
                        .find_map(|s| match &s.shape {
                            Shape::Text(t) if t.galley.text() == value => {
                                Some(t.visual_bounding_rect())
                            }
                            _ => None,
                        })
                        .unwrap()
                };
                assert!(
                    bounds_for("15").bottom() + 4. <= bounds_for(tr(label)).top(),
                    "{language:?}"
                );
            }
            if app.online || app.desk.advanced {
                for &(_, name) in route(DOCK).model.zones {
                    assert!(labels.contains(&tr(name)), "{} {name}", language.code());
                }
            } else {
                let hint = tr("Quick Effects update all mouse zones. Use Advanced for one zone.");
                assert!(
                    labels.iter().any(|s| s.contains(hint)),
                    "{} {hint}",
                    language.code()
                );
            }
        }
    }
    Language::English.activate();
}

// Plasma and Sway may use a different pointer speed on each mouse.
// Keep even a pending response with the exact USB arrival that requested it.
use crate::launcher::properties::mouse_status::MouseStatus;
use std::sync::{Arc, OnceLock};

#[derive(Clone, Default)]
struct MouseStatusCache {
    value: MouseStatus,
    pending: Option<Arc<OnceLock<MouseStatus>>>,
    last_frame: Option<u64>,
    focused: bool,
    dirty: bool,
}
impl MouseStatusCache {
    fn visit(&mut self, frame: u64, focused: bool) -> Option<Arc<OnceLock<MouseStatus>>> {
        if let Some(value) = self.pending.as_deref().and_then(OnceLock::get) {
            self.value = value.clone();
            self.pending = None;
        }
        let opening = self
            .last_frame
            .is_none_or(|last| frame.saturating_sub(last) > 1);
        self.last_frame = Some(frame);
        self.dirty |= opening || (focused && !self.focused);
        self.focused = focused;
        if !focused || !self.dirty || self.pending.is_some() {
            return None;
        }
        self.dirty = false;
        let result = Arc::new(OnceLock::new());
        self.pending = Some(result.clone());
        Some(result)
    }
}

fn mouse_status_rows(
    ui: &Ui,
    unit: Option<crate::catalog::units::Unit>,
) -> Vec<(&'static str, String, bool)> {
    let frame = ui.ctx().cumulative_frame_nr();
    let focused = ui.input(|i| i.focused);
    let (value, pending) = ui.data_mut(|data| {
        let cache = data
            .get_temp_mut_or_default::<MouseStatusCache>(Id::new(("system-mouse-settings", unit)));
        let pending = cache.visit(frame, focused);
        (cache.value.clone(), pending)
    });
    if let Some(pending) = pending {
        let ctx = ui.ctx().clone();
        let result = pending.clone();
        if std::thread::Builder::new()
            .name("mouse-status".into())
            .spawn(move || {
                let value = if cfg!(test) {
                    MouseStatus::default()
                } else {
                    #[cfg(target_os = "linux")]
                    let value = crate::games::wayland::mouse_status(unit);
                    #[cfg(not(target_os = "linux"))]
                    let value = crate::launcher::properties::mouse_status::read();
                    value
                };
                let _ = result.set(value);
                ctx.request_repaint();
            })
            .is_err()
        {
            let _ = pending.set(MouseStatus::default());
        }
    }
    status_rows(&value)
}

fn status_rows(value: &MouseStatus) -> Vec<(&'static str, String, bool)> {
    let mut rows = Vec::new();
    let boolean = |v: bool| tr(if v { "Enabled" } else { "Disabled" }).to_owned();
    if let Some(v) = value.precision {
        rows.push(("Enhance pointer precision", boolean(v), v));
    }
    if let Some(v) = &value.speed {
        rows.push(("Pointer speed", v.clone(), false));
    }
    if let Some(v) = value.scroll_lines {
        rows.push((
            "Scroll lines",
            if v == u32::MAX {
                tr("One page at a time").to_owned()
            } else {
                v.to_string()
            },
            false,
        ));
    }
    if let Some(v) = value.natural_scroll {
        rows.push(("Natural scrolling", boolean(v), v));
    }
    if let Some(v) = value.acceleration {
        rows.push(("Acceleration profile", tr(v).to_owned(), false));
    }
    if let Some(v) = &value.x11_acceleration {
        rows.push(("X11 pointer acceleration", v.clone(), false));
    }
    rows
}
fn draw_mouse_status(ui: &mut Ui, rows: Vec<(&'static str, String, bool)>) {
    if rows.is_empty() {
        return;
    }
    ui.add_space(8.);
    ui.separator();
    for (label, value, enabled) in rows {
        ui.horizontal_wrapped(|ui| {
            ui.label(tr(label));
            ui.label(RichText::new(value).color(if enabled { GREEN } else { INK }));
        });
    }
}

#[test]
fn mouse_settings_refresh_on_entry_or_return_without_polling_or_overlapping_reads() {
    let mut state = MouseStatusCache::default();
    assert!(state.visit(10, false).is_none());
    let first = state.visit(11, true).unwrap();
    assert!(state.visit(11, true).is_none());
    assert!(state.visit(12, false).is_none());
    assert!(state.visit(13, true).is_none());
    assert!(first.set(MouseStatus::default()).is_ok());
    let second = state.visit(14, true).unwrap();
    assert!(
        second
            .set(MouseStatus {
                scroll_lines: Some(u32::MAX),
                ..Default::default()
            })
            .is_ok()
    );
    for frame in 15..=500 {
        assert!(state.visit(frame, true).is_none());
    }
    let rows = status_rows(&state.value);
    assert_eq!(
        rows,
        [("Scroll lines", tr("One page at a time").to_owned(), false)]
    );
    assert!(state.visit(502, true).is_some());
    assert!(status_rows(&MouseStatus::default()).is_empty());
}
