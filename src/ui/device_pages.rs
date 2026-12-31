use super::*;
use product_page::settings::{profile_brightness, profile_switch_off_card, shared_catalog_card};
mod dock;

// Ambient opens (or stops) a Studio session. It is an action beside the
// Effects heading, separate from the two local editing modes.
fn effects_heading(
    ui: &mut Ui,
    entry: Option<studio::AmbientEntry>,
) -> Option<studio::AmbientEntry> {
    let mut clicked = None;
    if let Some(entry) = entry {
        heading_with_action(ui, tr("EFFECTS"), |ui| {
            trailing_card_actions(ui, |ui| {
                if entry.clicked(ui) {
                    clicked = Some(entry);
                }
            });
        });
    } else {
        heading(ui, tr("EFFECTS"));
    }
    clicked
}

fn device_width(ui: &Ui, two: bool) -> f32 {
    let available = (ui.available_width() - 32.).max(1.);
    available.min(if two && available >= CARD_GRID_BREAKPOINT {
        1060.
    } else {
        520.
    })
}

fn device_columns(ui: &mut Ui, show: impl FnMut(&mut Ui, usize)) {
    let width = device_width(ui, true);
    ui.add_space(20.);
    centered_card_grid(ui, width, |ui| shared_card_columns(ui, 2, true, show));
}

// Missing draft entries are not proof that a hardware zone is unreadable.
// Only the current device editor can borrow a verified read for display.
fn zone_light(profile: &Profile, read: Option<&Profile>, id: u8) -> Option<Light> {
    if let Some(read) = read {
        let baseline = read.lights.get(&id)?;
        Some(profile.lights.get(&id).copied().unwrap_or(*baseline))
    } else {
        // Offline drafts can edit supported zones without opening hardware.
        // Do not insert defaults just because the page was drawn.
        Some(
            profile
                .lights
                .get(&id)
                .copied()
                .unwrap_or_else(|| Light::for_zone(id)),
        )
    }
}

// Quick Effects apply to this mouse's zones only. A live device may supply
// a zone absent from a sparse profile. Never guess a missing hardware read.
fn apply_quick_effect(
    profile: &mut Profile,
    read: Option<&Profile>,
    zones: &[(u8, &str)],
    effect: Light,
) {
    for &(id, _) in zones {
        if id == DOCK_ZONE {
            continue;
        }
        if let Some(mut light) = zone_light(profile, read, id) {
            light.effect = effect.effect;
            light.random = effect.random;
            light.rgb = effect.rgb;
            if effect.effect != 1 {
                light.alt = effect.alt;
                light.speed = effect.speed;
                light.reverse = effect.reverse;
            }
            profile.lights.insert(id, light);
        }
    }
}

fn master_zone_brightness(
    ui: &mut Ui,
    zones: &[(u8, &str)],
    profile: &mut Profile,
    read: Option<&Profile>,
) -> bool {
    let known: Vec<_> = zones
        .iter()
        .filter_map(|&(id, _)| zone_light(profile, read, id).map(|light| (id, light)))
        .collect();
    let mut enabled = known.iter().any(|(_, light)| !light.disabled);
    let mut level = if known.is_empty() {
        0
    } else {
        (known
            .iter()
            .map(|(_, light)| i32::from(light.level))
            .sum::<i32>()
            + known.len() as i32 / 2)
            / known.len() as i32
    };
    let prior_level = level;
    let complete = !known.is_empty() && known.len() == zones.len();
    let (toggled, changed) = ui
        .add_enabled_ui(complete, |ui| {
            brightness_fields(ui, &mut enabled, &mut level, Some(33))
        })
        .inner;
    if !complete {
        caption(ui, tr("Read the live brightness levels first"));
    }
    if complete && (toggled || changed) {
        apply_master_zone_brightness(
            profile,
            known,
            toggled.then_some(!enabled),
            (changed || level != prior_level).then_some(level as u8),
        );
    }
    enabled
}

fn apply_master_zone_brightness(
    profile: &mut Profile,
    known: Vec<(u8, Light)>,
    disabled: Option<bool>,
    level: Option<u8>,
) {
    for (id, baseline) in known {
        ZoneBrightnessEdit {
            id,
            baseline,
            disabled,
            level,
        }
        .apply(profile);
    }
}

struct ZoneBrightnessEdit {
    id: u8,
    baseline: Light,
    disabled: Option<bool>,
    level: Option<u8>,
}

impl ZoneBrightnessEdit {
    fn apply(self, profile: &mut Profile) {
        if self.disabled.is_none() && self.level.is_none() {
            return;
        }
        let light = profile.lights.entry(self.id).or_insert(self.baseline);
        if let Some(disabled) = self.disabled {
            light.disabled = disabled;
        }
        if let Some(level) = self.level {
            light.level = level;
        }
    }
}

fn individual_zone_controls(
    ui: &mut Ui,
    zones: &[(u8, &str)],
    profile: &Profile,
    read: Option<&Profile>,
    edits: &mut Vec<ZoneBrightnessEdit>,
) {
    if zones.len() < 2 {
        return;
    }
    expandable_subcard(ui, "Individual zone controls", None, |ui| {
        for &(id, label) in zones {
            ui.push_id(id, |ui| {
                let Some(light) = zone_light(profile, read, id) else {
                    ui.label(tr(label));
                    caption(ui, tr("Unavailable"));
                    return;
                };
                let mut enabled = !light.disabled;
                let mut level = light.level;
                let toggled = field_switch(ui, &mut enabled, tr(label)).changed();
                let changed = amount(ui, "zone-level", &mut level, 0..=100, 1, "%", enabled);
                if toggled || changed {
                    edits.push(ZoneBrightnessEdit {
                        id,
                        baseline: light,
                        disabled: toggled.then_some(!enabled),
                        level: changed.then_some(level),
                    });
                }
            });
        }
    });
}

pub(super) fn header_help(ui: &mut Ui, tip: &str) {
    if let Some(y) = finish_card_header(ui) {
        let at = pos2(ui.max_rect().right() - 8., y);
        help(ui, at, tip);
    }
}

fn device_heading(ui: &mut Ui, title: &str, tip: &str) {
    begin_card_header(ui);
    heading(ui, title);
    header_help(ui, tip);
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

    fn shared_rate_panel(&self, ui: &mut Ui, title: &str) {
        let info = tr("Two devices share this dock. The limit is 1,000 Hz.");
        shared_catalog_card(ui, None, info, |ui| {
            heading(ui, title);
            ui.label(info);
            caption(ui, self.reported_rate());
        });
    }

    fn polling_body(&mut self, ui: &mut Ui) {
        heading(ui, tr("Polling Rate"));
        if self.shared_polling_read_only() {
            ui.label(tr("Two devices share this dock. The limit is 1,000 Hz."));
            caption(ui, self.reported_rate());
            return;
        }
        let supported = self.mouse_rates();
        ui.label(if supported.last() == Some(&2000) {
            tr("Two devices share this dock. The limit is 2,000 Hz.")
        } else if self.hardware.rate_limit(self.pid) == 1000 {
            tr("Two devices share this dock. The limit is 1,000 Hz.")
        } else {
            tr("The frequency (Hz) of data updates in a second.")
        });
        let [desktop, fullscreen] = self.p.rates(self.pid);
        let mut desktop_rate = desktop;
        if hardware::profile_rate_choices(ui, &mut desktop_rate, supported, false) {
            self.reselect_rate();
        } else if desktop_rate != desktop {
            *self.p.edit_rate(self.pid, false) = desktop_rate;
        }
        if self.online {
            caption(ui, self.reported_rate());
        }
        // The shared software row retains the dedicated profile's own
        // toggle and rate storage, without invoking catalog polling jobs.
        if supported.len() >= 2 || self.p.smart {
            let disclosure = FeatureDisclosure::software_with_origin(true, false);
            let mut requested = self.p.smart;
            let rate = product_page::settings::smart_polling_fields(
                ui,
                product_page::settings::SmartPollingFields {
                    requested: &mut requested,
                    switch_enabled: true,
                    disclosure,
                    rates: supported,
                    limit: u16::MAX,
                    selected: Some(fullscreen),
                    rates_enabled: self.p.smart && !supported.is_empty(),
                },
                |_| {},
            );
            self.p.smart = requested;
            if let Some(hz) = rate {
                *self.p.edit_rate(self.pid, true) = hz;
            }
        }
    }

    pub(in crate::ui) fn dedicated_performance_body(
        &mut self,
        ui: &mut Ui,
        name: &str,
        unofficial_matcher: bool,
    ) {
        let route = route(self.pid);
        match name {
            "Sensitivity" => sensitivity::profile_fields(
                ui,
                &mut self.p,
                sensitivity::Ruler::for_route(route),
                route.id,
            ),
            "Polling Rate" => self.polling_body(ui),
            "On-the-fly Sensitivity" => {
                if let Some(sensor) = crate::catalog::sensitivity::Sensor::new(route.id)
                    && let Some(product) = crate::catalog::PRODUCTS.get(&sensor.model)
                {
                    self.software_fly_card(ui, product);
                }
            }
            "Sensitivity Matcher" => self.shared_matcher_body(ui, None, unofficial_matcher),
            "Mouse Properties" => self.shared_property_body(ui, route.pid, name),
            _ => {}
        }
    }

    pub(super) fn sensor(&mut self, ui: &mut Ui) {
        self.dedicated_performance_page(ui);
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
        device_columns(ui, |ui, column| {
            if column == 0 {
                shared_catalog_card(
                    ui,
                    None,
                    tr("The sleep delay is stored on the mouse in seconds."),
                    |ui| {
                        heading(ui, tr("WIRELESS POWER SAVING"));
                        ui.label(tr("Enter sleep mode if idle for (minutes)"));
                        hardware::sleep_minutes_fields(ui, &mut self.p.sleep, false);
                    },
                );
            } else {
                shared_catalog_card(
                    ui,
                    None,
                    tr("Set the stored battery threshold in 5% increments."),
                    |ui| {
                        heading(ui, tr("LOW POWER MODE"));
                        ui.label(tr(
                            "When wireless, enter Low Power Mode if the battery level is below (%)",
                        ));
                        hardware::threshold_percent_fields(ui, &mut self.p.low, 5, 100, 5);
                    },
                );
                if self.shared_polling_read_only() {
                    self.shared_rate_panel(ui, tr("POLLING CAP"));
                    return;
                }
                shared_catalog_card(
                    ui,
                    None,
                    tr(
                        "Reduce polling on battery while UnSynapsed is running. Charging suspends the cap.",
                    ),
                    |ui| {
                        polling_rule_header(
                            ui,
                            &mut self.p.eco,
                            true,
                            FeatureDisclosure::software_with_origin(true, false),
                            tr("POLLING CAP"),
                            tr(
                                "Reduce polling on battery while UnSynapsed is running. Charging suspends the cap.",
                            ),
                        );
                        ui.label(tr(
                            "Reduce polling at the low battery threshold while on battery.",
                        ));
                        if self.p.eco {
                            let supported = self.mouse_rates();
                            hardware::profile_rate_choices(
                                ui,
                                &mut self.p.eco_hz,
                                supported,
                                false,
                            );
                        }
                    },
                );
            }
        });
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
        let mut clicked_ambient = None;
        let zone = self.zone;
        let connected = self.online;
        let read_zones = connected && (!self.mouse_preview() || self.live_mouse());
        let zones = route(self.pid).model.zones;
        let mut zone_levels = Vec::new();
        // An offline editor can have a default dock route without any paired
        // hardware or saved profile on the other end.
        let shared = route(self.pid).paired().is_some() && self.has_profile_target(Target::Dock);
        let mut l = self.p.lights.get(&zone).copied();
        if read_zones && l.is_none() {
            l = self.snap.profile.lights.get(&zone).copied();
            if l.is_none() {
                let width = device_width(ui, false);
                ui.add_space(20.);
                centered_card_grid(ui, width, |ui| {
                    card(ui, |ui| {
                        master_zone_brightness(
                            ui,
                            zones,
                            &mut self.p,
                            read_zones.then_some(&self.snap.profile),
                        );
                        caption(
                            ui,
                            tr(
                                "This zone could not be read. Refresh to retry or create a replacement.",
                            ),
                        );
                        ui.horizontal_wrapped(|ui| {
                            for &(k, name) in route(self.pid).model.zones {
                                ui.selectable_value(&mut self.zone, k, tr(name));
                            }
                        });
                        if command(ui, tr("Add unread zone")).clicked() {
                            self.p.lights.insert(zone, Light::for_zone(zone));
                        }
                        ui.separator();
                        individual_zone_controls(
                            ui,
                            zones,
                            &self.p,
                            read_zones.then_some(&self.snap.profile),
                            &mut zone_levels,
                        );
                    });
                });
                for edit in zone_levels {
                    edit.apply(&mut self.p);
                }
                return;
            }
        }
        let mut l = l.unwrap_or_else(|| Light::for_zone(zone));
        let mut before = l;
        let mut on = !l.disabled;
        let mut open_studio = false;
        let sleep_label = self.session_power_label();
        device_columns(ui, |ui, column| {
            if column == 0 {
                shared_catalog_card(
                    ui,
                    None,
                    tr("Choose a mouse zone under … or Advanced Effects."),
                    |ui| {
                        on = master_zone_brightness(
                            ui,
                            zones,
                            &mut self.p,
                            read_zones.then_some(&self.snap.profile),
                        );
                        // Effect editing starts from the updated selected zone.
                        l = zone_light(&self.p, read_zones.then_some(&self.snap.profile), zone)
                            .unwrap_or(l);
                        before = l;
                        ui.separator();
                        individual_zone_controls(
                            ui,
                            zones,
                            &self.p,
                            read_zones.then_some(&self.snap.profile),
                            &mut zone_levels,
                        );
                    },
                );
                profile_switch_off_card(ui, &mut self.p.options, sleep_label);
                return;
            }
            shared_catalog_card(
                ui,
                None,
                tr("Effects are stored per zone. Use Advanced Effects to choose a zone."),
                |ui| {
                    clicked_ambient = effects_heading(ui, ambient);
                    if let Some(i) = lighting_effect_mode(ui, usize::from(self.desk.advanced)) {
                        self.desk.advanced = i == 1;
                    }
                    if self.desk.advanced {
                        ui.horizontal_wrapped(|ui| {
                            open_studio = command(ui, tr("Open Studio")).clicked();
                            for &(k, name) in route(self.pid).model.zones {
                                ui.selectable_value(&mut self.zone, k, tr(name));
                            }
                        });
                    } else {
                        ui.label(tr(
                            "Quick Effects update all mouse zones. Use Advanced for one zone.",
                        ));
                    }
                    ui.separator();
                    let picked =
                        preset::profile_effect_choice(ui, &mut l, |id| Light::available(id, false));
                    let both = shared && Light::available(l.effect, true);
                    let copy = Light::available(l.effect, false)
                        && ui
                            .link(tr(if both {
                                "Copy to mouse and dock zones"
                            } else {
                                "Copy to mouse zones"
                            }))
                            .clicked();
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
                        || zones.iter().all(|&(id, _)| {
                            id == DOCK_ZONE
                                || zone_light(&self.p, read_zones.then_some(&self.snap.profile), id)
                                    .is_some_and(|light| light.matches_effect(&l))
                        });
                    let solid = ui
                        .push_id(
                            (
                                "solid",
                                self.pid,
                                self.snap.slot,
                                zone,
                                &self.p.name,
                                self.desk.advanced,
                            ),
                            |ui| {
                                preset::static_color(
                                    ui,
                                    (uniform && l.effect == 1).then_some(l.rgb),
                                )
                            },
                        )
                        .inner;
                    if let Some(rgb) = solid {
                        l.effect = 1;
                        l.rgb = rgb;
                        l.random = false;
                    }
                    if l.disabled || l.level == 0 {
                        caption(ui, tr("Turn up brightness to see this color."));
                    }
                    if !Light::available(l.effect, false) {
                        return;
                    }
                    preset::profile_effect_parameters(ui, &mut l, false);
                    if !self.p.lights.contains_key(&zone)
                        && command(ui, tr("Add zone to profile")).clicked()
                    {
                        self.p.lights.insert(zone, l);
                    }
                    if l.live() {
                        ui.label(if l.effect == 10 {
                            tr("Local playback level · app must stay open")
                        } else {
                            tr("Live effect · app must stay open")
                        });
                    }
                    if l != before || solid.is_some() || (picked && !uniform) {
                        if quick_mouse {
                            apply_quick_effect(
                                &mut self.p,
                                read_zones.then_some(&self.snap.profile),
                                zones,
                                l,
                            );
                        }
                        self.p.lights.insert(zone, l);
                    }
                },
            );
            shared_catalog_card(
                ui,
                None,
                tr(
                    "Applies a temporary brightness reduction on wireless connections during pointer movement.",
                ),
                |ui| {
                    let native = self.snap.native_dim.is_some();
                    let p = &mut self.p.options;
                    dimming_fields(
                        ui,
                        &mut p.dim,
                        &mut p.percent,
                        (!native).then_some(FeatureDisclosure::software_with_origin(true, false)),
                        on,
                        |ui| {
                            if !on {
                                caption(ui, tr("Brightness off"));
                            }
                            ui.label(if native {
                                tr("Dim the mouse during wireless use with its onboard sensor.")
                            } else {
                                tr("Local fallback uses pointer movement while UnSynapsed is running.")
                            });
                        },
                    );
                    caption(
                        ui,
                        if p.dim {
                            tr(
                                "Normal brightness returns after 3 seconds without pointer movement.",
                            )
                        } else {
                            tr(
                                "The lighting will revert to normal brightness after 3 seconds of inactivity.",
                            )
                        },
                    );
                },
            );
        });
        // A missing draft entry is inserted only after an explicit edit of
        // a known zone. Preserve effects and any other changes in this frame.
        for edit in zone_levels {
            edit.apply(&mut self.p);
        }
        if self.desk.advanced {
            let width = device_width(ui, true);
            centered_card_grid(ui, width, |ui| {
                ui.vertical(|ui| {
                    ui.set_width(card_column_width(width, width >= CARD_GRID_BREAKPOINT));
                    self.device_scene_controls(
                        ui,
                        crate::studio::Output::Mouse,
                        route(self.pid).pid,
                    );
                });
            });
        }
        if let Some(entry) = clicked_ambient {
            self.follow_ambient_entry(entry);
        } else if open_studio {
            self.open_studio(crate::studio::Output::Mouse);
        }
    }

    pub(super) fn calibration(&mut self, ui: &mut Ui) {
        let width = device_width(ui, false);
        ui.add_space(20.);
        centered_card_grid(ui, width, |ui| {
            if !self.desk.banner_closed {
                compact_card(ui, |ui| {
                    heading(ui, tr("MOUSE MAT SURFACE CALIBRATION"));
                    caption(
                        ui,
                        tr(
                            "Your Razer gaming mouse delivers immensely accurate tracking straight out of the box. To experience another level of precision, set a tracking distance and use Asymmetric Cut-Off to dynamically adjust its lift-off and landing distance across every surface.",
                        ),
                    );
                    if command(ui, tr("Close")).clicked() {
                        self.desk.banner_closed = true;
                    }
                });
            }
            shared_catalog_card(
                ui,
                None,
                tr(
                    "Choose a tracking distance and save the calibration. The sensor is checked again after writing.",
                ),
                |ui| {
                    let mut asymmetric = self.p.tracking.asymmetric;
                    let header = CardHeaderSwitch::reserve(
                        ui,
                        tr("Smart Tracking"),
                        Some(tr("Asymmetric Cut-Off")),
                    );
                    hardware::tracking_mode_header(ui, header, &mut asymmetric);
                    self.p.switch_tracking(asymmetric);
                    let v = &mut self.p.tracking;
                    let initial = v.clone();
                    *v = v.canonical();
                    // This profile-backed page is the dedicated Naga V3 Pro
                    // route, whose sensor uses the Orca 5 Plus distance scale.
                    let family = crate::catalog::calibration::Family::Orca;
                    let mut distances = if v.asymmetric {
                        let [lift, land] = v.rails();
                        crate::catalog::calibration::Distances::Asymmetric { lift, land }
                    } else {
                        crate::catalog::calibration::Distances::Standard(v.lift / 50 + 1)
                    };
                    hardware::tracking_editor_body(ui, family, &mut distances);
                    match distances {
                        crate::catalog::calibration::Distances::Surface(_) => {}
                        crate::catalog::calibration::Distances::Standard(distance) => {
                            v.lift = (distance.saturating_sub(1)) * 50;
                            v.land = 0;
                        }
                        crate::catalog::calibration::Distances::Asymmetric { lift, land } => {
                            v.set_rails(lift, land);
                        }
                    }
                    *v = v.canonical();
                    self.p.has_tracking |= *v != initial;
                    let staged = v.canonical();
                    let readback = self.snap.tracking.clone();
                    let old = readback.as_ref();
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
                    ui.separator();
                    caption(ui, message);
                    ui.horizontal_wrapped(|ui| {
                        if let Some(before) = old.filter(|_| self.online) {
                            if self.ready() && command(ui, tr("Read sensor")).clicked() {
                                self.send(Job::ReadTracking);
                                return;
                            }
                            if *before != staged
                                && self.ready()
                                && command(ui, tr("SAVE")).clicked()
                            {
                                if self.mouse_preview() && !self.live_mouse() {
                                    if self.save_profile_tracking() {
                                        self.msg = "Saved calibration to the local preview.".into();
                                    }
                                } else {
                                    self.confirmation =
                                        Some(Job::Tracking(self.pid, before.clone(), staged));
                                }
                            }
                        } else if self.pending.is_none() && command(ui, tr("Read sensor")).clicked()
                        {
                            self.send(if self.online {
                                Job::ReadTracking
                            } else {
                                Job::Open(0)
                            });
                        }
                    });
                },
            );
        });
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
                    check_option(ui, &mut self.p.eco, tr("Cap polling at the low battery threshold"));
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
fn shared_dedicated_lighting_fields_do_not_change_a_profile_on_open() {
    let ctx = Context::default();
    for (dock, effect) in [
        (false, 1),
        (false, 2),
        (false, 5),
        (false, 6),
        (true, 4),
        (true, 6),
    ] {
        for disabled in [false, true] {
            for level in [0, 47, 100] {
                let mut light = Light {
                    disabled,
                    level,
                    effect,
                    ..Light::default()
                };
                let before = light;
                for width in [360., 520.] {
                    offscreen_frame(
                        &ctx,
                        RawInput {
                            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 960.))),
                            ..Default::default()
                        },
                        |ui| {
                            shared_catalog_card(ui, None, "", |ui| {
                                profile_brightness(ui, &mut light, None)
                            });
                            card(ui, |ui| {
                                preset::profile_effect_choice(ui, &mut light, |id| {
                                    Light::available(id, dock)
                                });
                                preset::profile_effect_parameters(ui, &mut light, false);
                            });
                        },
                    );
                    assert_eq!(light, before);
                }
            }
        }
    }
}

#[test]
fn shared_dimming_fields_preserve_native_and_profile_drafts() {
    let ctx = Context::default();
    for enabled in [true, false] {
        for mut on in [true, false] {
            for mut selected in 0..=2 {
                let before = (on, selected);
                offscreen_frame(&ctx, RawInput::default(), |ui| {
                    shared_catalog_card(ui, None, "", |ui| {
                        dimming_fields(ui, &mut on, &mut selected, None, enabled, |_| {});
                    });
                });
                assert_eq!((on, selected), before);
            }
        }
    }
}

#[test]
fn localized_mouse_lighting_keeps_zone_names_and_effect_controls_visible() {
    let ctx = Context::default();
    let mut app = App::workspace(&ctx);
    app.pid = DOCK;
    app.page = Screen::Lighting;
    app.p.options.minutes = 7;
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
            if !app.online {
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
                        .unwrap_or_else(|| panic!("{} missing {value:?}", language.code()))
                };
                let display = bounds_for(tr("When display is turned off"));
                let idle = bounds_for(tr("When idle for (minutes)"));
                if let Some(label) = app.session_power_label() {
                    let sleep = bounds_for(tr(label));
                    assert!(sleep.bottom() <= display.top(), "{language:?}");
                }
                assert!(display.bottom() <= idle.top(), "{language:?}");
                // The shared slider localizes its endpoints and value badge.
                for minutes in [1, 7, 15] {
                    let label = trf!("{0} min", minutes);
                    assert!(idle.bottom() <= bounds_for(&label).top(), "{language:?}");
                }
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

#[test]
fn quick_effects_reach_verified_mouse_zones_without_changing_unrelated_lights() {
    let chosen = Light {
        effect: 1,
        rgb: [3, 14, 15],
        ..Light::default()
    };
    let other = Light {
        level: 54,
        disabled: true,
        speed: 3,
        ..Light::default()
    };
    let read = Profile {
        lights: [(1, chosen), (4, other)].into(),
        ..Profile::default()
    };
    let mut profile = Profile {
        lights: [(1, chosen), (98, other), (DOCK_ZONE, other)].into(),
        ..Profile::default()
    };
    let zones = [
        (1, "Logo"),
        (4, "Wheel"),
        (3, "Unavailable"),
        (DOCK_ZONE, "Dock"),
    ];
    apply_quick_effect(&mut profile, Some(&read), &zones, chosen);
    assert_eq!(
        profile.lights[&4],
        Light {
            effect: 1,
            rgb: chosen.rgb,
            ..other
        }
    );
    assert_eq!(profile.lights[&1], chosen);
    assert_eq!(profile.lights[&DOCK_ZONE], other);
    assert_eq!(profile.lights[&98], other);
    assert!(!profile.lights.contains_key(&3));
    // An explicit offline edit can populate the supported zones of an empty draft.
    let mut offline = Profile::default();
    offline.lights.clear();
    apply_quick_effect(&mut offline, None, &zones, chosen);
    assert_eq!(offline.lights.len(), 3);
    assert!(
        offline
            .lights
            .values()
            .all(|light| light.matches_effect(&chosen))
    );
}

#[test]
fn dedicated_zone_brightness_uses_verified_reads_without_creating_unread_zones() {
    let light = Light {
        level: 42,
        rgb: [10, 20, 30],
        ..Default::default()
    };
    let mut profile = Profile::default();
    profile.lights.clear();
    let mut read = profile.clone();
    read.lights.insert(4, light);
    assert_eq!(zone_light(&profile, Some(&read), 4), Some(light));
    assert_eq!(zone_light(&profile, None, 4), Some(Light::for_zone(4)));
    assert_eq!(zone_light(&profile, Some(&read), 1), None);
    assert!(profile.lights.is_empty());
    ZoneBrightnessEdit {
        id: 4,
        baseline: light,
        disabled: None,
        level: None,
    }
    .apply(&mut profile);
    assert!(profile.lights.is_empty());
    ZoneBrightnessEdit {
        id: 4,
        baseline: light,
        disabled: None,
        level: Some(65),
    }
    .apply(&mut profile);
    let edited = Light { level: 65, ..light };
    assert_eq!(zone_light(&profile, Some(&read), 4), Some(edited));
    assert_eq!(profile.lights.len(), 1);
}

#[test]
fn dedicated_zone_brightness_master_keeps_colors_and_dock_separate() {
    let mut profile = Profile::default();
    profile.lights.clear();
    let first = Light {
        level: 20,
        rgb: [10, 20, 30],
        ..Light::for_zone(1)
    };
    let second = Light {
        level: 80,
        rgb: [40, 50, 60],
        ..Light::for_zone(4)
    };
    let dock = Light::for_zone(DOCK_ZONE);
    profile.lights.insert(DOCK_ZONE, dock);
    apply_master_zone_brightness(&mut profile, vec![(1, first), (4, second)], None, Some(65));
    assert_eq!(profile.lights[&1], Light { level: 65, ..first });
    assert_eq!(
        profile.lights[&4],
        Light {
            level: 65,
            ..second
        }
    );
    assert_eq!(profile.lights[&DOCK_ZONE], dock);
    assert_eq!(profile.lights.len(), 3);
}
