//! Saving an assignment is the opt-in. Hardware ownership and saved
//! preferences are independent, so transient disconnects can release the
//! device without forgetting which individual controls to restore.
use super::*;

const SCROLL_WARNING: &str = "The volume wheel may scroll while special keys use software mode. Stop playback to release these controls.";
const MODIFIER_HINT: &str =
    "Save an action on this profile’s Hypershift layer to enable the modifier.";

fn automatic_rows(
    ui: &mut Ui,
    p: &Product,
    rules: &[local::Rule],
    inactive: &[(u32, &str)],
    wheels: u32,
    playing: bool,
) {
    for (i, rule) in rules.iter().enumerate() {
        if !inactive.iter().any(|(mask, _)| mask & (1 << i) != 0) {
            ui.colored_label(if playing { GREEN } else { SOFT }, playback_label(p, rule));
        }
    }
    for &(mask, reason) in inactive {
        ui.separator();
        ui.label(trf!("Saved, inactive · {0}", notice(reason)));
        if mask & wheels != 0 {
            caption(ui, tr(SCROLL_WARNING));
        }
        for (i, rule) in rules.iter().enumerate() {
            if mask & (1 << i) != 0 {
                caption(ui, playback_label(p, rule));
            }
        }
    }
}

impl App {
    /// Follow an explicit profile selection without re-approving any keys.
    /// A failed preferences write must not restart the old controls behind
    /// an editor showing the new profile.
    pub(in crate::ui) fn select_local_playback(&mut self, pid: u16, name: &str) -> bool {
        let Some(mut plan) = self.local_approvals().get(&pid).cloned() else {
            return true;
        };
        if plan.selection() == Some(name) {
            return true;
        }
        if !self.stop_playback(pid) {
            return false;
        }
        plan.select(name);
        if !self.save_local_approval(pid, plan) {
            self.playback_failed(
                pid,
                "The assignments changed. Save the controls you want to use again.".into(),
            );
            return false;
        }
        self.playback_errors.remove(&pid);
        true
    }

    fn playback_name(&self, p: &Product) -> Option<&str> {
        let set = self.library.products.get(&p.model)?;
        Some(
            self.local_approvals()
                .get(&p.pid)
                .map_or(&set.selected, |a| a.target(set)),
        )
    }

    pub(in crate::ui) fn saved_local_inputs(&mut self, p: &Product, ids: &[&str]) {
        self.saved_input_layer(p, ids, false);
    }

    pub(in crate::ui::product_page) fn saved_input_layer(
        &mut self,
        p: &Product,
        ids: &[&str],
        shift: bool,
    ) {
        // A local profile is shared by the cable and receiver. Clearing
        // its wheel must retire both approvals, even for a disconnected
        // transport, without arming any unrelated controls.
        if let Some(wheel) = inputs::volume_wheel(p)
            && let Some(set) = self.library.products.get(&p.model)
            && !ids.is_empty()
            && ids
                .iter()
                .all(|id| wheel.contains(id) && !set.entries[&set.selected][0].contains_key(*id))
        {
            let name = set.selected.clone();
            let active = self
                .playback
                .keys()
                .copied()
                .filter(|pid| PRODUCTS[pid].model == p.model)
                .collect::<Vec<_>>();
            for pid in active {
                self.stop_playback(pid);
            }
            self.edit_local_approvals(p.model, |plan| plan.forget(&name, ids));
            self.hardware.message = "Local wheel override cleared.".into();
            return;
        }
        let mut plan = self
            .local_approvals()
            .get(&p.pid)
            .cloned()
            .unwrap_or_default();
        let preview = self.catalog_preview(p.pid);
        if preview {
            plan.forget_layer(&self.library.products[&p.model].selected, ids, shift);
        } else if let Err(e) =
            plan.record_layer(p, &self.library, self.local_stick_mode(p), ids, shift)
        {
            self.info(format!(
                "Assignment saved. Could not prepare local playback. {e:#}"
            ));
            return;
        }
        self.playback_errors.remove(&p.pid);
        let linked = !self.shift_shortcuts(p.pid).is_empty() || self.mouse_hold(p.pid).is_some();
        let approved = self
            .library
            .products
            .get(&p.model)
            .is_some_and(|s| plan.requested_with(s, linked));
        let needs_standard = shift && !preview && plan.awaits_standard(p, &self.library, ids);
        let awaits_target = !preview
            && approved
            && self
                .library
                .products
                .get(&p.model)
                .is_some_and(|s| plan.awaits_target(p, s, linked));
        let dormant =
            !preview && !linked && plan.awaits_modifier(p, &self.library, self.local_stick_mode(p));
        if !self.stop_playback(p.pid) || !self.save_local_approval(p.pid, plan) {
            return;
        }
        self.saved_locally(
            p.pid,
            approved && !preview && !awaits_target && !self.hardware.radios.contains_key(&p.pid),
        );
        self.hardware.message = if preview {
            "Preview saved. This edit is inactive."
        } else if needs_standard {
            "Save a supported Standard assignment first"
        } else if awaits_target {
            MODIFIER_HINT
        } else if dormant {
            self.keypad_shift_hint(p)
        } else if !approved {
            "Local assignment cleared."
        } else if self.hardware.radios.contains_key(&p.pid) {
            "Saved. Local playback needs a USB cable or the device’s original receiver."
        } else if !self.hardware.connected.contains(&p.pid) {
            "Saved. Local playback will start when the device connects."
        } else if self.foreground_inputs(p.pid) {
            "Saved. Local playback is waiting for the other session to finish."
        } else {
            "Saved. Starting local playback…"
        }
        .into();
    }

    pub(in crate::ui) fn playback_failed(&mut self, pid: u16, reason: String) {
        if let Some(name) = self.playback_name(&PRODUCTS[&pid]) {
            self.playback_errors.insert(pid, (name.to_owned(), reason));
        }
    }
    pub(super) fn playback_error(&self, p: &Product) -> Option<&str> {
        let name = self.playback_name(p)?;
        self.playback_errors
            .get(&p.pid)
            .filter(|(n, _)| n == name)
            .map(|(_, e)| e.as_str())
    }
    pub(super) fn restore_playback(&mut self, _ctx: &Context, errors: &mut Vec<String>) {
        if self.closing
            || self.stopped
            || self.load_error.is_some()
            || self.import_modal()
            || self.recorder.is_some()
            || self.editor.game_take.is_some()
            || self.pending.is_some()
            || self.local_approvals().is_empty()
        {
            return;
        }
        let candidates = self
            .local_approvals()
            .iter()
            .filter_map(|(&pid, a)| {
                if a.paused
                    || self.playback.contains_key(&pid)
                    // Don't take over the keypad twice while the mouse opens.
                    || self.opening_mouse_link(pid)
                    || !self.hardware.connected.contains(&pid)
                    || self.hardware.radios.contains_key(&pid)
                    || !local::supported(pid)
                    || self.foreground_inputs(pid)
                    || self.local_playback_inactive(pid)
                    || self.product.opened(pid) && self.product.preview && self.product.edit_locally
                {
                    return None;
                }
                let p = PRODUCTS.get(&pid)?;
                let set = self.library.products.get(&p.model)?;
                let keys = self.shift_shortcuts(pid);
                let mouse = self.mouse_hold(pid);
                let linked = !keys.is_empty() || mouse.is_some();
                (self.playback_error(p).is_none()
                    && a.requested_with(set, linked)
                    && !a.awaits_target(p, set, linked))
                .then_some((pid, keys, mouse))
            })
            .collect::<Vec<_>>();
        // A locked or elevated desktop cannot accept playback. Poll only
        // while there is an approved, connected session waiting to resume.
        #[cfg(windows)]
        if !candidates.is_empty() && !crate::foreground::interactive() {
            _ctx.request_repaint_after(Duration::from_secs(1));
            return;
        }
        for (pid, keys, mouse) in candidates {
            let p = &PRODUCTS[&pid];
            let eight =
                self.local_approvals()[&pid].stick_mode(p, &self.library.products[&p.model]);
            match local::Session::resume(
                pid,
                &self.library,
                eight,
                self.worker.input_mode(),
                self.keypad_arrival(pid),
                &self.local_approvals()[&pid].with_links(keys, mouse),
            ) {
                Ok(Some(session)) => {
                    self.worker.follow_keymap(&session);
                    self.playback.insert(pid, session);
                }
                Ok(None) => self.playback_failed(
                    pid,
                    "The assignments changed. Save the controls you want to use again.".into(),
                ),
                Err(e) => {
                    self.playback_failed(pid, format!("{e:#}"));
                    errors.push(format!(
                        "{} · Saved, but local playback could not start. {e:#}",
                        p.name
                    ));
                }
            }
        }
    }

    pub(super) fn automatic_panel(&mut self, ui: &mut Ui, p: &Product) -> bool {
        if let Some(s) = self.playback.get(&p.pid).filter(|s| s.automatic()) {
            caption(ui, trf!("Local key playback · {0}", s.profile()));
            if s.identifying() {
                ui.label(tr("Turn the wheel once to identify its input. The first turn can still change volume or scroll."));
            } else if s.playing() {
                caption(
                    ui,
                    tr(
                        "These controls work while UnSynapsed runs. Save another assignment to update playback.",
                    ),
                );
            } else {
                caption(
                    ui,
                    tr("Starting local playback. Release the controls and center any thumbstick."),
                );
            }
            let inactive = s.inactive();
            automatic_rows(ui, p, &s.rules, inactive, s.wheels(), s.playing());
            if !inactive.is_empty() && command(ui, tr("Retry playback")).clicked() {
                // The normal restore path revalidates approvals and ownership.
                // A failed release remains a blocking error.
                self.stop_playback(p.pid);
                return true;
            }
            if command(ui, tr("Stop playback")).clicked() {
                let mut plan = self
                    .local_approvals()
                    .get(&p.pid)
                    .cloned()
                    .unwrap_or_default();
                plan.paused = true;
                self.stop_playback(p.pid);
                if !self.save_local_approval(p.pid, plan) {
                    self.playback_failed(
                        p.pid,
                        "Playback stopped. The pause could not be saved.".into(),
                    );
                }
            }
            return true;
        }
        if self.playback.contains_key(&p.pid) {
            return false;
        }
        if let Some(msg) = self.playback_error(p) {
            ui.label(trf!("Saved, inactive · {0}", notice(msg)));
        }
        if let Some(a) = self.local_approvals().get(&p.pid)
            && self.library.products.get(&p.model).is_some_and(|s| {
                a.requested_with(
                    s,
                    !self.shift_shortcuts(p.pid).is_empty() || a.mouse_shift.is_some(),
                )
            })
            && (a.paused || self.playback_error(p).is_some())
        {
            let label = if a.paused {
                tr("Resume playback")
            } else {
                tr("Retry playback")
            };
            if command(ui, label).clicked() {
                let mut plan = a.clone();
                plan.paused = false;
                if self.save_local_approval(p.pid, plan) {
                    self.playback_errors.remove(&p.pid);
                }
                return true;
            }
        }
        false
    }
}

#[test]
fn a_waiting_modifier_has_a_translated_save_hint() {
    for &language in Language::ALL {
        language.activate();
        assert_eq!(notice(MODIFIER_HINT), tr(MODIFIER_HINT));
        if language != Language::English {
            assert_ne!(tr(MODIFIER_HINT), MODIFIER_HINT);
        }
    }
    Language::English.activate();
}

#[test]
fn inactive_wheel_turns_are_separate_from_the_working_media_key_in_every_language() {
    let ctx = Context::default();
    configure(&ctx);
    let p = &PRODUCTS[&0x0228];
    let mut lib = crate::model::Library::default();
    let set = lib.products.entry(p.model).or_default();
    let layer = &mut set.entries.get_mut("Default").unwrap()[0];
    let [down, up] = inputs::volume_wheel(p).unwrap();
    for id in [down, up, "DKM_KBMK_04"] {
        layer.insert(id.into(), Assignment::default());
    }
    let (rules, warnings, defaults) = local::playback_rules(p, &lib, false);
    assert!(warnings.is_empty());
    assert_eq!(defaults, 0);
    assert_eq!(rules.len(), 3);
    let click = p
        .layout()
        .buttons
        .iter()
        .find(|b| b.id == "DKM_KBMK_04")
        .unwrap();
    let key = rules.iter().position(|r| r.input == click.label).unwrap();
    let turns = 7 ^ (1 << key);
    let reason = "Replacing volume on Windows requires a device filter.";
    for &language in Language::ALL {
        language.activate();
        configure_fonts(&ctx);
        let frame = crate::ui::offscreen_frame(
            &ctx,
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(380., 800.))),
                ..Default::default()
            },
            |ui| automatic_rows(ui, p, &rules, &[(turns, reason)], turns, true),
        );
        let labels = frame
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                Shape::Text(t) => Some(t.galley.text()),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(labels[0], playback_label(p, &rules[key]));
        assert_eq!(labels[1], trf!("Saved, inactive · {0}", tr(reason)));
        assert_eq!(labels[2], tr(SCROLL_WARNING));
        if language != Language::English {
            assert_ne!(labels[2], SCROLL_WARNING);
        }
        for (i, rule) in rules.iter().enumerate() {
            let label = playback_label(p, rule);
            assert_eq!(labels[3..].contains(&label.as_str()), i != key);
        }
    }
    Language::English.activate();
}
