//! An ordinary desktop event carries no USB connection identity. One editor
//! owns those mappings. Device-specific profiles continue to run elsewhere.
use super::*;
use std::collections::BTreeSet;

#[derive(Default, PartialEq, Eq)]
pub(in crate::ui) enum DesktopAccess {
    #[default]
    Selected,
    Hidden,
    // A lone USB unit can retain its numbered library across restarts.
    // Reserve every enabled shortcut in the visible primary workspace.
    Retained(BTreeSet<u8>),
}

impl DesktopAccess {
    pub(super) fn permits(&self, config: &Config, remembered: bool) -> bool {
        if !config.needs_filter() {
            return true;
        }
        match self {
            Self::Selected => true,
            Self::Hidden => false,
            Self::Retained(keys) => {
                remembered && !keys.iter().any(|&key| config.conflicts_with(key))
            }
        }
    }
}

impl State {
    pub(in crate::ui) fn desktop_hidden(&self) -> bool {
        self.access == DesktopAccess::Hidden
    }

    pub(in crate::ui) fn can_retain_desktop(&self) -> bool {
        self.release_error.is_none()
    }

    // Dismissing the actual warning allows a new, explicit selection. It
    // does not unpause the affected links or count as a successful release.
    pub(in crate::ui) fn acknowledge_release(&mut self, message: &str) {
        if self.release_error.as_deref() == Some(message) {
            self.release_acknowledged = true;
        }
    }

    fn check_handoff(&self) -> anyhow::Result<()> {
        if !self.release_acknowledged
            && let Some(error) = &self.release_error
        {
            anyhow::bail!("{error}");
        }
        Ok(())
    }

    #[cfg(test)]
    pub(in crate::ui) fn stage_reviewed_link(&mut self, session: Session) {
        // Exercise workspace changes without inspecting the real foreground.
        self.linked.push(session);
    }
    pub(in crate::ui) fn hidden() -> Self {
        Self {
            access: DesktopAccess::Hidden,
            ..Self::default()
        }
    }
    pub(in crate::ui) fn select_workspace(&mut self) {
        if self.access == DesktopAccess::Selected {
            return;
        }
        self.access = DesktopAccess::Selected;
        self.check = None;
        self.retry_link = None;
    }
}

impl App {
    pub(super) fn owns_link(&self, session: &Session) -> bool {
        self.game_keys.access.permits(
            &session.config,
            self.game_links()
                .get(&session.game)
                .is_some_and(|g| g.local_approval.is_some()),
        )
    }

    pub(in crate::ui) fn can_delegate_keys(&self) -> bool {
        self.linked_permitted()
            && !self.exit_after_io
            && !self.local_links_paused()
            && self.keyboard_block_status().is_none()
            && !self
                .game_keys
                .linked
                .iter()
                .any(|s| s.config.needs_filter())
            && !self.online
            && self.hardware.connected.iter().all(|pid| {
                PRODUCTS.get(pid).is_some_and(|p| {
                    !matches!(p.family, "Keyboard" | "Keypad" | "Laptop" | "Mouse")
                })
            })
    }

    pub(in crate::ui) fn set_desktop_access(&mut self, next: DesktopAccess) -> anyhow::Result<()> {
        if self.game_keys.access == next {
            return self.game_keys.check_handoff();
        }
        if self.game_keys.shortcut.is_some() {
            self.stop_local_keys();
        }
        let mut result = if next == DesktopAccess::Selected {
            Ok(())
        } else {
            self.release_keyboard_blocks()
        };
        let state = &mut self.game_keys;
        let games = self.desk.game_links();
        state.access = next;
        state.check = None;
        state.retry_link = None;
        // Check every release even when an earlier one failed. A failed
        // worker must not be kept for the return trip to this workspace.
        let mut retain = |session: &mut Session, remembered: bool| {
            if state.access.permits(&session.config, remembered) {
                return true;
            }
            match session.suspend_desktop() {
                Ok(resumable) => resumable,
                Err(e) => {
                    if result.is_ok() {
                        result = Err(e);
                        state.failed_link = Some(session.game.clone());
                    }
                    false
                }
            }
        };
        if let Some(session) = &mut state.armed
            && !retain(session, false)
        {
            state.armed = None;
        }
        state.linked.retain_mut(|session| {
            let remembered = games
                .get(&session.game)
                .is_some_and(|g| g.local_approval.is_some());
            retain(session, remembered)
        });
        if let Err(error) = &result {
            state.release_error = Some(format!("Local key playback stopped. {error:#}"));
            state.release_acknowledged = false;
        }
        // Shortcut and hybrid sessions also report through key_release_failed.
        // They have already consumed their handles when we reach this point.
        state.check_handoff()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manual_keyboard_session_waits_for_its_selected_editor() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("player.exe");
        std::fs::write(&path, [])?;
        let mut app = App::workspace(&Context::default());
        app.test_desktop(&dir);
        let pid = 0x021b;
        let mut config = Config::default();
        config.pairs.push([4, 7]);
        app.game_keys.armed = Some(Session::new(
            pid,
            "Default".into(),
            "player.exe".into(),
            path,
            config,
            &app.worker,
        )?);
        assert!(app.foreground_inputs(pid));
        app.set_desktop_access(DesktopAccess::Hidden)?;
        assert!(!app.foreground_inputs(pid));
        assert!(app.game_keys.armed.is_some());
        app.set_desktop_access(DesktopAccess::Retained(Default::default()))?;
        assert!(!app.foreground_inputs(pid));
        app.game_keys.select_workspace();
        assert!(app.foreground_inputs(pid));
        Ok(())
    }
}
