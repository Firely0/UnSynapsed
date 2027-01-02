//! A saved timeline alone grants no startup access. Arm the approved outputs
//! once when the workspace loads and defer each until its device is ready.
use super::*;
use serde::{Deserialize, Serialize};

#[cfg(test)]
mod tests;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(in crate::ui) struct Startup {
    pub name: String,
    #[serde(flatten)]
    pub scope: Scope,
    #[serde(default)]
    pub content: [u8; 32],
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(in crate::ui) struct Scope {
    // This is the same opaque, persistent USB/receiver-child identity as
    // reconnect settings. The worker also checks the current USB arrival.
    pub endpoint: String,
    pub profile: Option<String>,
    pub local: bool,
    pub slot: Option<Slot>,
}

impl Startup {
    pub(in crate::ui) fn follow(&mut self, old: &str, new: Option<&str>) -> bool {
        if self.scope.profile.as_deref() != Some(old) {
            return true;
        }
        self.scope.profile = new.map(str::to_owned);
        new.is_some()
    }
    // Empty names are forbidden for saved timelines. Reserve this versioned
    // marker for an explicit opt-in to the approved ARGB profile's live presets.
    // Old builds will discard it as an orphan, not play a different timeline.
    const ARGB_QUICK: [u8; 32] = *b"UnSynapsed ARGB quick startup v1";
    const FRAME_QUICK: [u8; 32] = *b"UnSynapsed frame quick start v1!";

    pub(in crate::ui) fn is_frame_quick(&self, target: Output) -> bool {
        matches!(target, Output::Product(model) if model != crate::catalog::strips::USB)
            && self.name.is_empty()
            && self.content == Self::FRAME_QUICK
    }

    fn frame_quick(scope: Scope) -> Self {
        Self {
            name: String::new(),
            scope,
            content: Self::FRAME_QUICK,
        }
    }

    pub(in crate::ui) fn is_argb_quick(&self, target: Output) -> bool {
        target == Output::Product(crate::catalog::strips::USB)
            && self.name.is_empty()
            && self.content == Self::ARGB_QUICK
    }

    fn argb_quick(scope: Scope) -> Self {
        Self {
            name: String::new(),
            scope,
            content: Self::ARGB_QUICK,
        }
    }

    // Earlier versions preserve foreign preferences, including grants, but
    // may delete a timeline and create another one with the same name.
    // Bind to this output's saved playback data, never to editor state.
    pub(in crate::ui) fn fingerprint(target: Output, program: &Program) -> Option<[u8; 32]> {
        use ring::digest::{SHA256, digest};
        let selected = program.for_output(target);
        let Program::Layers(t) = selected.as_ref() else {
            return None;
        };
        if !selected.startup_safe(target) {
            return None;
        }
        // Keep existing approvals valid only for the original unrotated
        // geometry. With a room center the device extent affects playback.
        let legacy = (target, t.length, t.level, &t.layers, &t.positions);
        let bytes = if t.has_orientation() {
            serde_json::to_vec(&(
                legacy,
                &t.orientations,
                t.has_canvas_center().then_some(&t.extents),
            ))
        } else {
            serde_json::to_vec(&legacy)
        }
        .ok()?;
        digest(&SHA256, &bytes).as_ref().try_into().ok()
    }
}

impl State {
    // A foreground action can win the race with a delayed startup probe.
    // Cancel only the affected outputs, including when the edit later fails.
    pub(in crate::ui) fn yield_startup(&mut self, job: &Job) {
        if self.startup.is_empty() {
            return;
        }
        let pid = match job {
            Job::Scene(group, _) => {
                self.startup.retain(|t, _| !group.targets.contains_key(t));
                return;
            }
            Job::GlobalBrightness(request, _) => {
                self.startup.retain(|target, _| match target {
                    Output::Mouse | Output::Dock => request.targets.dedicated.is_none(),
                    Output::Product(model) => !request
                        .targets
                        .products
                        .keys()
                        .any(|pid| PRODUCTS.get(pid).is_some_and(|p| &p.model == model)),
                });
                return;
            }
            Job::Edit(_, _, Section::Lights | Section::All, _, fields) if fields.restoring => {
                return;
            }
            Job::Edit(_, _, Section::Lights | Section::All, p, _)
            | Job::Apply(Section::Lights | Section::All, p, _) => {
                self.startup.retain(|t, _| t.dedicated() != Some(p.target));
                return;
            }
            Job::DockLight(_, Some(_)) => {
                self.startup.remove(&Output::Dock);
                return;
            }
            #[cfg(windows)]
            Job::LightingOwner(pid, _) => *pid,
            Job::Change(c) if c.control.device_lighting() => c.pid,
            Job::PlayFire(review, _) => review.unit().pid,
            Job::QuickLighting(p) => p.pid,
            Job::Backlight(r, _) => r.pid,
            Job::PowerLight(r) => r.pid,
            Job::LightingRule(r) => r.pid,
            _ => return,
        };
        if let Some(p) = PRODUCTS.get(&pid) {
            self.startup.remove(&Output::model(p.model));
        }
    }
}

impl App {
    #[cfg(test)]
    pub(in crate::ui) fn follow_startup_profile(
        &mut self,
        model: u16,
        old: &str,
        new: Option<&str>,
    ) {
        let target = Output::model(model);
        if let Some(approval) = self.startup_lighting().get(&target)
            && approval.scope.profile.as_deref() == Some(old)
        {
            let mut renamed = approval.clone();
            let keep = renamed.follow(old, new);
            self.save_startup_lighting(target, keep.then_some(renamed));
        }
    }

    // Explicitly granting lighting management again permits one fresh attempt
    // for an already approved Quick Effect, not arbitrary Studio timelines.
    pub(in crate::ui) fn paused_quick_outputs(&self) -> Vec<Output> {
        self.startup_lighting()
            .iter()
            .filter_map(|(&target, approval)| {
                ((approval.is_frame_quick(target) || approval.is_argb_quick(target))
                    && self.output_paused(target))
                .then_some(target)
            })
            .collect()
    }

    pub(in crate::ui) fn rearm_quick_outputs(&mut self, paused: Vec<Output>) {
        for target in paused {
            if self.output_paused(target) {
                continue;
            }
            let Output::Product(model) = target else {
                continue;
            };
            let Some(pid) = self.hardware.profile_connection(model) else {
                continue;
            };
            let Some(unit) = self.hardware.arrival(pid) else {
                continue;
            };
            if !self.hardware.connected.contains(&pid)
                || self.devices.current.is_some_and(|(peer, _)| peer != unit)
                || self.hardware.units.iter().any(|peer| peer.pid == unit.pid)
                || !self
                    .startup_lighting()
                    .get(&target)
                    .is_some_and(|approval| {
                        (approval.is_frame_quick(target) || approval.is_argb_quick(target))
                            && approval.scope.endpoint == unit.endpoint(pid).folder()
                    })
            {
                continue;
            }
            self.studio.refresh_panel(pid);
            self.studio.startup.insert(target, Some((pid, unit)));
        }
    }

    fn startup_ready(&self, ctx: &Context) -> bool {
        !self.studio.startup.is_empty()
            && !self.hardware.lighting_disabled
            && !self.hardware.inventory_failed()
            && !self.devices.desktop_unavailable
            && self.devices.lighting_retry.is_none()
            && self.load_error.is_none()
            && !self.closing
            && !self.stopped
            && !self.exit_after_io
            && !self.close_after_edits
            && self.welcome.is_none()
            && self.recorder.is_none()
            && self.editor.game_take.is_none()
            && self.scan.is_none()
            && !self.desk.games_open
            && self.desk.message.is_none()
            && !self.import_modal()
            && !self.studio_modal_open()
            && !self.assignment_pending()
            && !self.product.memory_busy()
            && !self.edits_pending()
            && !ctx.input(|i| i.pointer.primary_down() || i.pointer.primary_released())
            && self.scene_ready()
    }

    pub(in crate::ui) fn poll_studio_lighting(&mut self, ctx: &Context, holding_wheel: bool) {
        // Both jobs use send(), which ends a held DPI gesture even between
        // wheel ticks. A Hybrid transition can also end before release, so
        // consume its conflicting startup now without queuing any work.
        if holding_wheel {
            let mut armed = std::mem::take(&mut self.studio.startup);
            armed.retain(|&target, _| {
                self.startup_endpoint(target)
                    .is_none_or(|(_, unit)| !self.hybrid_blocks_startup(unit))
            });
            self.studio.startup = armed;
            return;
        }
        self.poll_panels(ctx);
        self.poll_startup_lighting(ctx);
    }

    pub(super) fn scene_unit(&self, pid: u16) -> Option<Unit> {
        let unit = self.hardware.arrival(pid)?;
        if unit.bluetooth
            || !self.hardware.allows_lighting(pid)
            || !self.hardware.allows_lighting(unit.pid)
            || !self.reconnect.verified(pid, unit)
            || self.devices.current.is_some_and(|(peer, _)| peer != unit)
            || self.hardware.units.iter().any(|peer| peer.pid == unit.pid)
        {
            return None;
        }
        Some(unit)
    }

    // Match the approved connection even before the first panel probe.
    // A failed probe or an existing owner must not turn into an automatic
    // start when the user later retries a read or releases that owner.
    fn startup_endpoint(&self, target: Output) -> Option<(u16, Unit)> {
        let approval = self.startup_lighting().get(&target)?;
        let pid = match target {
            Output::Product(model) => self.hardware.profile_connection(model)?,
            Output::Mouse | Output::Dock => route(self.pid).pid,
        };
        let unit = self.scene_unit(pid)?;
        (!self.resume.waiting(pid) && approval.scope.endpoint == unit.endpoint(pid).folder())
            .then_some((pid, unit))
    }

    pub(super) fn startup_panel_due(
        &self,
        ctx: &Context,
        target: Output,
        pid: u16,
        unit: Unit,
    ) -> bool {
        self.studio
            .startup
            .get(&target)
            .is_some_and(|route| route.is_none_or(|old| old == (pid, unit)))
            && self.startup_ready(ctx)
            && self.startup_endpoint(target) == Some((pid, unit))
            && !self.startup_conflict(target, pid, unit)
    }

    fn startup_approval(&self, target: Output, name: &str, program: &Program) -> Option<Startup> {
        if !self.scene_supported(program, target) {
            return None;
        }
        Some(Startup {
            name: name.into(),
            scope: self.startup_target(target)?,
            content: Startup::fingerprint(target, program)?,
        })
    }

    fn startup_target(&self, target: Output) -> Option<Scope> {
        if !self.can_play_target(target) {
            return None;
        }
        let (pid, unit) = self.scene_route(target)?;
        if self.scene_unit(pid) != Some(unit) {
            return None;
        }
        let (profile, local, slot) = if let Output::Product(model) = target {
            let panel = self.panel(model)?;
            let (selected, local) = self.panel_playback_profile(panel)?;
            (Some(selected.to_owned()), local, panel.slot().cloned())
        } else {
            let device = target.dedicated()?;
            let local = device == Target::Mouse && self.live_mouse();
            if device == Target::Mouse && self.mouse_preview() && !local {
                return None;
            }
            let profile = self.selected_profile(device).map(|p| p.name.clone());
            (profile, local, Some(self.current_mouse_slot()?))
        };
        Some(Scope {
            endpoint: unit.endpoint(pid).folder(),
            profile,
            local,
            slot,
        })
    }

    fn startup_conflict(&self, target: Output, pid: u16, unit: Unit) -> bool {
        self.playing_on(target)
            || self.brightness_rule(target, pid)
            || self.lighting_taken(target, pid, unit)
    }

    pub(super) fn brightness_rule(&self, target: Output, pid: u16) -> bool {
        self.hardware.lighting_rules.contains_key(&pid)
            || target
                .dedicated()
                .is_some_and(|t| self.snap.rules.contains_key(&t))
    }

    /// Lighting that nobody asked for with a press must not replace these.
    pub(super) fn lighting_taken(&self, target: Output, pid: u16, unit: Unit) -> bool {
        self.studio.requested.contains_key(&target)
            || self.game_owns_profile(pid)
            || self.hybrid_blocks_startup(unit)
            // The Windows Tartarus V2 exception permits an inspection only.
            || self.playback.get(&pid).is_some_and(|s| s.replacing() != 0 && s.needs_mode())
            || self.hardware.power_rules.contains_key(&pid)
            || self.worker.chroma.get().is_some_and(|feed| target.game_pending(&feed.snapshot()))
    }

    fn argb_startup_program(&self, target: Output) -> Option<Program> {
        let pid = crate::catalog::strips::USB;
        if target != Output::Product(pid) {
            return None;
        }
        let panel = self.prepared_panel(pid)?;
        if panel.pid != pid || panel.frame_check().is_err() {
            return None;
        }
        let map = panel.port_map()?;
        let (name, _) = self.panel_playback_profile(&panel)?;
        let prefs = self.library.products.get(&pid)?.preferences.get(name)?;
        if prefs.get(&crate::catalog::presets::port_key(
            None,
            crate::catalog::presets::LINK_PORTS,
        )) != Some(&crate::product::Preference::Toggle(false))
            && crate::catalog::presets::from_preferences(|k| {
                prefs.get(&crate::catalog::presets::port_key(None, k))
            })
            .ok()
            .flatten()
            .is_some_and(|v| panel.argb_native_plan(v).is_some())
        {
            return None;
        }
        let ids: Vec<_> = map
            .visible()
            .map(|c| c.region)
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let program = crate::studio::quick::make(pid, &ids, Some(&map), |k| prefs.get(k)).ok()?;
        (program.argb_startup_safe(target) && panel.supports(&program)).then_some(program)
    }

    fn quick_startup_scope(&self, target: Output) -> Option<Scope> {
        let mut scope = self.startup_target(target)?;
        // For devices with no onboard profile slots, a local editor's
        // session-only activation flag must not change its saved profile identity.
        if scope.slot.is_none() {
            scope.local = false;
        }
        Some(scope)
    }

    pub(in crate::ui) fn argb_startup_controls(&mut self, ui: &mut Ui, target: Output) {
        let mut on = self
            .startup_lighting()
            .get(&target)
            .is_some_and(|approval| approval.is_argb_quick(target));
        let scope = self
            .argb_startup_program(target)
            .and_then(|_| self.quick_startup_scope(target));
        let label = tr("Auto play on startup");
        let changed = ui
            .push_id(("argb-quick-startup", self.scene_scope(target)), |ui| {
                ui.add_enabled(on || scope.is_some(), Checkbox::new(&mut on, label))
                    .on_hover_text(tr("Startup playback uses this device, connection and profile."))
                    .on_disabled_hover_text(tr(
                        "The current device layout can’t play this effect. Refresh and check the connected ports.",
                    ))
                    .changed()
            })
            .inner;
        if changed {
            if !on {
                self.save_startup_lighting(target, None);
            } else if let Some(scope) = scope {
                self.save_startup_lighting(target, Some(Startup::argb_quick(scope)));
            }
        }
    }

    fn frame_quick_startup_program(&self, target: Output) -> Option<Program> {
        let Output::Product(model) = target else {
            return None;
        };
        let panel = self.prepared_panel(model)?;
        let (name, _) = self.panel_playback_profile(&panel)?;
        let prefs = self.library.products.get(&model)?.preferences.get(name)?;
        if !crate::catalog::presets::together(model, false, |k| prefs.get(k)) {
            return None;
        }
        let program =
            panel.quick_frame(|k| prefs.get(&crate::catalog::presets::port_key(None, k)))?;
        program.frame_quick_startup_safe(target).then_some(program)
    }

    // Successful explicit play opts the saved linked Quick Effect into
    // startup for the exact reviewed profile. Never approve audio/screen
    // capture or replace an existing explicit Studio scene grant.
    pub(super) fn remember_frame_quick_startup(&mut self, target: Output, program: &Program) {
        if !program.frame_quick_startup_safe(target)
            || self.frame_quick_startup_program(target).as_ref() != Some(program)
            || self
                .startup_lighting()
                .get(&target)
                .is_some_and(|a| !a.is_frame_quick(target))
        {
            return;
        }
        if let Some(scope) = self.quick_startup_scope(target) {
            let approval = Startup::frame_quick(scope);
            if self.startup_lighting().get(&target) != Some(&approval) {
                self.save_startup_lighting(target, Some(approval));
            }
        }
    }

    pub(in crate::ui) fn forget_frame_quick_startup(&mut self, target: Output) {
        if self
            .startup_lighting()
            .get(&target)
            .is_some_and(|a| a.is_frame_quick(target))
        {
            self.save_startup_lighting(target, None);
        }
    }

    pub(in crate::ui) fn forget_argb_quick_startup(&mut self, target: Output) {
        if self
            .startup_lighting()
            .get(&target)
            .is_some_and(|a| a.is_argb_quick(target))
        {
            self.save_startup_lighting(target, None);
        }
    }

    pub(in crate::ui) fn poll_startup_lighting(&mut self, ctx: &Context) {
        if !self.startup_ready(ctx) {
            return;
        }
        let next = self.studio.startup.iter().find_map(|(&target, &expected)| {
            if self.output_paused(target)
                || self
                    .scene_route(target)
                    .is_some_and(|route| self.devices.reset_lighting.contains(&route))
            {
                return Some((target, false));
            }
            if let Some((pid, unit)) = expected
                && (self.hardware.arrival(pid) != Some(unit)
                    || self
                        .scene_route(target)
                        .is_some_and(|route| route != (pid, unit)))
            {
                return Some((target, false));
            }
            let (pid, unit) = self.startup_endpoint(target)?;
            if self.startup_conflict(target, pid, unit)
                || matches!(self.studio.panels.get(&pid), Some((old, Err(_))) if *old == unit)
            {
                return Some((target, false));
            }
            (self.can_play_target(target) && self.scene_route(target) == Some((pid, unit)))
                .then_some((target, true))
        });
        let Some((target, ready)) = next else { return };
        // A conflict, changed profile or failed worker preflight consumes
        // this attempt too. Never take over later when the other owner stops.
        self.studio.startup.remove(&target);
        if !self.studio.startup.is_empty() {
            ctx.request_repaint();
        }
        if !ready {
            return;
        }
        let approval = self.startup_lighting()[&target].clone();
        let (title, program) = if approval.is_argb_quick(target) {
            if self.quick_startup_scope(target).as_ref() != Some(&approval.scope) {
                return;
            }
            let Some(program) = self.argb_startup_program(target) else {
                return;
            };
            ("Quick Effects".into(), program)
        } else if approval.is_frame_quick(target) {
            if self.quick_startup_scope(target).as_ref() != Some(&approval.scope) {
                return;
            }
            let Some(program) = self.frame_quick_startup_program(target) else {
                return;
            };
            ("Quick Effects".into(), program)
        } else {
            let Some(timeline) = self.timelines().get(&approval.name) else {
                return;
            };
            let program = saved_playback(timeline);
            if self
                .startup_approval(target, &approval.name, &program)
                .as_ref()
                != Some(&approval)
            {
                return;
            }
            (approval.name.clone(), program)
        };
        self.play_scene(Run {
            title,
            startup: Some(Box::new(approval)),
            targets: [(target, program)].into(),
            routes: BTreeMap::new(),
            game: false,
            start: Instant::now(),
        });
    }

    pub(in crate::ui) fn startup_lighting_controls(
        &mut self,
        ui: &mut Ui,
        saved: Option<&str>,
        program: &Program,
    ) {
        let mut targets: BTreeSet<_> = self
            .scene_outputs()
            .into_iter()
            .filter(|&t| self.can_play_target(t) && self.scene_supported(program, t))
            .collect();
        // Revocation must also work when a device is absent or another
        // controller owns it. Only the saved timeline can show that grant.
        targets.extend(
            self.startup_lighting()
                .iter()
                .filter_map(|(&t, s)| (Some(s.name.as_str()) == saved).then_some(t)),
        );
        if targets.is_empty() {
            caption(ui, tr("No compatible lighting zones"));
        }
        for target in targets {
            self.startup_checkbox(ui, target, saved, program.startup_safe(target));
        }
    }

    pub(super) fn startup_checkbox(
        &mut self,
        ui: &mut Ui,
        target: Output,
        saved: Option<&str>,
        safe: bool,
    ) {
        let existing = self
            .startup_lighting()
            .get(&target)
            .filter(|s| Some(s.name.as_str()) == saved);
        let mut on = existing.is_some();
        let scope = saved
            .filter(|_| safe)
            .and_then(|_| self.startup_target(target));
        let unavailable = on && scope.as_ref() != existing.map(|s| &s.scope);
        let reason = if saved.is_none() {
            tr("Save an effect in Studio first.")
        } else if !safe {
            tr("Start Audio Meter and key-triggered effects manually.")
        } else {
            tr("The selected onboard profile changed or the device is offline.")
        };
        let label = trf!("Play on {0} when UnSynapsed opens", output_name(target));
        let id = (
            "studio-startup",
            self.scene_scope(target),
            saved,
            self.studio.revision,
        );
        let changed = ui
            .push_id(id, |ui| {
                ui.add_enabled(on || scope.is_some(), Checkbox::new(&mut on, label))
                    .on_hover_text(tr(
                        "Startup playback uses this device, connection and profile.",
                    ))
                    .on_disabled_hover_text(reason)
                    .changed()
            })
            .inner;
        if unavailable || saved.is_some() && scope.is_none() {
            caption(ui, reason);
        }
        if changed {
            if !on {
                self.save_startup_lighting(target, None);
            } else if let Some(name) = saved
                && let Some(t) = self.timelines().get(name)
                && let Some(approval) = self.startup_approval(target, name, &saved_playback(t))
            {
                self.save_startup_lighting(target, Some(approval));
            }
        }
    }
}
