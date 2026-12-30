//! Retain the stand event's original approvals while a macro is running
//! and while a local profile selected by that event remains active.
use super::*;
use anyhow::{Context as _, Result, ensure};

#[derive(Clone)]
pub(in crate::ui) struct Origin {
    binding: String,
    watcher: Weak<()>,
    input: Input,
}

#[derive(Clone)]
enum Input {
    Shortcut(Box<Link>),
    Macro(String, [u8; 32]),
    Pause,
}

impl Origin {
    pub(in crate::ui::shortcuts) fn current(&self, app: &App) -> bool {
        // The same rules may be active again on a replacement stand.
        self.watcher.upgrade().is_some()
            && app.active_stand_id() == Some(&self.binding)
            && app.shortcuts.stand.is_active(&self.binding)
            && match &self.input {
                Input::Shortcut(link) => link.local_authority(app),
                Input::Macro(name, revision) => app.revisions().get(name) == Some(revision),
                Input::Pause => true,
            }
    }

    pub(in crate::ui::shortcuts) fn link(&self) -> Option<&Link> {
        match &self.input {
            Input::Shortcut(link) => Some(link),
            _ => None,
        }
    }

    pub(super) fn sequence(&self) -> Result<Option<(&str, [u8; 32])>> {
        match &self.input {
            Input::Pause => Ok(None),
            Input::Macro(name, revision) => Ok(Some((name, *revision))),
            Input::Shortcut(link) => match &link.action {
                Destination::Macro {
                    name,
                    revision,
                    method: Playback::Once,
                } => Ok(Some((name, *revision))),
                _ => anyhow::bail!("The shortcut changed. Select it again."),
            },
        }
    }

    pub(in crate::ui::shortcuts) fn permits_step(
        &self,
        revision: [u8; 32],
        method: Playback,
    ) -> bool {
        method == Playback::Once
            && matches!(self.sequence(), Ok(Some((_, approved))) if approved == revision)
    }
}

impl App {
    pub(super) fn stand_origin(&self, event: StandEvent, action: &Action) -> Result<Origin> {
        let changed = "The shortcut changed. Select it again.";
        let binding = self.active_stand_id().context(changed)?;
        ensure!(
            self.shortcuts.stand.is_active(binding)
                && self.stand_rules().actions(event).any(|(_, a)| a == action),
            "{changed}"
        );
        let input = match action {
            Action::Shortcut(key, id) => {
                let link = self.stand_link(*key, id).context(changed)?;
                Input::Shortcut(Box::new(link.clone()))
            }
            Action::Macro(name, revision) => Input::Macro(name.clone(), *revision),
            Action::Pause => Input::Pause,
            _ => anyhow::bail!("{changed}"),
        };
        Ok(Origin {
            binding: binding.into(),
            watcher: self.shortcuts.stand.approval(),
            input,
        })
    }
}
