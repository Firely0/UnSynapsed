//! Profile and window transitions all share one unsaved-changes check.
use super::*;

pub(super) enum Intent {
    New(Option<Output>),
    Load(String),
    Delete(String),
    Exit,
}
impl Preferences {
    fn unique_scene(&self, base: &str) -> String {
        let base = base.trim();
        let mut i = 1;
        let mut name = base.to_owned();
        while self.scenes.contains_key(&name) || self.timelines.contains_key(&name) {
            i += 1;
            name = format!("{base} ({i})");
        }
        name
    }
    fn remove_timeline(&mut self, name: &str) {
        self.timelines.remove(name);
        self.hue.retarget(name, None);
        self.startup_lighting.retain(|_, s| s.name != name);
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
            s.name != name || Program::Layers(e.draft.clone()).startup_safe(target)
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
impl Editor {
    fn changed(&self, p: &Preferences) -> bool {
        if let Some(old) = self.loaded.as_deref() {
            return old != self.name.trim() || p.timelines.get(old) != Some(&self.draft);
        }
        let mut seed = Timeline::default();
        seed.layers[0].target = self.origin;
        !self.name.trim().is_empty() || self.draft != seed
    }
    fn validate(&self, p: &Preferences) -> Result<()> {
        let name = self.name.trim();
        ensure!(!name.is_empty(), "Enter a timeline name.");
        ensure!(
            name.len() <= 256 && !name.chars().any(char::is_control),
            "Use a shorter name without control characters."
        );
        ensure!(
            !p.scenes.contains_key(name)
                && (self.loaded.as_deref() == Some(name) || !p.timelines.contains_key(name)),
            "This name is already in use. Choose another name."
        );
        self.draft.validate()
    }
    fn header(&mut self, ui: &mut Ui, p: &Preferences) -> (bool, bool, Option<Intent>) {
        let mut action = None;
        let mut save = false;
        let mut copy = false;
        ui.horizontal_wrapped(|ui| {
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
                });
            let width = (text_width(ui, tr("Timeline name"), 14.) + 16.).max(175.);
            let field = title_field(ui, &mut self.name, "Timeline name", width);
            let can_save = self.changed(p) && self.validate(p).is_ok();
            save = primary(ui, tr("Save"), can_save)
                || can_save && field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
            if small(ui, tr("+ New")).clicked() {
                action = Some(Intent::New(None));
            }
            copy = ui
                .add_enabled(
                    self.loaded.is_some() && self.draft.validate().is_ok(),
                    Button::new(tr("Save as copy")),
                )
                .clicked();
            if let Some(name) = &self.loaded
                && small(ui, tr("Remove")).clicked()
            {
                action = Some(Intent::Delete(name.clone()));
            }
            self.transfer_buttons(ui, p);
        });
        (save, copy, action)
    }
}
impl App {
    pub(in crate::ui) fn studio_modal_open(&self) -> bool {
        let studio = &self.desk.prefs.studio;
        studio.pending.is_some() || studio.files.is_some()
    }
    pub(in crate::ui) fn studio_dirty(&self) -> bool {
        self.desk.prefs.studio.changed(&self.desk.prefs.data)
    }
    pub(in crate::ui) fn open_studio(&mut self, target: Output) {
        self.go(Screen::GamerRoom);
        self.desk.prefs.room_tab = super::super::RoomTab::Studio;
        let dirty = self.studio_dirty();
        let editor = &mut self.desk.prefs.studio;
        if editor.loaded.is_none() && !dirty {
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
        if !self.store_preferences(next) {
            return false;
        }
        let p = &mut self.desk.prefs;
        let name = p.studio.name.trim();
        if let Some(old) = p.studio.loaded.as_deref().filter(|&old| old != name) {
            self.wifi.hue.retarget_scene(old, Some(name));
        }
        p.studio.loaded = Some(name.into());
        p.studio.name = name.into();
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
        if !self.store_preferences(next) {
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
        let p = &mut self.desk.prefs;
        match action {
            Intent::Load(name) => {
                if let Some(draft) = p.data.timelines.get(&name) {
                    p.studio.load(&name, draft.clone());
                }
            }
            Intent::New(target) => {
                p.studio.load("", Timeline::default());
                p.studio.origin = target;
                p.studio.draft.layers[0].target = target;
            }
            Intent::Delete(name) => {
                let mut next = p.data.clone();
                next.remove_timeline(&name);
                if self.store_preferences(next) {
                    self.wifi.hue.retarget_scene(&name, None);
                    self.studio_switch(Intent::New(None));
                }
            }
            Intent::Exit => {
                self.desk.prefs.studio.leave = true;
            }
        }
    }
    pub(in crate::ui) fn confirm_studio_exit(&mut self) {
        self.desk.prefs.studio.pending = Some(Intent::Exit);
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
                if let Intent::Delete(name) = &action {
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
    pub(in super::super) fn studio_editor(&mut self, ui: &mut Ui) {
        let zones = self.studio_zones();
        let maps = zones
            .keys()
            .filter_map(|&t| self.studio_map(t).map(|layout| (t, layout)))
            .collect();
        let mut request = None;
        let mut save = false;
        let mut copy = false;
        let original = {
            let prefs = &mut self.desk.prefs;
            let mut original = prefs.studio.draft.clone();
            compact_card(ui, |ui| {
                (save, copy, request) = prefs.studio.header(ui, &prefs.data);
                original = prefs.studio.draw_toolbar(ui);
            });
            original
        };
        // Keep the stop controls reachable while editing or scrolling.
        ScrollArea::vertical()
            .id_salt("studio-running-and-diagnostics")
            .max_height(144.)
            .show(ui, |ui| {
                self.scene_stop_controls(ui);
                self.studio.panel_status(ui);
            });
        ScrollArea::both()
            .id_salt("studio-workspace")
            .auto_shrink([false, false])
            .show_viewport(ui, |ui, viewport| {
                ui.set_width(viewport.width().max(1032.));
                let prefs = &mut self.desk.prefs;
                let state = &mut prefs.studio;
                compact_card(ui, |ui| {
                    ui.set_min_width(1000.);
                    state.draw_workspace(
                        ui,
                        &zones,
                        &maps,
                        self.snap.battery,
                        original,
                        viewport.height(),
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
                let saved = if copy {
                    self.store_timeline_copy()
                } else if save {
                    self.store_timeline()
                } else {
                    true
                };
                if saved && let Some(action) = request {
                    self.studio_request(action);
                }
                let state = &self.desk.prefs.studio;
                if state.draft.validate().is_ok() {
                    let name = if state.name.is_empty() {
                        tr("Timeline").to_owned()
                    } else {
                        state.name.clone()
                    };
                    let program = Program::Layers(state.draft.clone());
                    let saved = state.loaded.clone().filter(|_| !self.studio_dirty());
                    self.scene_play_controls(ui, &name, &program);
                    self.startup_lighting_controls(ui, saved.as_deref(), &program);
                }
                crate::ui::focus::reveal(ui);
            });
    }

    pub(in super::super) fn room_ambient(&mut self, ui: &mut Ui) {
        let zones = self.studio_zones();
        let state = &self.desk.prefs.studio;
        let positions = state.canvas.origins(&state.draft, &zones);
        self.studio_ambient(ui, &positions);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn grant(name: &str) -> Startup {
        Startup {
            name: name.into(),
            endpoint: "test".into(),
            profile: None,
            local: false,
            slot: Some(Slot::named(1, "Default")),
        }
    }

    #[test]
    fn a_scene_name_alone_or_a_preset_cannot_grant_startup_playback() {
        let legacy = br#"{"language":"de","startup_lighting":{"Mouse":"Stars"}}"#;
        let mut p = Preferences::decode(Some(legacy)).unwrap();
        assert_eq!(p.language.as_deref(), Some("de"));
        assert!(p.startup_lighting.is_empty());
        p.startup_lighting.insert(Output::Mouse, grant("Stars"));
        p.scenes.insert("Stars".into(), Light::default());
        let bytes = serde_json::to_vec(&p).unwrap();
        let clean = Preferences::decode(Some(&bytes)).unwrap();
        assert!(clean.startup_lighting.is_empty());
        assert!(clean.scenes.contains_key("Stars"));
    }

    #[test]
    fn saving_an_input_layer_removes_only_affected_startup_grants() {
        for kind in [Kind::Audio, Kind::Reactive] {
            let mut p = Preferences::default();
            let mut e = Editor::default();
            e.load("Stars", Timeline::default());
            p.timelines.insert("Stars".into(), e.draft.clone());
            for target in [Output::Mouse, Output::Dock] {
                p.startup_lighting.insert(target, grant("Stars"));
            }
            let mut input = Layer::new(kind, e.draft.length);
            input.target = Some(Output::Mouse);
            e.draft.layers.push(input);
            p.write_timeline(&e).unwrap();
            assert_eq!(p.startup_lighting, [(Output::Dock, grant("Stars"))].into());
            // Also fail closed when the modified timeline is read from disk.
            p.startup_lighting.insert(Output::Mouse, grant("Stars"));
            let bytes = serde_json::to_vec(&p).unwrap();
            let clean = Preferences::decode(Some(&bytes)).unwrap();
            assert_eq!(
                clean.startup_lighting,
                [(Output::Dock, grant("Stars"))].into()
            );
        }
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
        p.startup_lighting.insert(Output::Mouse, grant("Stars"));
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
        assert!(matches!(app.desk.prefs.studio.pending, Some(Intent::Exit)));
        assert!(!app.closing);
    }
}
