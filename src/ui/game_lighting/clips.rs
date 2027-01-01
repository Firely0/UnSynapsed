//! A game refers to a clip by event name. Only this page can open the
//! local file picker. Large files are decoded off the UI and device threads.
mod edit;
use super::*;
use crate::chroma::editor::{Delivery, Dialog};
use crate::{
    chroma::{
        animation::Animation,
        events::{
            self,
            files::{self, Shelf},
        },
    },
    ui::file_browser::{Browser, Kind as FileKind},
};
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        mpsc::{self, Receiver, TryRecvError},
    },
    time::Instant,
};

enum Change {
    Loaded(Shelf),
    Imported(String, Arc<Animation>),
    Saved(Shelf),
    Exported(PathBuf),
}

struct Selected {
    name: String,
    clip: Arc<Animation>,
    saved: bool,
    // None means this one-off transfer or requested copy has no source
    // the user can reopen here. Undo only affects the frame history.
    original_name: Option<String>,
    frame: usize,
    playing: Option<Instant>,
    confirm_remove: bool,
    editor: Option<edit::Editor>,
    discard: bool,
}

pub(in crate::ui) fn native_limit(clip: &Animation) -> String {
    trf!(
        "This animation has {0} frames. The native game client supports up to {1}. You can still play and export it in UnSynapsed.",
        clip.frame_count(),
        crate::chroma::animation::NATIVE_MAX_FRAMES
    )
}

impl Selected {
    fn new(name: String, clip: Arc<Animation>, saved: bool) -> Self {
        Self {
            original_name: Some(name.clone()),
            name,
            clip,
            saved,
            frame: 0,
            playing: None,
            confirm_remove: false,
            editor: None,
            discard: false,
        }
    }
    fn draft(clip: Arc<Animation>, play: bool) -> Self {
        let mut selected = Self::new(String::new(), clip, false);
        selected.editor = Some(edit::Editor::default());
        if play && selected.clip.frame_count() > 1 {
            selected.playing = Some(Instant::now());
        }
        selected
    }
    fn received(clip: Arc<Animation>, play: bool) -> Self {
        let mut selected = Self::draft(clip, play);
        selected.original_name = None;
        selected
    }
    fn changed(&self) -> bool {
        self.original_name.as_ref() != Some(&self.name)
            || self.editor.as_ref().is_some_and(|e| e.dirty)
    }
    fn canvas(&mut self, ui: &mut Ui) -> anyhow::Result<bool> {
        let clip = &self.clip;
        ui.horizontal_wrapped(|ui| {
            ui.label(kind_name(clip.kind()));
            caption(
                ui,
                format!(
                    "{} × {}  ·  {:.2} s",
                    clip.dimensions().1,
                    clip.dimensions().0,
                    clip.duration().as_secs_f32()
                ),
            );
        });
        if let Some(start) = self.playing {
            self.frame = clip.frame_index_at(start.elapsed(), true).unwrap_or(0);
            ui.ctx().request_repaint_after(Duration::from_millis(33));
        }
        if self.editor.is_none() || self.playing.is_some() {
            let (rows, cols) = clip.dimensions();
            let side = (ui.available_width() / cols as f32).clamp(1., 20.);
            let size = vec2(side * cols as f32, side * rows as f32);
            let (area, _) =
                ui.allocate_exact_size(vec2(ui.available_width(), size.y), Sense::hover());
            let r = Rect::from_center_size(area.center(), size);
            if let Some(colors) = clip.colors(self.frame) {
                crate::ui::pixels::draw(ui, r, colors, cols, 100, 0.7);
            }
        }
        if clip.frame_count() > 1 {
            ui.horizontal_wrapped(|ui| {
                if let Some(start) = self.playing {
                    if command(ui, tr("Pause")).clicked() {
                        self.frame = clip.frame_index_at(start.elapsed(), true).unwrap_or(0);
                        self.playing = None;
                    }
                } else if command(ui, tr("Play")).clicked() {
                    let time: Duration =
                        (0..self.frame).filter_map(|i| clip.frame_duration(i)).sum();
                    self.playing = Some(
                        Instant::now()
                            .checked_sub(time)
                            .unwrap_or_else(Instant::now),
                    );
                }
                let mut f = self.frame + 1;
                ui.spacing_mut().slider_width = ui.available_width().clamp(60., 220.);
                if ui
                    .add(numeric_slider(&mut f, 1..=clip.frame_count(), |field| {
                        field.show_value(false)
                    }))
                    .changed()
                {
                    self.playing = None;
                    self.frame = f - 1;
                }
                caption(ui, format!("{f} / {}", clip.frame_count()));
                if self.playing.is_none() && self.editor.is_some() {
                    if ui
                        .add_enabled(self.frame > 0, Button::new(tr("Previous")))
                        .clicked()
                    {
                        self.frame -= 1;
                    }
                    if ui
                        .add_enabled(self.frame + 1 < clip.frame_count(), Button::new(tr("Next")))
                        .clicked()
                    {
                        self.frame += 1;
                    }
                }
            });
        }
        if let Some(ed) = &mut self.editor
            && self.playing.is_none()
        {
            return ed.show(ui, &mut self.clip, &mut self.frame);
        }
        Ok(false)
    }
}

#[derive(Default)]
pub(super) struct Manager {
    shelf: Option<Shelf>,
    commands: commands::Builder,
    started: bool,
    pending: Option<Receiver<anyhow::Result<Change>>>,
    browser: Browser,
    selected: Option<Selected>,
    feedback: Option<String>,
    exported: Option<PathBuf>,
    testing: Option<events::Preview>,
    incoming: Option<Dialog>,
}
fn event_stem(path: &Path) -> String {
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
    let stem = stem
        .rsplit_once('_')
        .and_then(|(key, kind)| {
            [
                "Keyboard",
                "KeyboardExtended",
                "Keypad",
                "Headset",
                "Mouse",
                "Mousepad",
                "ChromaLink",
            ]
            .iter()
            .any(|s| kind.eq_ignore_ascii_case(s))
            .then_some(key)
        })
        .unwrap_or(stem);
    stem.strip_suffix("_Chroma")
        .unwrap_or(stem)
        .chars()
        .take(128)
        .collect()
}

impl Manager {
    pub(super) fn dirty(&self) -> bool {
        self.mapping_dirty() || self.selected.as_ref().is_some_and(Selected::changed)
    }
    pub(super) fn mapping_dirty(&self) -> bool {
        self.commands.dirty()
    }
    fn close_transfer(&mut self) {
        if let Some(clip) = self.incoming.take().and_then(Dialog::close)
            && self.selected.is_none()
        {
            self.selected = Some(Selected::received(clip, false));
        }
    }
    pub(super) fn stop_preview(&mut self) {
        self.testing = None;
        self.close_transfer();
        if let Some(selected) = &mut self.selected {
            selected.playing = None;
        }
    }
    pub(super) fn pending(&self) -> bool {
        self.pending.is_some()
    }
    fn run(&mut self, work: impl FnOnce() -> anyhow::Result<Change> + Send + 'static) {
        if self.pending.is_some() {
            return;
        }
        self.feedback = None;
        self.exported = None;
        self.testing = None;
        let (tx, rx) = mpsc::channel();
        match std::thread::Builder::new()
            .name("chroma-animations".into())
            .spawn(move || {
                let _ = tx.send(work());
            }) {
            Ok(_) => self.pending = Some(rx),
            Err(e) => self.feedback = Some(e.to_string()),
        }
    }
    fn load(&mut self) {
        self.started = true;
        self.run(|| Shelf::open().map(Change::Loaded));
    }
    pub(super) fn poll(&mut self, ctx: &Context, feed: &Feed, enabled: bool, visible: bool) {
        if !visible {
            self.stop_preview();
        } else if !enabled {
            self.testing = None;
            self.close_transfer();
        } else if self.selected.is_none()
            && let Some(grant) = &self.incoming
        {
            match grant.poll() {
                Delivery::Waiting => ctx.request_repaint_after(Duration::from_millis(100)),
                Delivery::Closed => {
                    self.close_transfer();
                    if self.selected.is_none() {
                        self.feedback =
                            Some("Animation transfer stopped. Check the app and try again.".into());
                    }
                    ctx.request_repaint();
                }
                Delivery::Received { clip, play } => {
                    self.selected = Some(Selected::received(clip, play));
                    ctx.request_repaint();
                }
            }
        }
        if let Some(test) = &self.testing {
            let (running, warning) = test.status();
            if !running {
                self.testing = None;
            }
            if warning.is_some() {
                self.feedback = warning;
            }
            ctx.request_repaint_after(Duration::from_millis(200));
        }
        if !self.started && enabled && !cfg!(test) {
            self.load();
        }
        let Some(rx) = &self.pending else { return };
        let change = match rx.try_recv() {
            Ok(r) => r,
            Err(TryRecvError::Disconnected) => {
                Err(anyhow::anyhow!("The animation operation stopped."))
            }
            Err(TryRecvError::Empty) => {
                ctx.request_repaint_after(Duration::from_millis(80));
                return;
            }
        };
        self.pending = None;
        match change {
            Ok(Change::Loaded(shelf) | Change::Saved(shelf)) => {
                feed.load_library(shelf.library());
                self.shelf = Some(shelf);
                self.commands = commands::Builder::default();
                self.selected = None;
                self.incoming = None;
            }
            Ok(Change::Imported(name, clip)) => {
                self.selected = Some(Selected::new(name, clip, false))
            }
            Ok(Change::Exported(path)) => self.exported = Some(path),
            Err(e) => self.feedback = Some(e.to_string()),
        }
        ctx.request_repaint();
    }

    pub(super) fn ui(&mut self, ui: &mut Ui, feed: Option<&Feed>) {
        if !self.started && !cfg!(test) {
            self.load();
        }
        compact_card(ui, |ui| {
            heading(ui, tr("Chroma animations"));
            caption(
                ui,
                tr(
                    "Create or import a .chroma animation. A game can trigger matching clips for several device types with one event name.",
                ),
            );
            if let Some(error) = &self.feedback {
                ui.label(notice(error));
            }
            if let Some(path) = &self.exported {
                ui.label(trf!("Saved to {0}", path.display()));
            }
            if self.pending.is_some() {
                caption(ui, tr("Loading…"));
                ui.ctx().request_repaint_after(Duration::from_millis(80));
                return;
            }
            if self.selected.is_none() && self.incoming.is_some() {
                caption(
                    ui,
                    tr(
                        "Waiting up to 60 seconds for one animation. Only colors and timing are transferred.",
                    ),
                );
                if command(ui, tr("Cancel")).clicked() {
                    self.close_transfer();
                }
                return;
            }
            if self.selected.is_none() && self.browser.kind().is_none() {
                if let Some(shelf) = self.shelf.clone() {
                    if let Some(mappings) = self.commands.show(ui, &shelf.library(), feed) {
                        self.run(move || shelf.set_mappings(mappings).map(Change::Saved));
                        return;
                    }
                    if self.commands.active() {
                        return;
                    }
                }
                ui.horizontal_wrapped(|ui| {
                    if command(ui, tr("Reload library")).clicked() {
                        self.load();
                    }
                    if self.shelf.is_some() {
                        if command(ui, tr("Import")).clicked() {
                            self.browser.toggle(FileKind::Animation, None);
                        }
                        if let Some(draft) = edit::new_clip(ui) {
                            self.feedback = None;
                            self.exported = None;
                            self.selected = Some(draft);
                        }
                    }
                });
                if self.pending.is_some() {
                    return;
                }
            }
            let Some(shelf) = self.shelf.clone() else {
                return;
            };
            if let Some(kind) = self.browser.kind() {
                if let Some(path) = self.browser.show(ui) {
                    match kind {
                        FileKind::Animation => self.run(move || {
                            Ok(Change::Imported(
                                event_stem(&path),
                                Arc::new(files::import(&path)?),
                            ))
                        }),
                        FileKind::Folder => {
                            if let Some(clip) = self.selected.as_ref().map(|s| s.clip.clone()) {
                                self.run(move || files::export(&path, &clip).map(Change::Exported));
                            }
                        }
                        _ => {}
                    }
                }
                return;
            }
            let library = shelf.library();
            if self.selected.is_none() {
                if let Some(feed) = feed {
                    let sources = feed.editor_sources();
                    if !sources.is_empty() {
                        caption(
                            ui,
                            tr(
                                "Allow one animation from a local app. Apps supply their own names.",
                            ),
                        );
                        for source in sources {
                            if ui
                                .add(Button::new(trf!("Receive from {0}", &source.title)).wrap())
                                .clicked()
                            {
                                self.exported = None;
                                self.incoming = feed.receive_animation(&source);
                                self.feedback = self.incoming.is_none().then(|| {
                                    "Animation transfer stopped. Check the app and try again."
                                        .into()
                                });
                                return;
                            }
                        }
                    }
                }
                ScrollArea::vertical()
                    .id_salt("chroma-clips")
                    .max_height(230.)
                    .show(ui, |ui| {
                        for (name, clip) in library.clips() {
                            let label = format!("{name} · {}", kind_name(clip.kind()));
                            if ui.selectable_label(false, label).clicked() {
                                self.selected =
                                    Some(Selected::new(name.to_owned(), clip.clone(), true));
                                self.exported = None;
                                self.feedback = None;
                            }
                        }
                    });
                return;
            }
            let Some(sel) = &mut self.selected else {
                return;
            };
            ui.separator();
            if sel.saved {
                ui.label(&sel.name);
            } else {
                ui.label(tr("Event name"));
                ui.add(
                    TextEdit::singleline(&mut sel.name)
                        .char_limit(128)
                        .desired_width(f32::INFINITY),
                );
                caption(
                    ui,
                    tr(
                        "Use the exact event name. Events ending in _ON loop until the matching _OFF event.",
                    ),
                );
            }
            match sel.canvas(ui) {
                Ok(true) => {
                    self.feedback = None;
                    self.testing = None;
                    self.exported = None;
                    sel.discard = false;
                }
                Ok(false) => {}
                Err(e) => self.feedback = Some(e.to_string()),
            }
            if !sel.clip.fits_native_player() {
                ui.colored_label(Color32::from_rgb(243, 185, 101), native_limit(&sel.clip));
            }
            let mut close = false;
            let mut add = false;
            let mut replace = false;
            let mut remove = false;
            if sel.discard {
                caption(ui, tr("UNSAVED CHANGES"));
                ui.horizontal_wrapped(|ui| {
                    close = command(ui, tr("Discard and close")).clicked();
                    if command(ui, tr("Cancel")).clicked() {
                        sel.discard = false;
                    }
                });
            } else if sel.confirm_remove {
                ui.horizontal_wrapped(|ui| {
                    remove = command(ui, tr("Confirm removal")).clicked();
                    if command(ui, tr("Cancel")).clicked() {
                        sel.confirm_remove = false;
                    }
                });
            } else {
                ui.horizontal_wrapped(|ui| {
                    if sel.editor.is_none() && command(ui, tr("Edit")).clicked() {
                        sel.editor = Some(edit::Editor::default());
                        sel.playing = None;
                        self.testing = None;
                    }
                    if !sel.saved {
                        let valid = events::clip_name(&sel.name);
                        if ui.add_enabled(valid, Button::new(tr("Save"))).clicked() {
                            add = true;
                        }
                        if !valid && !sel.name.is_empty() {
                            caption(ui, tr("Choose a valid event name."));
                        }
                    } else if sel.editor.is_some() {
                        replace = ui
                            .add_enabled(sel.changed(), Button::new(tr("Save changes")))
                            .clicked();
                        if command(ui, tr("Save as copy")).clicked() {
                            sel.saved = false;
                            sel.original_name = None;
                            sel.name.clear();
                        }
                    } else if command(ui, tr("Remove")).clicked() {
                        sel.confirm_remove = true;
                    }
                    if command(ui, tr("Export")).clicked() {
                        self.browser.toggle(FileKind::Folder, None);
                    }
                    if let Some(feed) = feed {
                        if self.testing.is_some() {
                            if command(ui, tr("Stop")).clicked() {
                                self.testing = None;
                            }
                        } else if command(ui, tr("Test lights for 10 seconds")).clicked() {
                            self.testing = feed.audition(sel.clip.clone());
                            self.feedback = self
                                .testing
                                .is_none()
                                .then(|| "No compatible lighting device is available.".to_owned());
                        }
                    }
                    if command(ui, tr("Close")).clicked() {
                        if sel.changed() {
                            sel.discard = true;
                            sel.playing = None;
                        } else {
                            close = true;
                        }
                    }
                });
            }
            if remove || add || replace {
                let name = sel.name.clone();
                let clip = sel.clip.clone();
                self.run(move || {
                    if add {
                        shelf.add(&name, clip)
                    } else if replace {
                        shelf.replace(&name, clip)
                    } else {
                        shelf.remove(&name, clip.kind())
                    }
                    .map(Change::Saved)
                });
            } else if close {
                self.incoming = None;
                self.testing = None;
                self.selected = None;
                self.feedback = None;
                self.exported = None;
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preview_is_local_even_when_games_cannot_control_devices() {
        let mut manager = Manager::default();
        let clip = Animation::from_frames(
            Kind::Link,
            1,
            5,
            [(Duration::from_millis(80), vec![[1, 2, 3]; 5])],
        )
        .unwrap();
        let mut selected = Selected::new("Clip".into(), Arc::new(clip), true);
        selected.playing = Some(Instant::now());
        manager.selected = Some(selected);
        let ctx = Context::default();
        let feed = Feed::default();
        manager.poll(&ctx, &feed, false, true);
        assert!(manager.selected.as_ref().unwrap().playing.is_some());
        assert!(manager.testing.is_none());
        manager.poll(&ctx, &feed, false, false);
        assert!(manager.selected.as_ref().unwrap().playing.is_none());
    }
    #[test]
    fn consent_applies_to_one_local_preview_and_is_revoked_while_hidden() {
        use crate::chroma::testing::{registration, send, with_server};
        use serde_json::{Value, json};
        with_server(|feed, discovery| {
            let mut reg = registration("Game", "application");
            reg["unsynapsed_editor"] = json!(1);
            reg["device_supported"] = json!(["chromalink"]);
            let port = send(discovery, "POST", "/razer/chromasdk", &reg)["sessionid"]
                .as_u64()
                .unwrap() as u16;
            let source = feed.editor_sources().remove(0);
            let route = "/chromasdk/editor";
            let status = || send(port, "GET", route, &Value::Null);
            let ctx = Context::default();
            let mut manager = Manager {
                incoming: feed.receive_animation(&source),
                ..Default::default()
            };
            assert_eq!(status()["ready"], true);
            manager.stop_preview();
            assert_eq!(status()["ready"], false);
            manager.incoming = feed.receive_animation(&source);
            let original = Animation::from_frames(
                Kind::Link,
                1,
                5,
                (1..=2).map(|i| (Duration::from_millis(80), vec![[i, 2, 3]; 5])),
            )
            .unwrap()
            .encode();
            let data: String = original.iter().map(|b| format!("{b:02x}")).collect();
            let body = json!({"token":status()["token"], "play":true, "offset":0,
                "size":original.len(), "data":data});
            assert_eq!(send(port, "PUT", route, &body)["open"], true);
            manager.poll(&ctx, feed, true, true);
            assert_eq!(status()["open"], true);
            let selected = manager.selected.as_ref().unwrap();
            assert!(!selected.saved && selected.editor.is_some() && selected.playing.is_some());
            assert!(selected.name.is_empty() && manager.testing.is_none());
            assert!(manager.dirty());
            assert_eq!(selected.clip.encode(), original);
            assert!(manager.pending.is_none() && manager.shelf.is_none());
            manager.poll(&ctx, feed, true, false);
            assert_eq!(status()["open"], false);
            assert!(manager.selected.as_ref().unwrap().playing.is_none());
            assert_eq!(manager.selected.as_ref().unwrap().clip.encode(), original);
            // A client may get its final acknowledgment immediately before
            // the user hides the app and before the next frame can poll.
            manager.selected = None;
            manager.incoming = feed.receive_animation(&source);
            let mut retry = body;
            retry["token"] = status()["token"].clone();
            assert_eq!(send(port, "PUT", route, &retry)["open"], true);
            manager.stop_preview();
            assert!(manager.dirty());
            assert_eq!(status()["open"], false);
            let local = manager.selected.as_ref().unwrap();
            assert!(local.playing.is_none());
            assert_eq!(local.clip.encode(), original);
            send(port, "DELETE", "/chromasdk", &Value::Null);
        });
    }

    #[test]
    fn pending_save_failure_keeps_the_draft_and_vetoes_both_exit_and_install() {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        let _ = app.worker.chroma.set(Feed::default());
        let clip = Animation::from_frames(
            Kind::Link,
            1,
            5,
            [(Duration::from_millis(80), vec![[1, 2, 3]; 5])],
        )
        .unwrap();
        let mut imported = Selected::new("Original".into(), Arc::new(clip.clone()), false);
        assert!(!imported.changed());
        imported.name = "Named".into();
        assert!(imported.changed());
        imported.name = "Original".into();
        assert!(!imported.changed());
        let bytes = clip.encode();
        let mut selected = Selected::received(Arc::new(clip), false);
        assert!(selected.changed());
        selected.name = "Named".into();
        assert!(!selected.editor.as_ref().unwrap().dirty);
        let (tx, rx) = mpsc::channel();
        app.game_lights.clips = Manager {
            pending: Some(rx),
            selected: Some(selected),
            ..Default::default()
        };
        assert_eq!(
            app.restart_blocker(),
            Some("Save or discard your lighting changes before installing.")
        );
        app.request_exit(&ctx);
        assert!(app.exit_after_io && !app.closing && !app.confirming_exit());
        tx.send(Err(anyhow::anyhow!("read only"))).ok().unwrap();
        app.poll_tray(&ctx);
        assert!(app.confirming_exit() && !app.closing && !app.exit_after_io);
        assert_eq!(app.game_lights.clips.feedback.as_deref(), Some("read only"));
        assert!(app.animation_dirty());
        let vetoed = app.game_lights.clips.selected.as_ref().unwrap();
        assert_eq!(vetoed.name, "Named");
        assert_eq!(vetoed.clip.encode(), bytes);
    }

    #[test]
    fn pending_clip_io_blocks_restart_and_is_drained_on_exit() {
        let (tx, rx) = mpsc::channel();
        let mut manager = Manager {
            pending: Some(rx),
            ..Default::default()
        };
        let ctx = Context::default();
        let feed = Feed::default();
        manager.poll(&ctx, &feed, false, false);
        assert!(manager.pending());
        let path = PathBuf::from("lights.chroma");
        tx.send(Ok(Change::Exported(path.clone()))).ok().unwrap();
        manager.poll(&ctx, &feed, false, false);
        assert!(!manager.pending());
        assert_eq!(manager.exported, Some(path));
    }
    #[test]
    fn device_suffixes_are_removed_only_for_recognized_file_names() {
        for (file, name) in [
            ("@Idle_Red_Keyboard.chroma", "@Idle_Red"),
            ("Battle_ON_Chroma_Mouse.chroma", "Battle_ON"),
            ("Keyboard_Light.chroma", "Keyboard_Light"),
            ("入場_Headset.Chroma", "入場"),
        ] {
            assert_eq!(event_stem(Path::new(file)), name);
        }
    }
}
