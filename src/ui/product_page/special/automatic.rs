//! Saving an assignment is the opt-in. Hardware ownership and saved
//! preferences are independent, so transient disconnects can release the
//! device without forgetting which individual controls to restore.
use super::*;

impl App {
    pub(in crate::ui) fn saved_local_inputs(&mut self, p: &Product, ids: &[&str]) {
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
            plan.forget(&self.library.products[&p.model].selected, ids);
        } else if let Err(e) = plan.record(p, &self.library, self.local_stick_mode(p), ids) {
            self.info(format!(
                "Assignment saved. Could not prepare local playback. {e:#}"
            ));
            return;
        }
        self.playback_errors.remove(&p.pid);
        let approved = self
            .library
            .products
            .get(&p.model)
            .is_some_and(|s| plan.requested(s));
        if !self.stop_playback(p.pid) || !self.save_local_approval(p.pid, plan) {
            return;
        }
        self.hardware.message = if preview {
            "Preview saved. This edit is inactive."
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
        if let Some(set) = self.library.products.get(&PRODUCTS[&pid].model) {
            self.playback_errors
                .insert(pid, (set.selected.clone(), reason));
        }
    }
    pub(super) fn playback_error(&self, p: &Product) -> Option<&str> {
        let set = self.library.products.get(&p.model)?;
        self.playback_errors
            .get(&p.pid)
            .filter(|(n, _)| n == &set.selected)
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
                    || !self.hardware.connected.contains(&pid)
                    || self.hardware.radios.contains_key(&pid)
                    || !local::supported(pid)
                    || self.foreground_inputs(pid)
                    || self.catalog_inactive(pid, false)
                    || self.product.opened(pid) && self.product.preview && self.product.edit_locally
                {
                    return None;
                }
                let p = PRODUCTS.get(&pid)?;
                let set = self.library.products.get(&p.model)?;
                (self.playback_error(p).is_none() && a.requested(set)).then_some(pid)
            })
            .collect::<Vec<_>>();
        // A locked or elevated desktop cannot accept playback. Poll only
        // while there is an approved, connected session waiting to resume.
        #[cfg(windows)]
        if !candidates.is_empty() && !crate::foreground::interactive() {
            _ctx.request_repaint_after(Duration::from_secs(1));
            return;
        }
        for pid in candidates {
            let p = &PRODUCTS[&pid];
            let eight =
                inputs::stick_preference(p, &self.library.products[&p.model]).unwrap_or(false);
            match local::Session::resume(
                pid,
                &self.library,
                eight,
                self.worker.input_mode(),
                &self.local_approvals()[&pid],
            ) {
                Ok(Some(session)) => {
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
            for rule in &s.rules {
                ui.colored_label(
                    if s.playing() { GREEN } else { SOFT },
                    playback_label(p, rule),
                );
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
            && self
                .library
                .products
                .get(&p.model)
                .is_some_and(|s| a.requested(s))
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
