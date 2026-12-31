//! A sensor does not emit a desktop hotkey. Authorize its existing,
//! reviewed actions for the active stand profile and sensor session.
use super::*;
use crate::hotkeys::wayland::{Kind as Grant, Sensor};
use anyhow::{Context as _, Result};
use run::EventInput;
use std::collections::BTreeSet;

impl App {
    fn stand_requirements(&self, rules: &Rules) -> BTreeSet<Grant> {
        rules
            .0
            .iter()
            .filter(|r| r.enabled && self.stand_ready(r))
            .flat_map(|r| r.events.iter().flatten())
            .filter_map(|a| match a {
                Action::Pause => Some(Grant::Media),
                Action::Macro(_, h) => self.reviewed_macros().access.get(h).copied(),
                Action::Shortcut(key, hash) => {
                    let d = self.stand_shortcut(*key, hash)?;
                    matches!(
                        d,
                        Destination::Local(_) | Destination::Text(_) | Destination::Macro { .. }
                    )
                    .then(|| self.portal_route(d))?
                }
                _ => None,
            })
            .collect()
    }
    pub(super) fn wayland_stand_input(
        &self,
        window: &Window,
        at: Instant,
        request: EventInput,
    ) -> Result<playback::Target> {
        let kind = match request {
            EventInput::Pause => Grant::Media,
            EventInput::Local => Grant::Commands,
            EventInput::Text => Grant::Text,
            EventInput::Macro(h) => *self
                .reviewed_macros()
                .access
                .get(&h)
                .context("Review changed or unavailable actions.")?,
        };
        let (_, session) = self
            .shortcuts
            .stand
            .input
            .as_ref()
            .filter(|(profile, _)| {
                self.library
                    .products
                    .get(&PID)
                    .is_some_and(|p| p.selected == *profile)
                    && self
                        .active_stand_id()
                        .is_some_and(|id| self.shortcuts.stand.is_active(id))
            })
            .context("Enable input for the headset stand in Automations.")?;
        Ok(playback::Target::Portal(session.approve(kind, at, window)?))
    }
    pub(super) fn stand_permissions(&mut self, ui: &mut Ui, rules: &Rules, profile: &str) {
        if !self
            .active_stand_id()
            .is_some_and(|id| self.shortcuts.stand.is_active(id))
        {
            return;
        }
        let kinds = self.stand_requirements(rules);
        if kinds.is_empty() && self.shortcuts.stand.input.is_none() {
            return;
        }
        ui.add_space(8.);
        caption(
            ui,
            tr(
                "Pause, macros and text from the stand need a focused window and permission for this session. Text replaces the clipboard.",
            ),
        );
        if let Some((_, sensor)) = &self.shortcuts.stand.input {
            match sensor.status() {
                Ok(()) => caption(ui, tr("Stand input enabled")),
                Err(e) => {
                    ui.colored_label(Color32::LIGHT_RED, notice(format!("{e:#}")));
                }
            }
            if command(ui, tr("Stop playback")).clicked() {
                self.shortcuts.stand.input = None;
                self.shortcuts.stand.discard_pending();
            }
            return;
        }
        caption(
            ui,
            tr("Use the desktop portal or allow virtual input through /dev/uinput."),
        );
        ui.horizontal_wrapped(|ui| {
            for (native, label) in [
                (false, tr("Use desktop portals")),
                (true, tr("Use /dev/uinput")),
            ] {
                if command(ui, label).clicked() {
                    self.shortcuts.stand.discard_pending();
                    self.shortcuts.stand.input = Some((
                        profile.to_owned(),
                        Sensor::start(kinds.clone(), native, self.wake.clone()),
                    ));
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_enabled_unchanged_stand_macros_can_request_extra_permissions() {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        let name = "Paste";
        app.library.macros.push(Sequence {
            name: name.into(),
            steps: vec![Step::Text("Ω".into()), Step::Cursor(100, 400)],
        });
        let hash = playback::revision(name, &app.library.macros).unwrap();
        let mut item = config::Item::empty(Kind::Macro);
        item.events[0] = Some(Action::Macro(name.into(), hash));
        let mut rules = Rules(vec![item]);
        assert_eq!(
            app.stand_requirements(&rules),
            BTreeSet::from([Grant::Timeline {
                text: true,
                pointer: true
            }])
        );
        rules.0[0].enabled = false;
        assert!(app.stand_requirements(&rules).is_empty());
        rules.0[0].enabled = true;
        rules.0[0].events[0] = Some(Action::Macro(name.into(), [9; 32]));
        assert!(app.stand_requirements(&rules).is_empty());
        assert!(app.shortcuts.stand.input.is_none());
    }
}
