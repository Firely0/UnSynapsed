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
    Stand(stand::Origin),
}

impl Link {
    pub(super) fn local_authority(&self, app: &App) -> bool {
        self.enabled
            && app.global_links().contains(self)
            && match &self.action {
                Destination::Local(_) => true,
                Destination::Macro { name, revision, .. } => {
                    app.revisions().get(name) == Some(revision)
                }
                _ => false,
            }
    }
}

impl Initiator {
    pub(in crate::ui) fn current(&self, app: &App) -> bool {
        match self {
            Self::Link(link) => link.local_authority(app),
            Self::Stand(origin) => origin.current(app),
        }
    }

    fn link(&self) -> Option<&Link> {
        match self {
            Self::Link(link) => Some(link),
            Self::Stand(origin) => origin.link(),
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

    pub(super) fn local_origin(&self, key: Chord) -> Result<Initiator> {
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
        source: Initiator,
        at: PressTime,
        target: Option<&playback::Target>,
    ) -> Result<()> {
        let devices = controls::Devices::for_press(self, at.instant());
        let window = self.local_switch_window(&local, target, &devices)?;
        ensure!(
            matches!(source.link().map(|l| &l.action), Some(Destination::Local(v)) if **v == local),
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
        ensure!(
            at.elapsed() <= crate::hotkeys::TRIGGER_LIFETIME,
            "The target application changed."
        );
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
        let source = self.local_macro_origin(session.trigger, session.revision, session.method)?;
        self.begin_local_shortcut(local.clone(), source, window)
    }

    pub(super) fn local_macro_origin(
        &self,
        trigger: Option<Chord>,
        approved: [u8; 32],
        playback: Playback,
    ) -> Result<Initiator> {
        let source = if let Some(chord) = trigger {
            let initiator = self.local_origin(chord)?;
            ensure!(
                matches!(&initiator, Initiator::Link(l) if matches!(&l.action,
                Destination::Macro {revision, method, ..} if *revision == approved && *method == playback)),
                "Choose a local target first."
            );
            initiator
        } else {
            let origin = self
                .shortcuts
                .stand
                .playback
                .as_ref()
                .filter(|origin| origin.permits_step(approved, playback))
                .context("Choose a local target first.")?;
            Initiator::Stand(origin.clone())
        };
        ensure!(source.current(self), "Choose a local target first.");
        Ok(source)
    }
}
