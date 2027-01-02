//! Unsaved Studio lighting, kept for the next start. It lives in a key of its
//! own, so older versions load the same file and write it back unchanged.
//! Nothing here plays lighting or reaches a device.
use super::timeline::Draft;
use super::*;
use std::time::{Duration, Instant};

const KEY: &str = "studio_draft";
/// An edit is saved once it pauses. A failed save waits longer.
const PAUSE: Duration = Duration::from_secs(1);
const RETRY: Duration = Duration::from_secs(10);

#[derive(Default)]
pub(super) struct Keeper {
    kept: Option<Draft>,
    /// Only replace or clear a draft we recovered or wrote ourselves.
    on_disk: bool,
    /// When to write it, if it changed.
    due: Option<Instant>,
}

impl App {
    /// Open the lighting that the last session left unsaved.
    pub(super) fn recover_draft(&mut self, data: &Preferences) {
        let prefs = &mut self.desk.prefs;
        if let Some(draft) = data.extensions.get(KEY).and_then(Draft::read)
            && prefs.studio.recover(data, &draft)
        {
            self.studio.load_ambient(prefs.studio.ambient());
            prefs.draft.kept = Some(draft);
            prefs.draft.on_disk = true;
        }
    }

    /// Only the main library keeps its Studio for the next start.
    fn note_draft(&mut self) {
        // Lighting discarded on the way out stays discarded.
        if self.closing || self.finishing_exit || self.devices.current.is_some() {
            return;
        }
        let State {
            studio,
            data,
            draft,
            ..
        } = &mut self.desk.prefs;
        if studio.keep(data, &mut draft.kept) {
            draft.due = Some(Instant::now() + PAUSE);
        }
    }

    /// Unlike a choice the user made, this fails silently.
    fn store_draft(&mut self) -> bool {
        if !self.desk.prefs.draft.on_disk && self.desk.prefs.data.extensions.contains_key(KEY) {
            // A draft saved by a newer version may not be readable here.
            self.desk.prefs.draft.due = Some(Instant::now() + RETRY);
            return false;
        }
        let kept = self.desk.prefs.draft.kept.as_ref();
        let Ok(kept) = kept.map(serde_json::to_value).transpose() else {
            self.desk.prefs.draft.due = Some(Instant::now() + RETRY);
            return false;
        };
        let mut next = self.desk.prefs.data.clone();
        match kept {
            Some(draft) => next.extensions.insert(KEY.into(), draft),
            None => next.extensions.remove(KEY),
        };
        let status = std::mem::take(&mut self.msg);
        let dialog = self.desk.message.take();
        let saved = self.store_preferences(next);
        self.msg = status;
        self.desk.message = dialog;
        if saved {
            self.desk.prefs.draft.on_disk = self.desk.prefs.draft.kept.is_some();
        }
        self.desk.prefs.draft.due = (!saved).then(|| Instant::now() + RETRY);
        saved
    }

    pub(in crate::ui) fn save_draft(&mut self, ctx: &Context) {
        self.note_draft();
        let Some(due) = self.desk.prefs.draft.due else {
            return;
        };
        let wait = due.saturating_duration_since(Instant::now());
        if wait.is_zero() {
            self.store_draft();
        } else {
            ctx.request_repaint_after(wait);
        }
    }

    /// True when the next start opens the Studio as it is now. Lighting that
    /// could not be stored or opened again still needs the question.
    pub(in crate::ui) fn keep_draft(&mut self) -> bool {
        let dirty = self.studio_dirty();
        if self.devices.current.is_some() || self.ambient_draft().validate().is_err() {
            return !dirty;
        }
        self.note_draft();
        self.desk.prefs.draft.due.is_none()
            || self.store_draft()
            || (!dirty && !self.desk.prefs.draft.on_disk)
    }

    /// Commit the timeline and removal of its recovery copy together. A crash
    /// between frames must never reopen an older draft over a successful save.
    pub(super) fn commit_studio_edit(&mut self, mut next: Preferences) -> bool {
        if self.desk.prefs.draft.on_disk {
            next.extensions.remove(KEY);
        }
        if !self.store_preferences(next) {
            return false;
        }
        self.desk.prefs.draft = Keeper::default();
        true
    }

    pub(super) fn discard_draft(&mut self) -> bool {
        if !self.desk.prefs.draft.on_disk {
            self.desk.prefs.draft = Keeper::default();
            return true;
        }
        let status = self.msg.clone();
        let saved = self.commit_studio_edit(self.desk.prefs.data.clone());
        self.msg = status;
        saved
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    fn desktop() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let file = serde_json::json!({"schema_version": 1, "welcome_complete": true});
        fs::write(dir.path().join("desktop.json"), file.to_string()).unwrap();
        dir
    }
    fn start(ctx: &Context, dir: &tempfile::TempDir) -> App {
        let mut app = App::workspace(ctx);
        app.test_desktop(dir);
        app
    }
    fn read(dir: &tempfile::TempDir) -> Value {
        serde_json::from_slice(&fs::read(dir.path().join("desktop.json")).unwrap()).unwrap()
    }
    /// An edit that only changes the draft.
    fn edit(app: &mut App, spatial: bool) {
        app.edit_ambient_preset(
            Some(crate::studio::ambient::Preset {
                region: [0, 0, 50, 100],
                spatial,
                rate: Default::default(),
                tuning: Default::default(),
                overlay: None,
            }),
            false,
        );
    }

    #[test]
    fn unsaved_lighting_is_stored_after_a_pause_and_opens_again_without_playing() {
        let dir = desktop();
        let ctx = Context::default();
        let mut app = start(&ctx, &dir);
        edit(&mut app, true);
        app.save_draft(&ctx);
        assert!(read(&dir).get(KEY).is_none());
        app.desk.prefs.draft.due = Some(Instant::now());
        app.save_draft(&ctx);
        assert!(read(&dir)[KEY].is_object());
        assert!(app.desk.prefs.draft.due.is_none());

        let mut next = start(&ctx, &dir);
        assert!(next.studio_dirty());
        assert!(next.ambient_draft() == app.ambient_draft());
        assert!(next.timelines().is_empty());
        assert!(!next.studio.test_pending() && next.pending.is_none());
        // Nothing changed, so nothing is written.
        next.save_draft(&ctx);
        assert!(next.desk.prefs.draft.due.is_none());
        // Undoing the edit also removes the copy.
        next.edit_ambient_preset(None, false);
        assert!(!next.studio_dirty());
        next.request_exit(&ctx);
        assert!(next.closing);
        assert!(read(&dir).get(KEY).is_none());
        assert!(!start(&ctx, &dir).studio_dirty());
    }

    #[test]
    fn exit_keeps_unsaved_lighting_and_only_asks_when_it_cannot() {
        let dir = desktop();
        let ctx = Context::default();
        let mut app = start(&ctx, &dir);
        edit(&mut app, true);
        app.request_exit(&ctx);
        assert!(app.closing && !app.confirming_studio_exit());
        assert!(read(&dir)[KEY].is_object());

        // Another instance changed the file, so this one can't keep it.
        let mut next = start(&ctx, &dir);
        let other = r#"{"schema_version":1,"welcome_complete":true,"other":1}"#;
        fs::write(dir.path().join("desktop.json"), other).unwrap();
        edit(&mut next, false);
        next.request_exit(&ctx);
        assert!(!next.closing && next.confirming_studio_exit());
        assert!(next.desk.message.is_none());
    }

    #[test]
    fn a_draft_from_a_newer_version_is_ignored_and_stays_in_the_file() {
        let dir = desktop();
        let ctx = Context::default();
        let path = dir.path().join("desktop.json");
        let mut file = read(&dir);
        file[KEY] = serde_json::json!({"name": "", "timeline": {"future": true}});
        fs::write(&path, file.to_string()).unwrap();
        let mut app = start(&ctx, &dir);
        assert!(!app.devices.desktop_unavailable && !app.studio_dirty());
        edit(&mut app, true);
        assert!(!app.keep_draft());
        assert!(app.discard_draft());
        app.edit_ambient_preset(None, false);
        app.request_exit(&ctx);
        assert!(app.closing);
        assert_eq!(read(&dir)[KEY], file[KEY]);
    }
}
