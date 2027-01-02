//! Profile and window transitions all share one unsaved-changes check.
use super::*;

pub(in super::super) enum Intent {
    New(Option<Output>),
    Load(String),
    Delete(String),
    Exit,
    ExitAnyway,
}
impl Preferences {
    fn unique_scene(&self, base: &str) -> String {
        let base = base.trim();
        let mut i = 1;
        let mut name = base.to_owned();
        while self.scene_name_taken(&name) {
            i += 1;
            name = format!("{base} ({i})");
        }
        name
    }
    fn remove_timeline(&mut self, name: &str) {
        self.timelines.remove(name);
        self.hue.retarget(name, None);
        self.imported_games
            .retain_mut(|g| g.follow_scene(name, None));
        self.startup_lighting.retain(|_, s| s.name != name);
        self.retarget_aside(name, None);
        self.global.retain(|link| !link.uses_scene(name));
        for game in self.games.values_mut() {
            game.scenes.retain(|_, s| s != name);
        }
    }
    fn write_timeline(&mut self, e: &Editor) -> Result<()> {
        e.validate(self)?;
        ensure!(
            e.loaded
                .as_deref()
                .is_none_or(|old| self.timelines.contains_key(old)),
            "The original timeline has changed."
        );
        let name = e.name.trim();
        if let Some(old) = e.loaded.as_deref()
            && old != name
        {
            ensure!(
                self.timelines.remove(old).is_some(),
                "The original timeline has changed."
            );
            self.hue.retarget(old, Some(name));
            self.retarget_aside(old, Some(name));
            self.imported_games
                .retain_mut(|g| g.follow_scene(old, Some(name)));
            for scene in self.startup_lighting.values_mut().filter(|s| s.name == old) {
                scene.name = name.into();
            }
            for link in &mut self.global {
                link.rename_scene(old, name);
            }
            for game in self.games.values_mut() {
                for reference in game.scenes.values_mut().filter(|s| *s == old) {
                    *reference = name.into();
                }
            }
        }
        self.startup_lighting.retain(|&target, s| {
            if s.name != name {
                return true;
            }
            let Some(content) = Startup::fingerprint(target, &Program::Layers(e.draft.clone()))
            else {
                return false;
            };
            s.content = content;
            true
        });
        self.timelines.insert(name.into(), e.draft.clone());
        Ok(())
    }

    fn write_timeline_copy(&mut self, e: &Editor) -> Result<String> {
        e.draft.validate()?;
        let name = self.unique_scene(&trf!(
            "{0} copy",
            e.name.trim().chars().take(37).collect::<String>()
        ));
        ensure!(
            !name.is_empty() && name.len() <= 256 && !name.chars().any(char::is_control),
            "Use a shorter name without control characters."
        );
        self.timelines.insert(name.clone(), e.draft.clone());
        Ok(name)
    }
}
/// The switch beside Apply.
pub(super) fn auto_apply(ui: &mut Ui, on: &mut bool) {
    field_switch(ui, on, tr("Auto apply")).on_hover_text(tr(
        "Edits reach your devices right away. When off, they wait for Apply.",
    ));
}

/// How long an edit rests before Auto apply sends it.
const SETTLE: Duration = Duration::from_millis(200);
/// The least time between the end of one lighting job and the next one that
/// Auto apply starts. Edits made meanwhile are sent together.
const GAP: Duration = Duration::from_millis(500);

/// What Auto apply has seen. Only an edit in the open Studio counts.
#[derive(Default)]
pub(super) struct Follow {
    /// The lighting as it was opened or last sent.
    rested: Option<Timeline>,
    edit: Option<PendingEdit>,
    seen: u64,
}
struct PendingEdit {
    draft: Timeline,
    at: Instant,
    targets: Option<crate::ui::studio::AutoTargets>,
    dragging: bool,
}
impl Follow {
    fn forget(&mut self) {
        self.rested = None;
        self.edit = None;
    }
    /// The Studio is drawn. An edit doesn't outlive a visit to another page.
    fn drawn(&mut self, frame: u64) {
        if frame > self.seen + 1 {
            self.forget();
        }
        self.seen = frame;
    }
    /// An edit has settled and the devices don't have it yet.
    fn due(&mut self, draft: &Timeline, held: bool, lit: bool, now: Instant) -> bool {
        let rested = self.rested.get_or_insert_with(|| draft.clone());
        if !edited(rested, draft, lit) {
            self.edit = None;
            return false;
        }
        if let Some(edit) = &mut self.edit {
            if !edited(&edit.draft, draft, lit) {
                edit.dragging &= held;
                return !held && now.duration_since(edit.at) >= SETTLE;
            }
            // Keep the original destinations through the release frame.
            if edit.dragging {
                edit.draft.clone_from(draft);
                edit.at = now;
                edit.dragging = held;
                return false;
            }
        }
        self.edit = Some(PendingEdit {
            draft: draft.clone(),
            at: now,
            targets: None,
            dragging: held,
        });
        false
    }
    fn sent(&mut self, draft: &Timeline) {
        self.rested = Some(draft.clone());
        self.edit = None;
    }
}
/// The lighting itself changed. Names, groups and hidden layers don't play.
/// Ambient has its own Start, and arranging devices starts nothing by itself.
fn edited(old: &Timeline, new: &Timeline, lit: bool) -> bool {
    let playing = |t: &Timeline| -> Vec<Layer> {
        let layers = t.layers.iter().filter(|l| l.enabled());
        layers
            .cloned()
            .map(|mut l| {
                l.name.clear();
                l.folder = None;
                l
            })
            .collect()
    };
    let desk = |t: &Timeline| {
        let extents = t.has_canvas_center().then(|| t.extents.clone());
        (t.positions.clone(), t.orientations.clone(), extents)
    };
    (old.length, old.level) != (new.length, new.level)
        || old.layers != new.layers && playing(old) != playing(new)
        || lit && desk(old) != desk(new)
}

/// Unsaved lighting for the next start. See `preferences/draft.rs`.
#[derive(Serialize, Deserialize)]
pub(in super::super) struct Draft {
    name: String,
    #[serde(default)]
    loaded: Option<String>,
    #[serde(default)]
    origin: Option<Output>,
    #[serde(default)]
    selected: usize,
    timeline: Timeline,
}
impl Draft {
    pub(in super::super) fn read(saved: &serde_json::Value) -> Option<Self> {
        let draft = Self::deserialize(saved).ok()?;
        draft.timeline.validate().is_ok().then_some(draft)
    }
}
impl Editor {
    /// Update the copy for the next start. Only unsaved lighting needs one.
    /// True when it changed.
    pub(in super::super) fn keep(&self, p: &Preferences, kept: &mut Option<Draft>) -> bool {
        if !self.changed(p) {
            return kept.take().is_some();
        }
        if kept.as_ref().is_some_and(|d| {
            d.name == self.name
                && d.loaded == self.loaded
                && d.origin == self.origin
                && d.selected == self.selected
                && d.timeline == self.draft
        }) || self.draft.validate().is_err()
        {
            return false;
        }
        *kept = Some(Draft {
            name: self.name.clone(),
            loaded: self.loaded.clone(),
            origin: self.origin,
            selected: self.selected,
            timeline: self.draft.clone(),
        });
        true
    }
    /// Never replaces lighting that is already open.
    pub(in super::super) fn recover(&mut self, p: &Preferences, d: &Draft) -> bool {
        if self.loaded.is_some() || self.changed(p) {
            return false;
        }
        self.load(&d.name, d.timeline.clone());
        self.loaded = d
            .loaded
            .clone()
            .filter(|name| p.timelines.contains_key(name));
        self.origin = d.origin;
        self.selected = d.selected.min(self.draft.layers.len() - 1);
        true
    }
    pub(in super::super) fn ambient(&self) -> Option<crate::studio::ambient::Preset> {
        self.draft.ambient
    }
    fn changed(&self, p: &Preferences) -> bool {
        if let Some(old) = self.loaded.as_deref() {
            return old != self.name.trim() || p.timelines.get(old) != Some(&self.draft);
        }
        let mut seed = Timeline::default();
        seed.layers[0].target = self.origin;
        !self.name.trim().is_empty() || self.draft != seed
    }
    /// What the running lighting is called. A draft doesn't need a name to play.
    fn playback_title(&self) -> String {
        match self.name.trim() {
            "" => tr("Timeline").to_owned(),
            name => name.to_owned(),
        }
    }
    fn validate(&self, p: &Preferences) -> Result<()> {
        let name = self.name.trim();
        ensure!(!name.is_empty(), "Enter a timeline name.");
        ensure!(
            name.len() <= 256 && !name.chars().any(char::is_control),
            "Use a shorter name without control characters."
        );
        ensure!(
            (self.loaded.as_deref() == Some(name)
                && p.timelines.contains_key(name)
                && !p.scenes.contains_key(name))
                || !p.scene_name_taken(name),
            "This name is already in use. Choose another name."
        );
        self.draft.validate()?;
        if let Some(old) = &self.loaded {
            p.check_preview_link(old, &self.draft)?;
        }
        Ok(())
    }
    /// Row A of the Studio shell: the Chroma Effect selector, its misc menu
    /// and the timeline name field.
    pub(super) fn header(&mut self, ui: &mut Ui, p: &Preferences) -> (bool, bool, Option<Intent>) {
        let mut action = None;
        let mut save = false;
        let mut copy = false;
        overline(ui, tr("STUDIO"));
        let width = (text_width(ui, tr("New timeline"), 14.) + 44.).max(175.);
        ComboBox::from_id_salt("scene-list")
            .width(width)
            .truncate()
            .selected_text(self.loaded.as_deref().unwrap_or(tr("New timeline")))
            .show_ui(ui, |ui| {
                if ui
                    .selectable_label(self.loaded.is_none(), tr("New timeline"))
                    .clicked()
                {
                    action = Some(Intent::New(None));
                }
                for name in p.timelines.keys() {
                    if ui
                        .selectable_label(self.loaded.as_ref() == Some(name), name)
                        .clicked()
                        && self.loaded.as_ref() != Some(name)
                    {
                        action = Some(Intent::Load(name.clone()));
                    }
                }
                for name in p.scenes_aside() {
                    ui.add_enabled(false, Button::selectable(false, name))
                        .on_disabled_hover_text(tr(
                            "This version can’t play this scene. It stays saved unchanged.",
                        ));
                }
            });
        ui.menu_button("•••", |ui| {
            if ui.button(tr("New timeline")).clicked() {
                action = Some(Intent::New(None));
                ui.close();
            }
            if ui.button(tr("Rename")).clicked() {
                self.focus_name = true;
                ui.close();
            }
            copy = ui
                .add_enabled(
                    self.loaded.is_some() && self.draft.validate().is_ok(),
                    Button::new(tr("Save as copy")),
                )
                .clicked();
            if let Some(name) = &self.loaded
                && ui.button(tr("Remove")).clicked()
            {
                action = Some(Intent::Delete(name.clone()));
                ui.close();
            }
            ui.separator();
            self.transfer_buttons(ui, p);
        });
        let width = (text_width(ui, tr("Timeline name"), 14.) + 16.).max(175.);
        let field = title_field(ui, &mut self.name, "Timeline name", width);
        if std::mem::take(&mut self.focus_name) {
            field.request_focus();
        }
        let can_save = self.changed(p) && self.validate(p).is_ok();
        save |= can_save && field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
        (save, copy, action)
    }
    /// The primary Save button sits at the bottom of the right column.
    pub(super) fn save_button(&mut self, ui: &mut Ui, p: &Preferences) -> bool {
        let can_save = self.changed(p) && self.validate(p).is_ok();
        primary(ui, tr("Save"), can_save)
    }
}
impl App {
    pub(in crate::ui) fn confirming_studio_exit(&self) -> bool {
        matches!(
            self.desk.prefs.studio.pending,
            Some(Intent::Exit | Intent::ExitAnyway)
        )
    }
    pub(in crate::ui) fn studio_modal_open(&self) -> bool {
        let studio = &self.desk.prefs.studio;
        studio.pending.is_some() || studio.files.is_some()
    }
    pub(in crate::ui) fn studio_dirty(&self) -> bool {
        self.desk.prefs.studio.changed(&self.desk.prefs.data)
    }
    pub(in crate::ui) fn open_studio(&mut self, target: Output) {
        if self.defer_assignment(assignment::Leave::Studio(target)) {
            return;
        }
        self.go(Screen::GamerRoom);
        self.desk.prefs.room_tab = super::super::RoomTab::Studio;
        let dirty = self.studio_dirty();
        let editor = &mut self.desk.prefs.studio;
        if editor.loaded.is_none() && !dirty {
            if editor.origin != Some(target) {
                self.studio.load_ambient(None);
            }
            editor.origin = Some(target);
            editor.draft.layers[0].target = Some(target);
            editor.canvas.focus_target(target);
        } else if let Some(index) = editor
            .draft
            .layers
            .iter()
            .position(|l| l.target == Some(target))
            .or_else(|| editor.draft.layers.iter().position(|l| l.target.is_none()))
        {
            editor.selected = index;
            editor.canvas.focus_target(target);
        } else {
            self.studio_request(Intent::New(Some(target)));
        }
    }
    fn store_timeline(&mut self) -> bool {
        let mut next = self.desk.prefs.data.clone();
        if let Err(e) = next.write_timeline(&self.desk.prefs.studio) {
            self.info(format!("{e:#}"));
            return false;
        }
        if !self.commit_studio_edit(next) {
            return false;
        }
        let p = &mut self.desk.prefs;
        let name = p.studio.name.trim().to_owned();
        let old = p.studio.loaded.replace(name.clone());
        p.studio.name.clone_from(&name);
        if let Some(old) = old.filter(|old| old != &name) {
            self.wifi.hue.retarget_scene(&old, Some(&name));
            self.retarget_stand_scene(&old, Some(&name));
        }
        true
    }
    fn store_timeline_copy(&mut self) -> bool {
        let mut next = self.desk.prefs.data.clone();
        let name = match next.write_timeline_copy(&self.desk.prefs.studio) {
            Ok(name) => name,
            Err(e) => {
                self.info(format!("{e:#}"));
                return false;
            }
        };
        // Only change the editor's identity after a successful local save.
        // Existing shortcuts, games and Hue references still point to the original.
        if !self.commit_studio_edit(next) {
            return false;
        }
        let editor = &mut self.desk.prefs.studio;
        editor.loaded = Some(name.clone());
        editor.name = name;
        true
    }
    pub(super) fn studio_request(&mut self, action: Intent) {
        if self.studio_dirty() || matches!(action, Intent::Delete(_)) {
            self.desk.prefs.studio.pending = Some(action);
        } else {
            self.studio_switch(action);
        }
    }
    fn studio_switch(&mut self, action: Intent) {
        if let Intent::Load(name) = &action
            && !self.desk.prefs.data.timelines.contains_key(name)
        {
            return;
        }
        if matches!(action, Intent::New(_) | Intent::Load(_) | Intent::Exit)
            && !self.discard_draft()
        {
            self.desk.prefs.studio.pending = Some(match action {
                Intent::Exit => Intent::ExitAnyway,
                action => action,
            });
            return;
        }
        let p = &mut self.desk.prefs;
        match action {
            Intent::Load(name) => {
                if let Some(draft) = p.data.timelines.get(&name) {
                    self.studio.load_ambient(draft.ambient);
                    p.studio.load(&name, draft.clone());
                }
            }
            Intent::New(target) => {
                self.studio.load_ambient(None);
                p.studio.load("", Timeline::default());
                p.studio.origin = target;
                p.studio.draft.layers[0].target = target;
            }
            Intent::Delete(name) => {
                let mut next = p.data.clone();
                next.remove_timeline(&name);
                if self.commit_studio_edit(next) {
                    self.wifi.hue.retarget_scene(&name, None);
                    self.retarget_stand_scene(&name, None);
                    self.studio_switch(Intent::New(None));
                }
            }
            Intent::Exit | Intent::ExitAnyway => {
                self.desk.prefs.studio.leave = true;
            }
        }
    }
    pub(in crate::ui) fn confirm_studio_exit(&mut self) {
        self.desk.prefs.studio.pending = Some(if self.studio_dirty() {
            Intent::Exit
        } else {
            Intent::ExitAnyway
        });
    }
    pub(in crate::ui) fn studio_dialog(&mut self, ctx: &Context) {
        if self.desk.message.is_some() {
            return;
        }
        if self.desk.prefs.studio.pending.is_none() {
            self.lighting_files(ctx);
        }
        if let Some(action) = self.desk.prefs.studio.pending.take() {
            let mut proceed = false;
            let mut save = false;
            let mut cancel = false;
            let prefs = &mut self.desk.prefs;
            let state = &mut prefs.studio;
            let m = Modal::new(Id::new("studio-change")).show(ctx, |ui| {
                ui.set_width((ctx.content_rect().width() - 48.).clamp(180., 420.));
                if matches!(action, Intent::ExitAnyway) {
                    ui.label(tr("The previous Studio draft could not be removed. It may reopen next time."));
                    ui.horizontal_wrapped(|ui| {
                        cancel = command(ui, tr("Cancel")).clicked();
                        proceed = command(ui, tr("Exit anyway")).clicked();
                    });
                } else if let Intent::Delete(name) = &action {
                    heading(ui, tr("Remove timeline"));
                    ui.label(trf!("Remove “{0}” and its game and shortcut links? Unsaved edits to this timeline will be discarded.", name));
                    ui.horizontal(|ui| {
                        proceed = primary(ui, tr("Remove"), true);
                        cancel = command(ui, tr("Cancel")).clicked();
                    });
                } else {
                    heading(ui, tr("Save lighting changes?"));
                    ui.label(tr("The current Studio timeline has unsaved changes."));
                    // Let the user name a new draft or correct a conflicting
                    // rename without abandoning the requested switch or exit.
                    let width = ui.available_width().min(260.);
                    let field = title_field(ui, &mut state.name, "Timeline name", width);
                    let entered = field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                    if state.loaded.is_none() && !entered && ui.memory(|m| m.focused().is_none()) {
                        field.request_focus();
                    }
                    let valid = state.validate(&prefs.data);
                    if let Err(e) = &valid {
                        caption(ui, notice(e.to_string()));
                    }
                    ui.horizontal_wrapped(|ui| {
                        save = primary(ui, tr("Save"), valid.is_ok());
                        proceed = command(ui, tr("Discard changes")).clicked();
                        cancel = command(ui, tr("Cancel")).clicked();
                    });
                    save |= entered && valid.is_ok();
                }
            });
            if proceed {
                self.studio_switch(action);
            } else if save {
                if self.store_timeline() {
                    self.studio_switch(action);
                } else {
                    // A failed save must not silently cancel a pending switch/exit.
                    // The error is shown by the normal message dialog.
                    self.desk.prefs.studio.pending = Some(action);
                }
            } else if !cancel && !m.should_close() {
                self.desk.prefs.studio.pending = Some(action);
            }
        }
        if std::mem::take(&mut self.desk.prefs.studio.leave) {
            self.finish_exit(ctx);
        }
    }
    pub(in crate::ui) fn edit_ambient_preset(
        &mut self,
        preset: Option<crate::studio::ambient::Preset>,
        dragging: bool,
    ) {
        let editor = &mut self.desk.prefs.studio;
        if editor.draft.ambient != preset {
            let original = editor.draft.clone();
            editor.draft.ambient = preset;
            editor.record_edit(original, dragging);
        }
    }

    pub(in crate::ui) fn ambient_draft(&self) -> &Timeline {
        &self.desk.prefs.studio.draft
    }

    /// With Auto apply on, an edit reaches the devices once it settles.
    fn follow_edits(&mut self, ui: &Ui) {
        let lit = self.scene_lit();
        let on = self.desk.prefs.data.studio_auto_apply;
        let state = &mut self.desk.prefs.studio;
        state.follow.drawn(ui.ctx().cumulative_frame_nr());
        if !on {
            state.follow.forget();
            return;
        }
        if state.draft.validate().is_err() {
            state.follow.forget();
            return;
        }
        let held = ui.input(|i| i.pointer.any_down());
        let due = state.follow.due(&state.draft, held, lit, Instant::now());
        if state.follow.edit.is_none() {
            return;
        }
        let program = crate::ui::studio::saved_playback(&state.draft);
        let ready =
            due && !self.studio_modal_open() && self.scene_ready() && self.scene_rested(GAP);
        if !ready {
            let current = self.auto_apply_targets(&program);
            if let Some(edit) = &mut self.desk.prefs.studio.follow.edit {
                match &mut edit.targets {
                    Some(previous) => previous.restrict_to(&current),
                    None => edit.targets = Some(current),
                }
            }
            ui.ctx().request_repaint_after(Duration::from_millis(60));
            return;
        }
        let state = &mut self.desk.prefs.studio;
        let title = state.playback_title();
        // Without a device to light, a later connection must not start this.
        let intended = state.follow.edit.take().and_then(|e| e.targets);
        state.follow.sent(&state.draft);
        if let Some(intended) = intended {
            self.auto_apply(ui.ctx(), &title, &program, intended);
        }
    }

    pub(in super::super) fn studio_editor(&mut self, ui: &mut Ui) {
        let zones = self.studio_zones();
        let mice = self.scene_mice();
        let maps = zones
            .keys()
            .filter_map(|&t| self.studio_map(t).map(|layout| (t, layout)))
            .collect();
        let mut request = None;
        let mut save = false;
        let mut copy = false;
        let mut applied = false;
        // The size is saved when the line is let go.
        if !ui.input(|i| i.pointer.primary_down() || i.pointer.primary_released()) {
            self.desk.prefs.studio.rack.effects = self.desk.prefs.data.studio_effects_height;
        }
        let mut auto = self.desk.prefs.data.studio_auto_apply;
        let apply = {
            let state = &self.desk.prefs.studio;
            let program = (state.draft.validate().is_ok() && !self.studio_modal_open())
                .then(|| crate::ui::studio::saved_playback(&state.draft));
            self.studio_apply(ui.ctx(), &state.playback_title(), program.as_ref())
        };
        let original = {
            let prefs = &mut self.desk.prefs;
            compact_card(ui, |ui| {
                let (enter, duplicated, action, original, clicked) =
                    prefs
                        .studio
                        .shell(ui, &prefs.data, &zones, &maps, Some((&apply, &mut auto)));
                applied = clicked;
                save = enter;
                copy = duplicated;
                request = action;
                original
            })
        };
        if applied {
            // The current draft plays as it is. Saving stays a separate choice.
            let state = &mut self.desk.prefs.studio;
            let program = crate::ui::studio::saved_playback(&state.draft);
            let title = state.playback_title();
            state.follow.sent(&state.draft);
            self.apply_studio(ui.ctx(), &title, &program, apply);
        }
        if auto != self.desk.prefs.data.studio_auto_apply {
            let mut next = self.desk.prefs.data.clone();
            next.studio_auto_apply = auto;
            self.store_preferences(next);
        }
        // Keep the stop controls reachable while editing or scrolling.
        ScrollArea::vertical()
            .id_salt("studio-running-and-diagnostics")
            .max_height(144.)
            .show(ui, |ui| {
                self.scene_stop_controls(ui);
                self.panel_status(ui);
            });
        ScrollArea::both()
            .id_salt("studio-workspace")
            .auto_shrink([false, false])
            .show_viewport(ui, |ui, viewport| {
                // Account for each open panel, its divider and the inner
                // card padding. A fixed 1000-point workspace hid Properties
                // at the app's minimum window width.
                let min_width = self.desk.prefs.studio.workspace_min_width();
                ui.set_width(viewport.width().max(min_width + 32.));
                let prefs = &mut self.desk.prefs;
                let state = &mut prefs.studio;
                let mut swatches = prefs.data.color_swatches.clone();
                compact_card(ui, |ui| {
                    ui.set_min_width(min_width);
                    save |= state.draw_workspace(
                        ui,
                        &prefs.data,
                        &zones,
                        &maps,
                        self.snap.battery,
                        original,
                        viewport.height(),
                        Palette {
                            mice: &mice,
                            swatches: &mut swatches,
                            studio: &mut self.studio,
                        },
                    );
                    save |= state.canvas.save && state.changed(&prefs.data);
                    if state.changed(&prefs.data)
                        && let Err(error) = state.validate(&prefs.data)
                    {
                        if state.name.trim().is_empty() {
                            caption(ui, notice(error.to_string()));
                        } else {
                            ui.colored_label(Color32::LIGHT_RED, notice(error.to_string()));
                        }
                    }
                });
                if let Some(model) = state.canvas.retry_lighting.take()
                    && let Some(pid) = self.hardware.profile_connection(model)
                {
                    self.studio.refresh_panel(pid);
                }
                let open_ambient = state.rack.open_ambient;
                if swatches != prefs.data.color_swatches {
                    let mut next = prefs.data.clone();
                    next.color_swatches = swatches;
                    self.store_preferences(next);
                }
                if open_ambient {
                    self.open_ambient_tab();
                    ui.ctx().request_repaint();
                }
                let saved = if copy {
                    self.store_timeline_copy()
                } else if save {
                    self.store_timeline()
                } else {
                    true
                };
                let editing = !save
                    && !copy
                    && request.is_none()
                    && !open_ambient
                    && !self.studio_modal_open();
                if saved && let Some(action) = request {
                    self.studio_request(action);
                }
                let state = &self.desk.prefs.studio;
                if state.draft.validate().is_ok() {
                    let name = state.playback_title();
                    let program = crate::ui::studio::saved_playback(&state.draft);
                    let can_save = editing
                        && self.studio_dirty()
                        && state.validate(&self.desk.prefs.data).is_ok();
                    self.scene_play_controls(
                        ui,
                        &name,
                        &program,
                        can_save.then_some(Self::store_timeline),
                    );
                }
                crate::ui::focus::reveal(ui);
            });
        let effects = self.desk.prefs.studio.rack.effects;
        if effects != self.desk.prefs.data.studio_effects_height
            && !ui.input(|i| i.pointer.primary_down())
        {
            let mut next = self.desk.prefs.data.clone();
            next.studio_effects_height = effects;
            self.store_preferences(next);
        }
        self.follow_edits(ui);
    }

    pub(in super::super) fn room_ambient(&mut self, ui: &mut Ui) {
        let zones = self.studio_zones();
        let state = &self.desk.prefs.studio;
        let positions = state.canvas.origins(&state.draft, &zones);
        let layer = std::mem::take(&mut self.desk.prefs.studio.rack.open_ambient);
        self.studio_ambient(ui, &positions, layer);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_divider_requires_a_continuous_primary_drag() {
        use crate::ui::test_input::{drag, frame, mixed_drag};
        let ctx = Context::default();
        crate::ui::style::configure(&ctx);
        let mut app = App::workspace(&ctx);
        let draw = |app: &mut App, events| frame(&ctx, 1280., events, |ui| app.gamer_room(ui));
        draw(&mut app, vec![]);
        app.desk.prefs.studio.draft.layers[0].target = Some(Output::Product(619));
        let out = draw(&mut app, vec![]);
        assert!(app.desk.prefs.studio.canvas.drawn_preview_height.is_some());
        let start = out
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                Shape::Rect(r)
                    if r.fill == EDGE && r.rect.height() == 2. && r.rect.width() > 250. =>
                {
                    Some(r.rect.center())
                }
                _ => None,
            })
            .expect("preview divider");
        let end = start + vec2(0., 25.);
        for event in mixed_drag(start, end) {
            draw(&mut app, vec![event]);
        }
        assert!(app.desk.prefs.studio.canvas.preview_height.is_none());
        for event in drag(start, end, PointerButton::Primary) {
            draw(&mut app, vec![event]);
        }
        assert!(app.desk.prefs.studio.canvas.preview_height.is_some());
    }

    #[test]
    fn room_overview_keeps_the_properties_visible_at_minimum_width() {
        let mut missing = vec![];
        let old = Language::current();
        for &language in Language::ALL {
            language.activate();
            let ctx = Context::default();
            crate::ui::style::configure(&ctx);
            let mut app = App::workspace(&ctx);
            let size = vec2(920., 630.);
            for _ in 0..2 {
                let frame = crate::ui::offscreen_frame(
                    &ctx,
                    RawInput {
                        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
                        ..Default::default()
                    },
                    |ui| app.gamer_room(ui),
                );
                for name in ["Brightness", "Opacity", "Visible"] {
                    let visible = frame.shapes.iter().any(|s| {
                        let Shape::Text(text) = &s.shape else {
                            return false;
                        };
                        text.galley.text() == tr(name)
                            && !text.galley.elided
                            && s.clip_rect
                                .expand(1.)
                                .contains_rect(text.visual_bounding_rect())
                    });
                    if !visible {
                        missing.push((language, name));
                    }
                }
            }
            assert!(!app.studio_dirty());
        }
        old.activate();
        assert!(missing.is_empty(), "{missing:?}");
    }
    fn grant(target: Output, name: &str) -> Startup {
        Startup {
            name: name.into(),
            scope: crate::ui::studio::StartupScope {
                endpoint: "test".into(),
                profile: None,
                local: false,
                slot: Some(Slot::named(1, "Default")),
            },
            content: Startup::fingerprint(target, &Program::Layers(Timeline::default())).unwrap(),
        }
    }

    #[test]
    fn an_offline_only_edit_can_be_saved_as_a_copy_without_replacing_a_game_link() {
        let mut p = Preferences::default();
        let mut game = crate::games::Game::new_link();
        game.scenes.insert(Output::Mouse, "Stars".into());
        p.games.insert("game.exe".into(), game);
        p.timelines.insert("Stars".into(), Timeline::default());
        let before = p.clone();
        let mut editor = Editor::default();
        editor.load("Stars", Timeline::default());
        let layer = &mut editor.draft.layers[0];
        layer.target = Some(Output::Product(0x0221));
        layer.pixels = Some(crate::studio::layout::Selection {
            layout: 1,
            cells: crate::studio::layout::design::find(0x0221, 1)
                .unwrap()
                .all(),
        });
        let mut live = Layer::new(crate::studio::Kind::Static, editor.draft.length);
        live.visible = false;
        editor.draft.layers.push(live);
        let error = p.write_timeline(&editor).unwrap_err();
        assert!(error.to_string().contains("Save as copy"));
        assert!(before == p);
        editor.draft.layers[1].visible = true;
        assert!(editor.validate(&p).is_ok());
        editor.draft.layers[1].visible = false;
        editor.name = "Offline".into();
        editor.loaded = None;
        p.write_timeline(&editor).unwrap();
        assert_eq!(p.timelines["Stars"], before.timelines["Stars"]);
        assert_eq!(p.timelines["Offline"], editor.draft);
        assert!(p.games == before.games && !p.scene_linked("Offline"));
        assert!(p.portable_preferences().is_ok());
    }

    #[test]
    fn a_scene_name_alone_or_a_preset_cannot_grant_startup_playback() {
        let legacy = br#"{"language":"de","startup_lighting":{"Mouse":"Stars"}}"#;
        let mut p = Preferences::decode(Some(legacy)).unwrap();
        assert_eq!(p.language.as_deref(), Some("de"));
        assert!(p.startup_lighting.is_empty());
        p.startup_lighting
            .insert(Output::Mouse, grant(Output::Mouse, "Stars"));
        p.scenes.insert("Stars".into(), Light::default());
        let bytes = serde_json::to_vec(&p).unwrap();
        let clean = Preferences::decode(Some(&bytes)).unwrap();
        assert!(clean.startup_lighting.is_empty());
        assert!(clean.scenes.contains_key("Stars"));
    }

    #[test]
    fn old_build_or_import_reusing_a_name_cannot_reuse_an_approval() {
        let mut prefs = Preferences::default();
        prefs.timelines.insert("Stars".into(), Timeline::default());
        prefs
            .startup_lighting
            .insert(Output::Mouse, grant(Output::Mouse, "Stars"));
        let saved = serde_json::to_value(&prefs).unwrap();
        let decode = |value: &serde_json::Value| {
            Preferences::decode(Some(&serde_json::to_vec(value).unwrap())).unwrap()
        };
        assert_eq!(decode(&saved).startup_lighting, prefs.startup_lighting);
        let mut legacy = saved.clone();
        let approval = legacy["startup_lighting"]["Mouse"].as_object_mut().unwrap();
        assert_eq!(approval["endpoint"], "test");
        assert!(approval.remove("content").is_some());
        assert!(decode(&legacy).startup_lighting.is_empty());
        // A build that does not understand the startup map saved a
        // different, otherwise valid timeline under the same name.
        let mut replaced = saved;
        replaced["timelines"]["Stars"]["level"] = 8.into();
        let next = decode(&replaced);
        assert!(next.startup_lighting.is_empty());
        assert_eq!(next.timelines["Stars"].level, 8);
    }

    #[test]
    fn explicit_safe_edits_and_renames_keep_the_matching_startup_selection() {
        let mut prefs = Preferences::default();
        let mut editor = Editor::default();
        editor.load("Stars", Timeline::default());
        prefs.timelines.insert("Stars".into(), editor.draft.clone());
        let original = grant(Output::Mouse, "Stars");
        prefs
            .startup_lighting
            .insert(Output::Mouse, original.clone());
        editor.name = "Night".into();
        editor.draft.level = 8;
        prefs.write_timeline(&editor).unwrap();
        let encoded = serde_json::to_vec(&prefs).unwrap();
        let reopened = Preferences::decode(Some(&encoded)).unwrap();
        let saved = &reopened.startup_lighting[&Output::Mouse];
        assert_eq!(saved.name, "Night");
        assert_eq!(saved.scope, original.scope);
        assert_ne!(saved.content, original.content);
    }

    #[test]
    fn saving_an_input_layer_removes_only_affected_startup_grants() {
        for kind in [Kind::Audio, Kind::Reactive] {
            let mut p = Preferences::default();
            let mut e = Editor::default();
            e.load("Stars", Timeline::default());
            p.timelines.insert("Stars".into(), e.draft.clone());
            for target in [Output::Mouse, Output::Dock] {
                p.startup_lighting.insert(target, grant(target, "Stars"));
            }
            let mut input = Layer::new(kind, e.draft.length);
            input.target = Some(Output::Mouse);
            e.draft.layers.push(input);
            p.write_timeline(&e).unwrap();
            assert_eq!(
                p.startup_lighting,
                [(Output::Dock, grant(Output::Dock, "Stars"))].into()
            );
            // Also fail closed when the modified timeline is read from disk.
            p.startup_lighting
                .insert(Output::Mouse, grant(Output::Mouse, "Stars"));
            let bytes = serde_json::to_vec(&p).unwrap();
            let clean = Preferences::decode(Some(&bytes)).unwrap();
            assert_eq!(
                clean.startup_lighting,
                [(Output::Dock, grant(Output::Dock, "Stars"))].into()
            );
        }
    }

    #[test]
    fn ambient_drag_undo_redo_and_opening_a_plain_timeline_do_not_start_playback() {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        let initial = app.ambient_draft().clone();
        let mut preset = crate::studio::ambient::Preset {
            region: [5, 0, 100, 100],
            spatial: true,
            rate: Default::default(),
            tuning: Default::default(),
            overlay: None,
        };
        for left in [7, 11, 15] {
            preset.region[0] = left;
            app.edit_ambient_preset(Some(preset), true);
        }
        let editor = &mut app.desk.prefs.studio;
        editor.record_edit(editor.draft.clone(), false);
        assert_eq!(editor.history.as_slice(), std::slice::from_ref(&initial));
        let mut key = |key| {
            let modifiers = Modifiers::COMMAND;
            let _ = crate::ui::offscreen_frame(
                &ctx,
                RawInput {
                    events: vec![Event::Key {
                        key,
                        physical_key: None,
                        pressed: true,
                        repeat: false,
                        modifiers,
                    }],
                    ..Default::default()
                },
                |ui| editor.toolbar(ui),
            );
            editor.draft.ambient
        };
        assert_eq!(key(Key::Z), None);
        assert_eq!(key(Key::Y), Some(preset));
        app.studio_switch(Intent::New(None));
        assert_eq!(app.ambient_draft(), &initial);
        assert!(!app.studio_dirty());
    }

    #[test]
    fn renaming_preserves_links_and_a_collision_does_not_replace_another_timeline() {
        let mut p = Preferences::default();
        let mut e = Editor {
            name: "Stars".into(),
            ..Default::default()
        };
        p.write_timeline(&e).unwrap();
        p.games
            .entry("game.exe".into())
            .or_default()
            .scenes
            .insert(Output::Mouse, "Stars".into());
        p.scenes.insert("Reserved".into(), Light::default());
        p.startup_lighting
            .insert(Output::Mouse, grant(Output::Mouse, "Stars"));
        e.load("Stars", p.timelines["Stars"].clone());
        assert!(!e.changed(&p));
        e.name = "Reserved".into();
        let old = p.clone();
        assert!(p.write_timeline(&e).is_err());
        assert!(p == old);
        e.name = "Sky".into();
        p.write_timeline(&e).unwrap();
        assert_eq!(p.games["game.exe"].scenes[&Output::Mouse], "Sky");
        assert_eq!(p.startup_lighting[&Output::Mouse].name, "Sky");
        assert!(!p.timelines.contains_key("Stars"));
        p.remove_timeline("Sky");
        assert!(p.games["game.exe"].scenes.is_empty());
        assert!(p.startup_lighting.is_empty());
    }

    #[test]
    fn the_dashboard_card_reopens_a_closed_studio_tab_with_its_unsaved_edit() {
        use crate::ui::{
            desktop::tabs::Command,
            test_input::{button, frame, label},
        };
        let dir = tempfile::tempdir().unwrap();
        // A module order saved before the Studio had a card.
        let order = serde_json::json!([[], ["macro", "games", "wifi", "profiles"]]);
        let saved = serde_json::json!({
            "welcome_complete": true,
            "dashboard": { "order": order },
        });
        let file = dir.path().join("desktop.json");
        std::fs::write(&file, serde_json::to_vec(&saved).unwrap()).unwrap();
        let ctx = Context::default();
        crate::ui::style::configure(&ctx);
        let mut app = App::workspace(&ctx);
        app.test_desktop(&dir);
        app.open_studio(Output::Dock);
        app.desk.prefs.studio.draft.level = 88;
        app.tab_command(Command::Close);
        assert_eq!(app.page, Screen::Dashboard);
        assert!(!app.desk.tabs.closed.is_empty());

        let draw = |app: &mut App, events| frame(&ctx, 1280., events, |ui| app.draw_window(ui));
        draw(&mut app, vec![]);
        let out = draw(&mut app, vec![]);
        // The saved order stays and the new card comes after it.
        let at = |name| label(&out, name);
        let card = at("CHROMA STUDIO");
        assert!(at("UnSynapsed PROFILE MIGRATION").y < card.y);
        draw(&mut app, vec![Event::PointerMoved(card)]);
        for pressed in [true, false] {
            let event = button(card, PointerButton::Primary, pressed);
            draw(&mut app, vec![event]);
        }
        let out = draw(&mut app, vec![]);
        label(&out, "STUDIO");
        assert_eq!(app.page, Screen::GamerRoom);
        assert!(app.desk.tabs.closed.is_empty());
        assert_eq!(app.desk.prefs.studio.draft.level, 88);
        assert!(app.studio_dirty());
        let now: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        assert_eq!(now["dashboard"]["order"], order);
    }

    #[test]
    fn a_new_timeline_can_be_named_and_saved_from_the_switch_prompt() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        app.test_desktop(&dir);
        app.open_studio(Output::Dock);
        app.desk.prefs.studio.draft.level = 88;
        app.open_studio(Output::Mouse);
        let mut frame = |events| {
            crate::ui::offscreen_frame(
                &ctx,
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1280., 800.))),
                    events,
                    ..Default::default()
                },
                |ui| app.studio_dialog(ui.ctx()),
            );
        };
        let enter = || Event::Key {
            key: Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        frame(vec![]);
        frame(vec![]);
        // The dialog opens with the name field ready for typing.
        frame(vec![Event::Text("Stars".into())]);
        frame(vec![enter()]);
        assert!(app.desk.prefs.data.timelines.contains_key("Stars"));
        assert!(app.desk.prefs.studio.pending.is_none());
        // The switch the user asked for went through.
        assert_eq!(app.desk.prefs.studio.origin, Some(Output::Mouse));
    }

    #[test]
    fn invalid_or_failed_dialog_saves_keep_the_draft_and_pending_switch() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        app.test_desktop(&dir);
        app.save_test_timeline("Taken", Default::default());
        app.open_studio(Output::Dock);
        app.desk.prefs.studio.draft.level = 88;
        app.open_studio(Output::Mouse);
        let frame = |app: &mut App, events| {
            crate::ui::offscreen_frame(
                &ctx,
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(320., 540.))),
                    events,
                    ..Default::default()
                },
                |ui| app.studio_dialog(ui.ctx()),
            );
        };
        let key = |key, pressed| Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        frame(&mut app, vec![]);
        frame(&mut app, vec![]);
        frame(&mut app, vec![Event::Text("Taken".into())]);
        frame(&mut app, vec![key(Key::Enter, true)]);
        assert_eq!(app.timelines()["Taken"].level, Timeline::default().level);
        assert!(app.desk.prefs.studio.pending.is_some());
        assert_eq!(app.desk.prefs.studio.draft.level, 88);
        assert!(app.desk.message.is_none());
        app.desk.prefs.studio.name = "New".into();
        frame(&mut app, vec![key(Key::Enter, false)]);
        let mut other = App::workspace(&ctx);
        other.test_desktop(&dir);
        other.save_test_timeline("Another", Default::default());
        frame(&mut app, vec![key(Key::Enter, true)]);
        assert!(app.desk.message.is_some(), "save conflict was reported");
        assert!(matches!(
            app.desk.prefs.studio.pending,
            Some(Intent::New(Some(Output::Mouse)))
        ));
        assert!(!app.timelines().contains_key("New"));
        assert_eq!(app.desk.prefs.studio.name, "New");
        app.desk.message = None;
        frame(&mut app, vec![key(Key::Enter, false)]);
        frame(&mut app, vec![key(Key::Escape, true)]);
        assert!(app.desk.prefs.studio.pending.is_none());
        assert_eq!(app.desk.prefs.studio.origin, Some(Output::Dock));
        assert_eq!(app.desk.prefs.studio.draft.level, 88);
    }

    #[test]
    fn gamer_room_copy_does_not_rename_or_retarget_original() {
        let mut p = Preferences::default();
        let mut e = Editor {
            name: "Original".into(),
            ..Default::default()
        };
        p.write_timeline(&e).unwrap();
        p.games
            .entry("game.exe".into())
            .or_default()
            .scenes
            .insert(Output::Mouse, "Original".into());
        e.load("Original", p.timelines["Original"].clone());
        e.draft.level = 77;
        let copy = p.write_timeline_copy(&e).unwrap();
        assert_ne!(copy, "Original");
        assert_eq!(p.timelines[&copy].level, 77);
        assert_ne!(p.timelines["Original"].level, 77);
        assert_eq!(p.games["game.exe"].scenes[&Output::Mouse], "Original");
        assert_eq!(e.loaded.as_deref(), Some("Original"));
        assert_eq!(e.name, "Original");
        let before = p.clone();
        e.draft.layers.clear();
        assert!(p.write_timeline_copy(&e).is_err());
        assert!(p == before);
    }

    #[test]
    fn an_immediate_restart_cannot_recover_over_a_save_or_copy() {
        let ctx = Context::default();
        for copy in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let mut app = App::workspace(&ctx);
            app.test_desktop(&dir);
            app.desk.prefs.studio.name = "Night".into();
            if copy {
                assert!(app.store_timeline());
            }
            app.desk.prefs.studio.draft.level = 70;
            assert!(app.keep_draft());
            assert!(app.desk.prefs.data.extensions.contains_key("studio_draft"));
            app.desk.prefs.studio.draft.level = 85;
            app.save_draft(&ctx); // schedule a later write, then save now
            assert!(if copy {
                app.store_timeline_copy()
            } else {
                app.store_timeline()
            });
            let name = &app.desk.prefs.studio.name;
            assert!(!app.studio_dirty());
            let mut reopened = App::workspace(&ctx);
            reopened.test_desktop(&dir);
            assert_eq!(reopened.timelines()[name].level, 85);
            assert!(!reopened.studio_dirty());
            assert!(
                !reopened
                    .desk
                    .prefs
                    .data
                    .extensions
                    .contains_key("studio_draft")
            );
            assert!(!reopened.studio.test_pending() && reopened.pending.is_none());
        }
    }

    #[test]
    fn removing_or_discarding_a_saved_draft_is_immediate_and_checks_for_conflicts() {
        let ctx = Context::default();
        for action in [
            Intent::Delete("Night".into()),
            Intent::New(None),
            Intent::Load("Night".into()),
            Intent::Exit,
        ] {
            let dir = tempfile::tempdir().unwrap();
            let mut app = App::workspace(&ctx);
            app.test_desktop(&dir);
            app.desk.prefs.studio.name = "Night".into();
            assert!(app.store_timeline());
            app.desk.prefs.studio.draft.level = 70;
            assert!(app.keep_draft());
            let mut stale = App::workspace(&ctx);
            stale.test_desktop(&dir);
            assert!(stale.studio_dirty());
            let deleted = matches!(action, Intent::Delete(_));
            app.studio_switch(action);
            let mut reopened = App::workspace(&ctx);
            reopened.test_desktop(&dir);
            assert!(!reopened.studio_dirty());
            assert_eq!(!reopened.timelines().contains_key("Night"), deleted);

            stale.desk.prefs.studio.draft.level = 85;
            assert!(!stale.store_timeline());
            assert!(stale.desk.message.take().is_some());
            assert!(
                stale
                    .desk
                    .prefs
                    .data
                    .extensions
                    .contains_key("studio_draft")
            );
            stale.studio_switch(Intent::New(None));
            assert!(stale.desk.message.take().is_some());
            assert_eq!(stale.ambient_draft().level, 85);
            assert!(stale.studio_dirty());
            stale.studio_switch(Intent::Exit);
            assert!(matches!(
                stale.desk.prefs.studio.pending,
                Some(Intent::ExitAnyway)
            ));
            assert!(!stale.desk.prefs.studio.leave);
        }
    }

    #[test]
    fn gamer_room_failed_copy_save_keeps_original_editor_identity() {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        // No test desktop path: persistence is deliberately unavailable.
        let draft = Timeline::default();
        let prefs = &mut app.desk.prefs;
        prefs
            .data
            .timelines
            .insert("Original".into(), draft.clone());
        prefs.studio.load("Original", draft);
        prefs.studio.draft.level = 72;
        assert!(!app.store_timeline_copy());
        let prefs = &app.desk.prefs;
        assert_eq!(prefs.studio.loaded.as_deref(), Some("Original"));
        assert_eq!(prefs.studio.name, "Original");
        assert_eq!(prefs.studio.draft.level, 72);
        assert_eq!(prefs.data.timelines.len(), 1);
        assert_ne!(prefs.data.timelines["Original"].level, 72);
    }

    #[test]
    fn gamer_room_missing_original_cannot_be_recreated_by_stale_editor() {
        let mut p = Preferences::default();
        let mut e = Editor {
            name: "Original".into(),
            ..Default::default()
        };
        p.write_timeline(&e).unwrap();
        e.load("Original", p.timelines["Original"].clone());
        p.remove_timeline("Original");
        assert!(p.write_timeline(&e).is_err());
        assert!(!p.timelines.contains_key("Original"));
    }

    #[test]
    fn opening_studio_from_a_device_is_not_an_edit_but_changes_protect_switch_and_exit() {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        app.open_studio(Output::Dock);
        assert!(!app.studio_dirty());
        assert_eq!(
            app.desk.prefs.studio.draft.layers[0].target,
            Some(Output::Dock)
        );
        app.desk.prefs.studio.draft.level = 88;
        app.open_studio(Output::Mouse);
        assert!(app.studio_dirty());
        assert!(matches!(
            app.desk.prefs.studio.pending,
            Some(Intent::New(Some(Output::Mouse)))
        ));
        assert_eq!(app.desk.prefs.studio.draft.level, 88);
        app.request_exit(&ctx);
        assert!(app.confirming_studio_exit());
        assert!(!app.closing);
        let escape = Event::Key {
            key: Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        for events in [vec![], vec![], vec![escape]] {
            crate::ui::offscreen_frame(
                &ctx,
                RawInput {
                    events,
                    ..Default::default()
                },
                |ui| app.studio_dialog(ui.ctx()),
            );
        }
        assert!(!app.confirming_studio_exit());
        assert!(!app.closing && app.studio_dirty());
    }

    #[test]
    fn only_a_settled_edit_of_the_lighting_is_due() {
        let start = Instant::now();
        let later = start + SETTLE;
        let mut old = Timeline::default();
        old.layers.push(Layer::new(Kind::Static, old.length));
        type Change = fn(&mut Timeline);
        let changes: [Change; 6] = [
            |t| t.layers.swap(0, 1),
            |t| t.layers[0].change(Kind::Fire),
            |t| t.level = 20,
            |t| t.layers.truncate(1),
            |t| t.layers[0].target = Some(Output::Dock),
            |t| t.layers[0].visible = false,
        ];
        for change in changes {
            let mut f = Follow::default();
            assert!(!f.due(&old, false, false, start), "opening is not an edit");
            assert!(!f.due(&old, false, false, later));
            let mut new = old.clone();
            change(&mut new);
            assert!(!f.due(&new, false, false, start), "wait until it settles");
            assert!(!f.due(&new, true, false, later), "still dragging");
            assert!(f.due(&new, false, false, later));
            // Undone again before it was sent.
            assert!(!f.due(&old, false, false, later) && f.edit.is_none());
            f.sent(&new);
            assert!(!f.due(&new, false, false, later + SETTLE));
            // The Studio was left and reopened.
            f.drawn(5);
            assert!(!f.due(&old, false, false, later) && f.edit.is_none());
        }
        // These don't change what plays.
        let silent: [Change; 3] = [
            |t| t.layers[0].name = "Waves".into(),
            |t| {
                t.group(
                    0..1,
                    Some(crate::studio::Folder {
                        name: "Desk".into(),
                        visible: true,
                    }),
                )
            },
            |t| {
                t.ambient = Some(crate::studio::ambient::Preset {
                    region: [5, 0, 100, 100],
                    spatial: true,
                    rate: Default::default(),
                    tuning: Default::default(),
                    overlay: None,
                });
            },
        ];
        for change in silent {
            let mut new = old.clone();
            change(&mut new);
            let mut f = Follow::default();
            f.due(&old, false, true, start);
            assert!(!f.due(&new, false, true, start) && f.edit.is_none());
        }
        // Arranging devices only matters for lighting that already plays.
        let moves: [Change; 2] = [
            |t| {
                t.positions.insert(Output::Dock, [200, 0]);
            },
            |t| {
                t.orientations
                    .insert(Output::Dock, crate::studio::Orientation::Right);
            },
        ];
        for change in moves {
            let mut f = Follow::default();
            let mut moved = old.clone();
            change(&mut moved);
            f.due(&old, false, false, start);
            assert!(!f.due(&moved, false, false, start) && f.edit.is_none());
            assert!(!f.due(&moved, false, true, start) && f.edit.is_some());
        }
    }

    #[test]
    fn recovering_a_draft_with_auto_apply_on_waits_for_a_new_edit() {
        use crate::catalog::{scenes::Panel, units::Unit};

        let dir = tempfile::tempdir().unwrap();
        let ctx = Context::default();
        let pid = 0x28d;
        let target = Output::Product(pid);
        let open = || {
            let (mut app, script) = App::scripted(&ctx);
            app.test_desktop(&dir);
            let unit = Unit::new(pid, b"keyboard", 1);
            app.hardware.connected = vec![pid];
            app.hardware.arrivals.insert(pid, unit);
            app.studio
                .test_panel(pid, unit, Panel::static_sample(pid, 5));
            (app, script)
        };
        {
            let (mut app, _script) = open();
            let mut prefs = app.desk.prefs.data.clone();
            prefs.studio_auto_apply = true;
            assert!(app.store_preferences(prefs));
            app.open_studio(target);
            app.desk.prefs.studio.draft.level = 70;
            assert!(app.keep_draft());
        }
        let (mut app, script) = open();
        app.go(Screen::GamerRoom);
        let frame = |app: &mut App| {
            crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| app.gamer_room(ui));
        };
        frame(&mut app);
        frame(&mut app);
        assert_eq!(app.ambient_draft().level, 70);
        assert!(app.studio_dirty() && app.desk.prefs.data.studio_auto_apply);
        assert!(app.desk.prefs.studio.follow.edit.is_none());
        assert!(!app.studio.test_pending() && !app.playing_on(target));
        assert!(script.next_request().is_none());
        app.desk.prefs.studio.draft.level = 85;
        frame(&mut app);
        app.desk.prefs.studio.follow.edit.as_mut().unwrap().at -= SETTLE;
        frame(&mut app);
        assert!(app.studio.test_pending());
        assert!(script.next_request().is_some());
    }

    #[test]
    fn auto_apply_does_not_follow_a_replacement_reconnect_or_late_arrival() {
        use crate::catalog::{scenes::Panel, units::Unit};
        let ctx = Context::default();
        let pid = 0x28d;
        let target = Output::Product(pid);
        let first = Unit::new(pid, b"keyboard", 1);
        let other = Unit::new(pid, b"second", 1);
        let reconnected = Unit::new(pid, b"keyboard", 2);
        let connect = |app: &mut App, unit| {
            app.hardware.connected = vec![pid];
            app.hardware.arrivals.insert(pid, unit);
            app.studio
                .test_panel(pid, unit, Panel::static_sample(pid, 5));
        };
        let tick = |app: &mut App| {
            crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| app.follow_edits(ui));
        };
        let settle = |app: &mut App| {
            app.desk.prefs.studio.follow.edit.as_mut().unwrap().at -= SETTLE;
            tick(app);
        };
        for (start, end, gap) in [
            (Some(first), other, true),
            (Some(first), reconnected, false),
            (Some(first), first, true),
            (None, other, false),
        ] {
            let mut app = App::workspace(&ctx);
            if let Some(unit) = start {
                connect(&mut app, unit);
            }
            app.open_studio(target);
            app.desk.prefs.data.studio_auto_apply = true;
            tick(&mut app);
            app.desk.prefs.studio.draft.level = 70;
            tick(&mut app);
            if gap {
                app.disconnect_catalog(pid);
                app.hardware.arrivals.remove(&pid);
                app.hardware.connected.clear();
                tick(&mut app);
            }
            connect(&mut app, end);
            settle(&mut app);
            assert!(!app.studio.test_pending() && !app.playing_on(target));
            // A real edit made after reconnection is for the new keyboard.
            app.desk.prefs.studio.draft.level = 85;
            tick(&mut app);
            settle(&mut app);
            assert!(app.studio.test_pending());
        }
    }

    #[test]
    fn the_height_of_the_effects_list_survives_a_restart_and_old_settings_have_none() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("desktop.json");
        std::fs::write(&file, br#"{"schema_version":1,"future_flag":true}"#).unwrap();
        let ctx = Context::default();
        let open = || {
            let mut app = App::workspace(&ctx);
            app.test_desktop(&dir);
            app.open_studio(Output::Product(0x28d));
            app
        };
        let frame = |app: &mut App, events| {
            crate::ui::offscreen_frame(
                &ctx,
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1280., 800.))),
                    events,
                    ..Default::default()
                },
                |ui| app.gamer_room(ui),
            )
        };
        let top = |f: &FullOutput| crate::ui::test_input::label(f, tr("ADD EFFECT"));
        let mut app = open();
        assert_eq!(app.desk.prefs.data.studio_effects_height, None);
        frame(&mut app, vec![]);
        frame(&mut app, vec![]);
        let before = top(&frame(&mut app, vec![]));
        // Just showing it saves nothing.
        assert!(
            !std::fs::read_to_string(&file)
                .unwrap()
                .contains("effects_height")
        );
        let line = before - vec2(0., 15.);
        for event in crate::ui::test_input::drag(line, line + vec2(0., 60.), PointerButton::Primary)
        {
            frame(&mut app, vec![event]);
        }
        let after = top(&frame(&mut app, vec![]));
        assert!(after.y > before.y + 30., "{before:?} {after:?}");
        let height = app.desk.prefs.data.studio_effects_height;
        assert!(height.is_some());
        let mut app = open();
        assert_eq!(app.desk.prefs.data.studio_effects_height, height);
        assert!(app.desk.prefs.data.extensions.contains_key("future_flag"));
        frame(&mut app, vec![]);
        frame(&mut app, vec![]);
        assert!((top(&frame(&mut app, vec![])).y - after.y).abs() < 2.);
    }

    #[test]
    fn auto_apply_is_off_at_first_remembered_and_never_relights_a_stopped_device() {
        use crate::catalog::{scenes::Panel, units::Unit};
        let dir = tempfile::tempdir().unwrap();
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        app.test_desktop(&dir);
        let pid = 0x28d;
        let target = Output::Product(pid);
        let unit = Unit::new(pid, b"keyboard", 1);
        app.hardware.connected = vec![pid];
        app.hardware.arrivals.insert(pid, unit);
        app.studio
            .test_panel(pid, unit, Panel::static_sample(pid, 5));
        app.open_studio(target);
        let frame = |app: &mut App, events| {
            crate::ui::offscreen_frame(
                &ctx,
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1280., 740.))),
                    events,
                    ..Default::default()
                },
                |ui| app.gamer_room(ui),
            )
        };
        let settle = |app: &mut App| {
            frame(app, vec![]);
            std::thread::sleep(SETTLE + Duration::from_millis(30));
            frame(app, vec![]);
        };
        let finish = |app: &mut App| {
            assert!(app.studio.test_pending());
            app.pending = None;
            app.scene_result(Ok(()));
            app.studio.test_rest();
        };
        settle(&mut app);
        app.desk.prefs.studio.draft.level = 60;
        settle(&mut app);
        assert!(!app.studio.test_pending(), "off by default");
        // The switch itself is not an edit.
        let shown = frame(&mut app, vec![]);
        let at = shown
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                Shape::Text(t) if t.galley.text() == tr("Auto apply") => {
                    Some(t.visual_bounding_rect().center())
                }
                _ => None,
            })
            .expect("Missing Auto apply");
        let event = |pressed| Event::PointerButton {
            pos: at,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        frame(&mut app, vec![Event::PointerMoved(at), event(true)]);
        frame(&mut app, vec![event(false)]);
        assert!(app.desk.prefs.data.studio_auto_apply);
        let bytes = serde_json::to_vec(&app.desk.prefs.data).unwrap();
        assert!(Preferences::decode(Some(&bytes)).unwrap().studio_auto_apply);
        settle(&mut app);
        assert!(!app.studio.test_pending());
        // A brightness rule keeps its device until a press.
        app.hardware.lighting_rules.insert(
            pid,
            crate::catalog::scenes::adaptive::Settings {
                profile: "Default".into(),
                slot: None,
                options: crate::catalog::scenes::adaptive::Options {
                    display: true,
                    ..Default::default()
                },
            },
        );
        app.desk.prefs.studio.draft.level = 65;
        settle(&mut app);
        assert!(!app.studio.test_pending());
        app.hardware.lighting_rules.clear();
        app.desk.prefs.studio.draft.level = 70;
        settle(&mut app);
        finish(&mut app);
        assert!(app.playing_on(target));
        assert!(app.timelines().is_empty());
        settle(&mut app);
        assert!(!app.studio.test_pending(), "sent once");
        app.stop_playing_on(target);
        finish(&mut app);
        assert!(!app.playing_on(target));
        settle(&mut app);
        app.desk.prefs.studio.draft.level = 80;
        settle(&mut app);
        assert!(!app.studio.test_pending(), "stopped by the user");
        // A press lights it again, and the next edit follows.
        let program = crate::ui::studio::saved_playback(&app.desk.prefs.studio.draft);
        app.start_scene("Wave".into(), [(target, program)].into(), false);
        finish(&mut app);
        app.desk.prefs.studio.draft.level = 90;
        settle(&mut app);
        finish(&mut app);
        assert!(app.playing_on(target));
        // Ambient keeps its device until another press.
        let mut layer = Layer::new(Kind::Static, 4000);
        layer.quick = Some(crate::studio::quick::Live {
            screen: Some(crate::studio::quick::Area([0, 0, 100, 100])),
            ..Default::default()
        });
        let capture = crate::studio::Program::Layers(Timeline {
            layers: vec![layer],
            ..Default::default()
        });
        app.studio.test_play(target, capture);
        app.desk.prefs.studio.draft.level = 95;
        settle(&mut app);
        assert!(!app.studio.test_pending(), "Ambient is running");
        // Opening other lighting is not an edit.
        app.studio_switch(Intent::New(Some(target)));
        settle(&mut app);
        assert!(!app.studio.test_pending());
    }

    #[test]
    fn edits_made_during_a_lighting_job_are_sent_together_after_a_pause() {
        use crate::catalog::{scenes::Panel, units::Unit};
        let dir = tempfile::tempdir().unwrap();
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        app.test_desktop(&dir);
        let pid = 0x28d;
        let target = Output::Product(pid);
        let unit = Unit::new(pid, b"keyboard", 1);
        app.hardware.connected = vec![pid];
        app.hardware.arrivals.insert(pid, unit);
        app.studio
            .test_panel(pid, unit, Panel::static_sample(pid, 5));
        app.open_studio(target);
        app.desk.prefs.data.studio_auto_apply = true;
        let frame = |app: &mut App| {
            crate::ui::offscreen_frame(
                &ctx,
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1280., 740.))),
                    ..Default::default()
                },
                |ui| app.gamer_room(ui),
            )
        };
        let edit = |app: &mut App, level, wait: Duration| {
            app.desk.prefs.studio.draft.level = level;
            frame(app);
            std::thread::sleep(wait + Duration::from_millis(30));
            frame(app);
        };
        let level = |app: &App| match app.studio.test_program(target) {
            Some(crate::studio::Program::Layers(t)) => t.level,
            _ => panic!("No timeline is playing"),
        };
        let finish = |app: &mut App| {
            assert!(app.studio.test_pending());
            app.pending = None;
            app.scene_result(Ok(()));
        };
        let start = app.desk.prefs.studio.draft.level;
        edit(&mut app, start, SETTLE);
        edit(&mut app, 70, SETTLE);
        assert!(app.studio.test_pending());
        // The running job keeps what it was sent.
        edit(&mut app, 60, SETTLE);
        edit(&mut app, 50, SETTLE);
        finish(&mut app);
        assert_eq!(level(&app), 70);
        // The device rests first, then gets only the latest edit.
        frame(&mut app);
        assert!(!app.studio.test_pending());
        edit(&mut app, 50, GAP);
        finish(&mut app);
        assert_eq!(level(&app), 50);
        edit(&mut app, 50, GAP);
        assert!(!app.studio.test_pending());
    }

    #[test]
    fn apply_is_in_view_and_plays_an_unnamed_draft_without_saving_it() {
        use crate::catalog::{scenes::Panel, units::Unit};
        let dir = tempfile::tempdir().unwrap();
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        app.test_desktop(&dir);
        let pid = 0x28d;
        let target = Output::Product(pid);
        let frame = |app: &mut App, events| {
            crate::ui::offscreen_frame(
                &ctx,
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1280., 740.))),
                    events,
                    ..Default::default()
                },
                |ui| app.gamer_room(ui),
            )
        };
        let button = |app: &mut App| {
            frame(app, vec![]);
            frame(app, vec![])
                .shapes
                .iter()
                .find_map(|s| match &s.shape {
                    Shape::Text(t) if t.galley.text() == tr("Apply") => {
                        let at = t.visual_bounding_rect();
                        assert!(s.clip_rect.contains_rect(at), "Apply is out of view");
                        Some(at.center())
                    }
                    _ => None,
                })
                .expect("Missing Apply")
        };
        let event = |pos, pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        // Nothing connected: visible, but it does nothing.
        app.open_studio(target);
        let at = button(&mut app);
        frame(&mut app, vec![Event::PointerMoved(at), event(at, true)]);
        frame(&mut app, vec![event(at, false)]);
        assert!(!app.studio.test_pending());

        let connect = |app: &mut App, id: &[u8], number| {
            let unit = Unit::new(pid, id, number);
            app.hardware.connected = vec![pid];
            app.hardware.arrivals.insert(pid, unit);
            app.studio
                .test_panel(pid, unit, Panel::static_sample(pid, 5));
        };
        connect(&mut app, b"keyboard", 1);
        // A keyboard replaced during the press gets nothing.
        let at = button(&mut app);
        frame(&mut app, vec![Event::PointerMoved(at), event(at, true)]);
        connect(&mut app, b"replacement", 2);
        frame(&mut app, vec![event(at, false)]);
        assert!(!app.studio.test_pending());

        let at = button(&mut app);
        frame(&mut app, vec![Event::PointerMoved(at), event(at, true)]);
        frame(&mut app, vec![event(at, false)]);
        assert!(app.studio.test_pending());
        assert!(app.timelines().is_empty());
        app.pending = None;
        app.scene_result(Ok(()));
        assert!(app.playing_on(target));
    }

    #[test]
    fn saving_is_local_and_explicit_playback_checks_the_connection_and_reports_failures() {
        use crate::catalog::{scenes::Panel, units::Unit};
        let dir = tempfile::tempdir().unwrap();
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        app.test_desktop(&dir);
        let pid = 0x28d;
        let target = Output::Product(pid);
        let unit = Unit::new(pid, b"keyboard", 1);
        app.hardware.connected = vec![pid];
        app.hardware.arrivals.insert(pid, unit);
        app.studio
            .test_panel(pid, unit, Panel::static_sample(pid, 5));
        app.open_studio(target);
        app.desk.prefs.studio.name = "Save apply".into();
        let frame = |app: &mut App, events| {
            crate::ui::offscreen_frame(
                &ctx,
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1280., 1450.))),
                    events,
                    ..Default::default()
                },
                |ui| app.gamer_room(ui),
            )
        };
        let click = |app: &mut App, label: &str, replace: bool| {
            let out = frame(app, vec![]);
            let pos = out
                .shapes
                .iter()
                .find_map(|s| match &s.shape {
                    Shape::Text(t) if t.galley.text() == label => {
                        Some(t.visual_bounding_rect().center())
                    }
                    _ => None,
                })
                .unwrap_or_else(|| panic!("Missing {label}"));
            let button = |pressed| Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            };
            frame(app, vec![Event::PointerMoved(pos), button(true)]);
            if replace {
                let other = Unit::new(pid, b"replacement", 2);
                app.hardware.arrivals.insert(pid, other);
                app.studio
                    .test_panel(pid, other, Panel::static_sample(pid, 5));
            }
            frame(app, vec![button(false)]);
        };
        click(&mut app, tr("Save"), false);
        assert_eq!(app.timelines()["Save apply"], app.desk.prefs.studio.draft);
        assert!(!app.studio.test_pending());
        app.desk.prefs.studio.draft.level = 40;
        let play = tr("Save and play on all");
        click(&mut app, play, true);
        assert!(!app.studio.test_pending());
        assert!(app.studio_dirty());
        click(&mut app, play, false);
        assert_eq!(app.timelines()["Save apply"].level, 40);
        assert!(app.studio.test_pending());
        app.pending = None;
        app.scene_result(Ok(()));
        assert!(app.playing_on(target));

        app.desk.prefs.studio.draft.level = 50;
        click(&mut app, play, false);
        assert_eq!(app.timelines()["Save apply"].level, 50);
        assert!(app.studio.test_pending());
        app.pending = None;
        app.scene_result(Err("Simulated device write failed".into()));
        assert_eq!(
            app.desk.message.as_deref(),
            Some("Simulated device write failed")
        );
    }
}
