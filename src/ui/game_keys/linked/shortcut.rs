//! Temporary foreground overrides. Keep the selected editor, automatic
//! links and their approvals unchanged. Never retry an activation on focus.
use super::*;
use crate::{
    bindings::switch::Local, foreground::Target as Window, hotkeys::Chord, ui::shortcuts::Initiator,
};
use std::path::PathBuf;
#[cfg(test)]
mod keypads;
mod picker;
#[cfg(test)]
mod tests;

pub(in crate::ui::game_keys) struct Active {
    local: Local,
    source: Initiator,
    window: Window,
}

struct Review {
    id: String,
    path: PathBuf,
    pid: u16,
    local: Local,
    config: Config,
}

impl App {
    fn local_review(
        &self,
        key: LocalKeys,
        program: [u8; 32],
        proposed: Option<Chord>,
    ) -> Result<Review> {
        let mut matches = self
            .game_links()
            .iter()
            .filter(|(_, game)| game.shortcut_id() == Some(program));
        let (id, original) = matches
            .next()
            .filter(|_| matches.next().is_none())
            .context("Choose the game executable in Linked Games")?;
        let path = original
            .program
            .clone()
            .context("Choose the game executable in Linked Games")?;
        let mouse = key.model == WIRED
            || PRODUCTS
                .get(&key.model)
                .is_some_and(|p| p.family == "Mouse");
        let (pid, config) = self.reviewed_input(&key, mouse, Scope::Shortcut)?;
        ensure!(
            !config.empty(),
            "Save a supported button, key or gaming rule first."
        );
        ensure!(
            !self.shortcut_cycle(&config, proposed),
            "Choose a shortcut that this profile neither uses nor sends."
        );
        #[cfg(target_os = "linux")]
        if crate::game_input::device_scoped() {
            config.wayland_inputs()?;
        }
        let (model, name) = (key.model, key.profile.clone());
        let mut game = Game {
            program: Some(path.clone()),
            package: original.package.clone(),
            ..Game::new_link()
        };
        if mouse {
            game.mouse = Some(key);
        } else {
            game.keyboard = Some(key);
        }
        let local = Local {
            model,
            name,
            program,
            approval: config.approval(&game)?,
            scene: None,
        };
        local.validate()?;
        Ok(Review {
            id: id.clone(),
            path,
            pid,
            local,
            config,
        })
    }

    fn reviewed_switch(&self, local: &Local, proposed: Option<Chord>) -> Result<Review> {
        local.validate()?;
        let key = LocalKeys {
            model: local.model,
            profile: local.name.clone(),
        };
        let review = self.local_review(key, local.program, proposed)?;
        ensure!(
            review.local.approval == local.approval,
            "Mappings changed. Review before enabling again."
        );
        Ok(review)
    }

    pub(in crate::ui) fn check_local_profile(
        &self,
        local: &Local,
        proposed: Option<Chord>,
    ) -> Result<()> {
        self.reviewed_switch(local, proposed).map(drop)
    }

    fn permits_shortcut(&self, source: &Initiator) -> bool {
        self.game_keys.access == DesktopAccess::Selected
            && (self.game_keys.armed.is_none() || self.game_keys.shortcut.is_some())
            && self.game_keys.tester.is_none()
            && self.recorder.is_none()
            && self.editor.game_take.is_none()
            && self.load_error.is_none()
            && self.welcome.is_none()
            && !self.local_links_paused()
            && !self.closing
            && !self.stopped
            && !self.exit_after_io
            && !self.hardware.inventory_failed()
            && source.current(self)
    }

    pub(in crate::ui) fn begin_local_shortcut(
        &mut self,
        local: Local,
        source: Initiator,
        window: Window,
    ) -> Result<()> {
        let review = self.reviewed_switch(&local, None)?;
        ensure!(
            window.matches_program(&review.path),
            "The target application changed."
        );
        self.begin_reviewed_switch(
            review,
            Active {
                local,
                source,
                window,
            },
        )
    }

    fn begin_reviewed_switch(&mut self, review: Review, active: Active) -> Result<()> {
        ensure!(
            self.permits_shortcut(&active.source),
            "Stop the other input session first"
        );
        let mut session = Session::new(
            review.pid,
            review.local.name,
            review.id,
            review.path,
            review.config,
            &self.worker,
        )?;
        self.stop_local_keys();
        self.release_linked_focus();
        ensure!(
            self.game_keys.release_error.is_none(),
            "Stop the other input session first"
        );
        if self.playback.contains_key(&session.pid) {
            ensure!(
                self.stop_playback(session.pid),
                "Stop the other input session first"
            );
        }
        let gaming = self.input_gaming_active(&session.config);
        match session.poll_window(gaming, &active.window) {
            Ok(true) => {}
            result => {
                if let Err(e) = session.stop() {
                    self.key_release_failed(format!("Local key playback stopped. {e:#}"));
                }
                if let Err(e) = result {
                    if e.is::<crate::game_input::ReleaseError>() {
                        self.key_release_failed(format!("Local key playback stopped. {e:#}"));
                    }
                    return Err(e);
                }
                anyhow::bail!("The target application changed.");
            }
        }
        self.game_keys.check = None;
        self.game_keys.shortcut = Some(active);
        self.game_keys.armed = Some(session);
        Ok(())
    }

    // Replacing a revoked shortcut with the same shortcut between two
    // foreground polls cannot restore the old press.
    pub(in crate::ui) fn recheck_local_source(&mut self) {
        if self
            .game_keys
            .shortcut
            .as_ref()
            .is_some_and(|s| !s.source.current(self))
        {
            self.stop_local_keys();
        }
    }

    pub(in crate::ui::game_keys) fn poll_local_shortcut(&mut self, ctx: &Context) -> bool {
        let Some(active) = self.game_keys.shortcut.as_ref() else {
            return false;
        };
        let delay = Duration::from_millis(100);
        ctx.request_repaint_after(delay);
        if self.game_keys.check.is_some_and(|at| at.elapsed() < delay) {
            return true;
        }
        self.game_keys.check = Some(Instant::now());
        let window = &active.window;
        let result = if self.permits_shortcut(&active.source)
            && let Ok(review) = self.reviewed_switch(&active.local, None)
            && let Some(s) = self.game_keys.armed.as_ref()
            && review.config == s.config
            && review.id == s.game
            && review.pid == s.pid
            && review.path == s.path
            && !self.playback.contains_key(&s.pid)
        {
            let gaming = self.input_gaming_active(&s.config);
            self.game_keys
                .armed
                .as_mut()
                .unwrap()
                .poll_window(gaming, window)
        } else {
            Ok(false)
        };
        if !matches!(result, Ok(true)) {
            self.stop_local_keys();
            self.game_keys.check = None;
            if let Err(e) = result {
                self.key_session_failed(e);
            }
        }
        true
    }
}
