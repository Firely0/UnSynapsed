//! Review a local profile before writing or export a saved slot directly.
use super::*;
use crate::device::{OnboardRequest, OnboardReview};

pub(super) struct Dialog {
    name: String,
    slot: u8,
    cycle: bool,
    step: Step,
}

enum Step {
    Choose,
    Reading,
    Exporting,
    Review(Box<OnboardReview>),
}

fn suggested_slot(library: &Library, name: &str) -> u8 {
    // These are local hints only. Occupancy comes from the device review.
    let slots = &library.onboard;
    (1..=5)
        .find(|n| slots.get(n).is_some_and(|s| s == name))
        .or_else(|| (2..=5).find(|n| !slots.contains_key(n)))
        .unwrap_or(1)
}

impl Dialog {
    fn source<'a>(&self, library: &'a Library) -> Option<&'a Profile> {
        let mut matching = library
            .profiles
            .iter()
            .filter(|p| p.target == Target::Mouse && p.name == self.name);
        let profile = matching.next()?;
        matching.next().is_none().then_some(profile)
    }

    fn unchanged(&self, request: &OnboardRequest, library: &Library) -> bool {
        self.slot == request.slot
            && self.cycle == request.cycle
            && self.source(library) == Some(&request.profile)
            && request.macros == library.macros
    }

    fn choices(&mut self, ui: &mut Ui, app: &App) {
        overline(ui, tr("ONBOARD SLOT"));
        ui.horizontal_wrapped(|ui| {
            for n in 1..=5 {
                ui.selectable_value(&mut self.slot, n, trf!("Slot {0}", n));
            }
        });
        if let Some(name) = app.library.onboard.get(&self.slot) {
            caption(ui, trf!("Last saved here by UnSynapsed · {0}", name));
        }
        if self.slot == 1 {
            caption(
                ui,
                tr("Slot 1 is the mouse’s default profile. Its onboard name stays “Default”."),
            );
        }
        if app.online && (1..=5).contains(&app.snap.slot) {
            caption(ui, trf!("Active on the mouse · Slot {0}", app.snap.slot));
        }
        caption(
            ui,
            tr(
                "Export reads the selected slot and its macros without changing the mouse. Power, calibration, live effects and app rules are outside the slot.",
            ),
        );
        if !app.online {
            ui.label(tr("Connect and refresh the mouse to read its profiles."));
        }
        ui.separator();
        if self.name.is_empty() {
            caption(
                ui,
                tr(
                    "To write a new profile to the mouse, choose … > Device options > Save local profile first.",
                ),
            );
            return;
        }
        overline(ui, tr("LOCAL MOUSE PROFILE"));
        caption(
            ui,
            tr(
                "Save each profile to a different slot. Assign a cycle button in each one so you can switch back.",
            ),
        );
        ComboBox::from_id_salt("onboard-source")
            .width(ui.available_width())
            .truncate()
            .selected_text(&self.name)
            .show_ui(ui, |ui| {
                for profile in &app.library.profiles {
                    if profile.target == Target::Mouse
                        && ui
                            .selectable_label(self.name == profile.name, &profile.name)
                            .clicked()
                    {
                        self.name.clone_from(&profile.name);
                        self.slot = suggested_slot(&app.library, &self.name);
                        ui.close();
                    }
                }
            });
        ui.add_space(6.);
        ui.checkbox(
            &mut self.cycle,
            tr("Set the rear top and underside buttons to Profile Cycle up"),
        );
        ui.separator();
        caption(
            ui,
            tr(
                "Saves DPI stages, wheel settings, assigned buttons, macros and supported mouse lighting. Slots exclude live effects, power settings, calibration, dock polling and smart switching rules.",
            ),
        );
        if self.source(&app.library).is_none() {
            ui.label(tr("Choose a uniquely named mouse profile."));
        } else {
            caption(ui, tr("Review reads the mouse without changing it."));
        }
    }
}

/// Only from a directory read. Neither the local name index nor the
/// number of macro records can identify a free profile slot.
pub(super) fn capacity(
    pid: u16,
    limit: u8,
    slots: &std::collections::BTreeMap<u8, String>,
) -> String {
    let used = slots.keys().filter(|id| (1..=limit).contains(*id)).count();
    if crate::catalog::onboard::spec(pid).is_some_and(|s| s.controller()) {
        trf!("Controller presets · {0}", used)
    } else {
        trf!(
            "Free profile slots · {0} of {1}",
            usize::from(limit) - used,
            limit
        )
    }
}

fn assignments(p: &Profile) -> impl Iterator<Item = String> + '_ {
    p.maps.iter().filter_map(|(&key, b)| {
        if b.kind == ActionKind::SavedSetting {
            return None;
        }
        let layer = if key & 256 != 0 {
            "HyperShift"
        } else {
            tr("Standard")
        };
        let button = trf!("Button {0}", key & 255);
        let action = if b.kind.is_macro() {
            let name = p
                .macro_names
                .get(&key)
                .map_or(tr("Macro • name unavailable"), String::as_str);
            match b.kind {
                ActionKind::MacroHeld => trf!("{0} · held", name),
                ActionKind::MacroToggle => trf!("{0} · toggle", name),
                _ => format!("{name} × {}", b.count),
            }
        } else {
            b.encode().map_or_else(
                |_| tr(b.kind.label()).to_owned(),
                |v| action_text(&v, |_| String::new()),
            )
        };
        Some(format!("{layer} · {button} → {action}"))
    })
}

pub(super) fn standalone_heading(ui: &mut Ui) {
    ui.strong(tr("Available without UnSynapsed after saving"));
    caption(
        ui,
        tr("A stored shortcut sends its keys. App actions still need UnSynapsed running."),
    );
}

fn standalone(ui: &mut Ui, review: &OnboardReview) {
    let p = review.request.prepared();
    standalone_heading(ui);
    caption(
        ui,
        format!(
            "{} · {} {} Hz · {} · {}",
            tr("DPI stages"),
            tr("Polling rate"),
            review.desktop_rate(),
            tr("Scroll Wheel"),
            tr("Smart Dimming")
        ),
    );
    let lights = route(WIRED)
        .model
        .zones
        .iter()
        .filter(|(id, _)| p.lights.get(id).is_some_and(|l| !l.live()))
        .map(|(_, name)| tr(name))
        .collect::<Vec<_>>();
    if !lights.is_empty() {
        caption(ui, format!("{} · {}", tr("Lighting"), lights.join(", ")));
    }
    let rows = assignments(&p).collect::<Vec<_>>();
    let count = rows.len();
    if count > 0 {
        ui.collapsing(format!("{} ({count})", tr("Button assignments")), |ui| {
            for row in rows {
                ui.add(Label::new(row).wrap());
            }
        });
    }
}

fn preview(ui: &mut Ui, review: &OnboardReview, library: &Library) -> bool {
    let request = &review.request;
    let slot = request.slot;
    let name = &request.profile.name;
    let occupant = review.slots.get(&slot);
    let allowed = slot == 1
        || occupant.is_none_or(|owner| owner == name)
        || request
            .expected
            .as_ref()
            .zip(review.key.as_ref())
            .is_some_and(|(want, actual)| want.matches(actual));
    ui.label(trf!("“{0}” → Slot {1}", name, slot));
    caption(ui, capacity(WIRED, 5, &review.slots));
    if let Some([x, y]) = request.profile.stages.get(request.profile.active) {
        caption(ui, trf!("Active sensitivity · {0} × {1} DPI", x, y));
    }
    ui.separator();
    for n in 1..=5 {
        let label = review.slots.get(&n).map_or(tr("Empty"), String::as_str);
        let mut text = trf!("Slot {0}    {1}", n, label);
        if n == review.active {
            text.push_str("  •  ");
            text.push_str(tr("Active"));
        }
        ui.colored_label(if slot == n { GREEN } else { INK }, text);
    }
    if !allowed {
        ui.label(tr("A different profile owns this slot. Go back and choose an empty slot or one with the same name."));
        return false;
    }
    if slot == 1 {
        if let Some(previous) = library.onboard.get(&1) {
            caption(
                ui,
                trf!("Last saved to Default by UnSynapsed · {0}", previous),
            );
        }
        ui.label(tr(
            "This updates the default profile. Its onboard name stays “Default”.",
        ));
    } else if occupant.is_some() {
        ui.label(trf!(
            "This updates the copy of “{0}” in slot {1}.",
            name,
            slot
        ));
    } else {
        ui.label(trf!("This creates “{0}” in slot {1}.", name, slot));
    }
    if review.mode == 3 {
        ui.label(tr(
            "The mouse will switch from driver mode to standalone mode.",
        ));
    }
    if request.cycle {
        ui.label(tr("Both the rear top and underside buttons will cycle up in this slot and in the local profile."));
    }
    if review.slots.len() == 1 && occupant.is_some() {
        caption(ui, tr("Save a second slot before using Profile Cycle."));
    }
    ui.separator();
    standalone(ui, review);
    ui.separator();
    if review.missing.is_empty() {
        ui.label(tr("No new macro uploads needed."));
    } else {
        overline(ui, tr("NEW ONBOARD MACROS"));
        for item in &review.missing {
            ui.label(format!("• {}", item.sequence.name));
            if !item.keep.is_empty() {
                caption(
                    ui,
                    trf!(
                        "Save as a new version. Keep earlier macro IDs {0} for other assignments.",
                        item.keep
                            .iter()
                            .map(u16::to_string)
                            .collect::<Vec<_>>()
                            .join(", ")
                    ),
                );
            }
        }
        caption(ui, tr("Existing macros will be kept."));
    }
    caption(
        ui,
        tr("Keep the mouse connected. An interrupted transfer may leave partial changes."),
    );
    true
}

impl App {
    pub(super) fn supports_onboard(&self) -> bool {
        matches!(self.pid, WIRED | DONGLE | DOCK)
    }

    pub(super) fn clear_onboard(&mut self) {
        self.onboard = None;
    }

    pub(super) fn discard_mouse_review(&mut self) {
        if self
            .onboard
            .as_ref()
            .is_some_and(|d| matches!(d.step, Step::Reading | Step::Review(_)))
        {
            self.clear_onboard();
            if self.msg == "Review the destination before saving to the mouse." {
                self.msg = "The device or profile changed. Review it again.".into();
            }
        }
    }

    pub(super) fn open_onboard(&mut self) {
        self.desk.more = false;
        self.desk.assignment = false;
        if !self.supports_onboard() || !self.save_profile_edits() {
            return;
        }
        let profile = self.selected_profile(Target::Mouse).or_else(|| {
            self.library
                .profiles
                .iter()
                .find(|p| p.target == Target::Mouse)
        });
        self.onboard = Some(Dialog {
            name: profile.map(|p| p.name.clone()).unwrap_or_default(),
            slot: profile
                .map(|p| suggested_slot(&self.library, &p.name))
                .unwrap_or_else(|| self.snap.slot.clamp(1, 5)),
            cycle: false,
            step: Step::Choose,
        });
    }

    pub(super) fn review_changed_mouse(&mut self, name: &str, slot: u8) {
        if !self.ready()
            || !self.supports_onboard()
            || self.library.onboard.get(&slot).is_none_or(|s| s != name)
        {
            return;
        }
        let Some(expected) = self.library.mouse_slot(slot) else {
            return;
        };
        let dialog = Dialog {
            name: name.to_owned(),
            slot,
            cycle: false,
            step: Step::Reading,
        };
        let Some(profile) = dialog.source(&self.library).cloned() else {
            return;
        };
        let request = OnboardRequest {
            profile,
            slot,
            expected: Some(expected),
            cycle: false,
            macros: self.library.macros.clone(),
        };
        self.onboard = Some(dialog);
        self.send(Job::ReviewOnboard(Box::new(request)));
        if self.pending.is_none() {
            self.clear_onboard();
        }
    }

    pub(super) fn onboard_reviewed(&mut self, completed: bool, review: Box<OnboardReview>) {
        if !completed {
            return;
        }
        if self.ready()
            && let Some(d) = &mut self.onboard
            && matches!(d.step, Step::Reading)
            && d.unchanged(&review.request, &self.library)
        {
            d.step = Step::Review(review);
            self.msg = "Review the destination before saving to the mouse.".into();
        } else {
            self.clear_onboard();
            self.msg = "Onboard preview closed. No changes made.".into();
        }
    }

    pub(super) fn onboard_exported(&mut self, slot: u8, snapshot: Library, warnings: Vec<String>) {
        if self
            .onboard
            .as_ref()
            .is_some_and(|d| matches!(d.step, Step::Exporting) && d.slot == slot)
        {
            self.clear_onboard();
            self.msg = format!("Read slot {slot}. Choose where to save the profile.");
            self.export_snapshot(snapshot, WIRED, warnings);
        } else {
            self.msg = "Export cancelled. No file was written.".into();
        }
    }

    pub(super) fn onboard_review_failed(&mut self, message: &str) {
        if let Some(d) = &mut self.onboard
            && matches!(d.step, Step::Reading | Step::Exporting)
        {
            d.step = Step::Choose;
            self.info(message);
        }
    }

    pub(super) fn onboard_dialog(&mut self, ctx: &Context) {
        self.recheck_profile_review();
        if self.desk.message.is_some() || self.confirmation.is_some() {
            return;
        }
        let Some(mut d) = self.onboard.take() else {
            return;
        };
        let mut close = false;
        let mut back = false;
        let mut proceed = false;
        let mut activate = None;
        let mut export = false;
        let dialog = Modal::new(Id::new("onboard-profiles")).show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 64.).clamp(260., 488.));
            heading(ui, tr("Onboard profiles"));
            let mut allowed = false;
            ScrollArea::vertical()
                .id_salt(("onboard-step", std::mem::discriminant(&d.step)))
                .max_height((ctx.content_rect().height() - 170.).max(110.))
                .show(ui, |ui| match &d.step {
                    Step::Choose => {
                        d.choices(ui, self);
                        if self.hardware.lighting_paused(route(self.pid).pid) {
                            caption(ui, tr("Saving a mouse profile includes lighting. Enable Manage device lighting in Settings to save it."));
                        }
                        allowed = !self.hardware.lighting_paused(route(self.pid).pid) && d.source(&self.library).is_some();
                    }
                    Step::Reading | Step::Exporting => {
                        ui.spinner();
                        ui.label(tr("Checking slots and macros on the mouse…"));
                    }
                    Step::Review(review) => allowed = preview(ui, review, &self.library),
                });
            ui.add_space(10.);
            ui.horizontal_wrapped(|ui| {
                close = command(ui, tr("Cancel")).clicked();
                let label = match &d.step {
                    Step::Reading | Step::Exporting => return,
                    Step::Choose => {
                        let text = trf!("Export slot {0}…", d.slot);
                        if d.name.is_empty() {
                            export = primary(ui, &text, self.ready());
                            return;
                        }
                        export = ui
                            .add_enabled_ui(self.ready(), |ui| command(ui, text).clicked())
                            .inner;
                        if let Some(selection) = self.mouse_slot_selection(d.slot)
                            && self.ready()
                            && command(ui, trf!("Switch to slot {0}", d.slot)).clicked()
                        {
                            activate = Some(selection);
                        }
                        tr("Review")
                    }
                    Step::Review(_) => {
                        back = command(ui, tr("Back")).clicked();
                        tr("Save to mouse")
                    }
                };
                proceed = primary(ui, label, allowed && self.ready());
            });
        });
        if close || dialog.should_close() {
            return;
        }
        if export {
            self.send(Job::ExportOnboard(self.pid, d.slot));
            if self.pending.is_some() {
                d.step = Step::Exporting;
                self.onboard = Some(d);
            }
            return;
        }
        if let Some(selection) = activate {
            self.request_switch(selection);
            return;
        }
        if back {
            d.step = Step::Choose;
        } else if proceed {
            match std::mem::replace(&mut d.step, Step::Choose) {
                Step::Choose => {
                    let Some(profile) = d.source(&self.library) else {
                        return;
                    };
                    let request = OnboardRequest {
                        profile: profile.clone(),
                        expected: self
                            .library
                            .mouse_slot(d.slot)
                            .filter(|_| self.library.onboard.get(&d.slot) == Some(&profile.name)),
                        macros: self.library.macros.clone(),
                        slot: d.slot,
                        cycle: d.cycle,
                    };
                    d.step = Step::Reading;
                    self.onboard = Some(d);
                    self.send(Job::ReviewOnboard(Box::new(request)));
                    return;
                }
                Step::Review(review) => {
                    if !d.unchanged(&review.request, &self.library) {
                        self.info("The local profile or macro library changed. Review the transfer again.");
                    } else {
                        self.send(Job::StoreOnboard(review));
                    }
                    return;
                }
                Step::Reading | Step::Exporting => {}
            }
        }
        self.onboard = Some(d);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn review_uses_the_saved_mouse_copy_and_rejects_stale_choices() {
        let profile = Profile::default();
        let mut library = Library {
            profiles: vec![
                Profile {
                    target: Target::Dock,
                    ..profile.clone()
                },
                profile.clone(),
            ],
            ..Default::default()
        };
        let mut dialog = Dialog {
            name: profile.name.clone(),
            slot: 2,
            cycle: true,
            step: Step::Reading,
        };
        let request = OnboardRequest {
            slot: 2,
            expected: None,
            profile,
            cycle: true,
            macros: vec![],
        };
        assert!(dialog.unchanged(&request, &library));
        dialog.slot = 1;
        assert!(!dialog.unchanged(&request, &library));
        dialog.slot = 2;
        library.macros.push(Sequence::default());
        assert!(!dialog.unchanged(&request, &library));
        library.macros.clear();
        library.profiles[1].stages[0] = [1200, 1200];
        assert!(!dialog.unchanged(&request, &library));
    }

    #[test]
    fn export_without_a_local_profile_targets_the_active_slot_and_ignores_a_cancelled_read() {
        let mut app = App::workspace(&Context::default());
        app.pid = DONGLE;
        app.online = true;
        app.snap.slot = 3;
        app.open_onboard();
        let dialog = app.onboard.as_ref().unwrap();
        assert_eq!(dialog.slot, 3);
        assert!(dialog.source(&app.library).is_none());
        app.clear_onboard();
        let snapshot = Library {
            profiles: vec![Profile::default()],
            ..Default::default()
        };
        app.onboard_exported(3, snapshot, vec![]);
        assert!(!app.import_modal());
        assert_eq!(app.library, Library::default());
    }

    #[test]
    fn suggest_named_slot_or_an_unused_non_default_slot() {
        let mut library = Library::default();
        assert_eq!(suggested_slot(&library, "Work"), 2);
        library.onboard.insert(2, "Work".into());
        assert_eq!(suggested_slot(&library, "Work"), 2);
        assert_eq!(suggested_slot(&library, "Play"), 3);
    }

    #[test]
    fn standalone_review_uses_the_prepared_layers_and_excludes_unchanged_buttons() {
        let mut profile = Profile::default();
        profile
            .maps
            .insert(3, Binding::new(ActionKind::SavedSetting));
        profile
            .maps
            .insert(260, Binding::new(ActionKind::MacroHeld));
        profile.macro_names.insert(260, "Save".into());
        let r = OnboardRequest {
            slot: 1,
            expected: None,
            profile,
            macros: vec![],
            cycle: true,
        };
        let rows = assignments(&r.prepared()).collect::<Vec<_>>();
        assert_eq!(rows.len(), 3);
        assert!(
            rows.iter()
                .any(|s| s.starts_with("HyperShift") && s.ends_with("Save · held"))
        );
        assert!(rows.iter().any(|s| s.contains("Button 14")));
        assert!(rows.iter().any(|s| s.contains("Button 128")));
    }
}
