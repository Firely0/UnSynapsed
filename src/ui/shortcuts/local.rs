//! A desktop shortcut can temporarily select one software input profile
//! for one exact foreground application. Keep its authority separate from
//! both automatic game links and hardware slot actions.
use super::*;
use crate::{bindings::switch::Local, foreground::Target as Window, studio::Output};
use anyhow::{Context as _, Result, ensure};

pub(super) fn title(local: &Local, program: Option<&str>) -> String {
    let name = format!(
        "{} · {} · {} · {}",
        tr("Local profile"),
        program.unwrap_or(tr("Profile unavailable")),
        games::device_name(local.model),
        local.name
    );
    match &local.scene {
        Some(scene) => format!("{name} + {}", scene.name),
        None => name,
    }
}

pub(in crate::ui) enum Initiator {
    Link(Box<Link>),
    Stand(String, [u8; 32]),
}

impl Initiator {
    pub(in crate::ui) fn current(&self, app: &App) -> bool {
        match self {
            Self::Link(link) => {
                link.enabled
                    && app.global_links().contains(link)
                    && match &link.action {
                        Destination::Local(_) => true,
                        Destination::Macro { name, revision, .. } => {
                            app.revisions().get(name) == Some(revision)
                        }
                        _ => false,
                    }
            }
            Self::Stand(id, revision) => {
                app.active_stand_id() == Some(id)
                    && app.shortcuts.stand.is_active(id)
                    && app.revisions().values().any(|hash| hash == revision)
            }
        }
    }
}

fn window(target: &playback::Target) -> Option<Window> {
    match target {
        playback::Target::Window(window) => Some(window.clone()),
        #[cfg(target_os = "linux")]
        playback::Target::Portal(access) if access.has_window() => crate::foreground::target(),
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        _ => None,
    }
    .filter(|_| target.active())
}

impl App {
    pub(in crate::ui) fn shortcut_cycle(
        &self,
        config: &crate::game_input::Config,
        proposed: Option<Chord>,
    ) -> bool {
        self.global_links()
            .iter()
            .filter(|l| l.enabled)
            .map(|l| l.chord)
            .chain(proposed)
            .any(|key| {
                config.presses(key.usage) || key.physical_usages().any(|u| config.conflicts_with(u))
            })
    }

    fn local_origin(&self, key: Chord) -> Result<Initiator> {
        let link = self
            .global_links()
            .iter()
            .find(|l| l.enabled && l.chord == key)
            .context("Choose a local target first.")?;
        Ok(Initiator::Link(Box::new(link.clone())))
    }

    fn local_switch_window(
        &self,
        local: &Local,
        target: Option<&playback::Target>,
        devices: &controls::Devices,
    ) -> Result<Window> {
        ensure!(
            !self.assignment_pending()
                && self.shortcuts.device_step.is_none()
                && !self.macro_update_open()
                && !self.import_modal()
                && self.profile_removal.is_none()
                && self.profile_name.is_none()
                && !self.updates.modal(),
            "Finish the current device change before running this macro."
        );
        let output = crate::catalog::Product::catalog_model(local.model)
            .map_or_else(|| Output::model(local.model), Output::Product);
        ensure!(
            devices.accepts(self, output),
            "The selected device changed. Refresh the device list."
        );
        target
            .and_then(window)
            .context("The target application changed.")
    }

    pub(super) fn run_local_shortcut(
        &mut self,
        local: Local,
        key: Chord,
        at: std::time::Instant,
        target: Option<&playback::Target>,
    ) -> Result<()> {
        ensure!(
            at.elapsed() <= Duration::from_millis(250),
            "The target application changed."
        );
        let devices = controls::Devices::capture(self);
        let window = self.local_switch_window(&local, target, &devices)?;
        let source = self.local_origin(key)?;
        ensure!(
            matches!(&source, Initiator::Link(l) if matches!(&l.action, Destination::Local(v) if **v == local)),
            "Choose a local target first."
        );
        let scene = if let Some(s) = &local.scene
            && !self.output_paused(s.target)
        {
            ensure!(self.scene_ready(), "Cannot start this scene right now.");
            let scene = self.checked_switch_scene(&devices, s.target, &s.name, s.revision)?;
            Some((s.target, s.name.clone(), scene))
        } else {
            None
        };
        self.begin_local_shortcut(local, source, window)?;
        if let Some((output, name, scene)) = scene {
            self.start_scene(name, [(output, scene)].into(), false);
        }
        Ok(())
    }

    pub(super) fn run_local_macro(
        &mut self,
        local: &Local,
        session: &playback::Session,
    ) -> Result<()> {
        let window =
            self.local_switch_window(local, Some(&session.target), &self.shortcuts.devices)?;
        if let Some(s) = &local.scene
            && !self.output_paused(s.target)
        {
            ensure!(self.scene_ready(), "Cannot start this scene right now.");
            self.checked_macro_scene(s.target, &s.name, s.revision)?;
        }
        let source = if let Some(chord) = session.trigger {
            let initiator = self.local_origin(chord)?;
            ensure!(
                matches!(&initiator, Initiator::Link(l) if matches!(&l.action,
                Destination::Macro {revision, method, ..} if *revision == session.revision && *method == session.method)),
                "Choose a local target first."
            );
            initiator
        } else {
            let id = self
                .active_stand_id()
                .context("Choose a local target first.")?;
            Initiator::Stand(id.into(), session.revision)
        };
        self.begin_local_shortcut(local.clone(), source, window)
    }
}
