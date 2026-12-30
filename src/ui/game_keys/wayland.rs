//! A short-lived, opt-in snapshot of the exact link and assignments.
//! Never authorize or disable a session based on a diagnostic result.
use super::*;
use crate::{
    game_keys::pointer::Button as Mouse,
    hotkeys::wayland::MappingCheck,
    ui::{
        imports::Pending,
        wayland::{input_row, permission},
    },
};
use std::path::{Path, PathBuf};

const LIFETIME: Duration = Duration::from_secs(30);

#[derive(Default)]
pub(super) struct Check {
    last: Option<Box<Snapshot>>,
}

struct Snapshot {
    started: Instant,
    program: PathBuf,
    config: Config,
    worker: Option<Pending<MappingCheck>>,
    report: Option<MappingCheck>,
}
impl Snapshot {
    fn start(path: &Path, config: &Config) -> Self {
        let program = path.to_owned();
        let pairs = config.pairs.clone();
        let worker = config
            .wayland_inputs()
            .and_then(|sources| {
                Pending::spawn(move || Ok(MappingCheck::read(&program, &sources, &pairs)))
            })
            .ok();
        Self {
            started: Instant::now(),
            program: path.to_owned(),
            config: config.clone(),
            worker,
            report: None,
        }
    }
    fn current(&self, path: &Path, config: &Config) -> bool {
        self.started.elapsed() < LIFETIME && self.program == path && &self.config == config
    }
}

impl Check {
    pub(super) fn show(&mut self, ui: &mut Ui, path: &Path, config: &Config) {
        if !crate::game_input::device_scoped() {
            return;
        }
        if let Ok(inputs) = config.wayland_inputs() {
            crate::ui::wayland::receiver_notice(ui, inputs.into_values().map(Some));
        }
        if self.last.as_ref().is_some_and(|last| {
            last.started.elapsed() >= LIFETIME || last.program == path && &last.config != config
        }) {
            self.last = None;
        }
        let busy = self
            .last
            .as_ref()
            .is_some_and(|last| last.worker.is_some() && last.current(path, config));
        if ui
            .add_enabled(!busy, Button::new(tr("Check Wayland")))
            .clicked()
        {
            self.last = Some(Box::new(Snapshot::start(path, config)));
        }
        let Some(last) = self.last.as_mut().filter(|s| s.current(path, config)) else {
            return;
        };
        ui.ctx()
            .request_repaint_after(LIFETIME.saturating_sub(last.started.elapsed()));
        if let Some(worker) = &last.worker {
            let Some(result) = worker.poll(ui.ctx()) else {
                ui.spinner();
                return;
            };
            last.worker = None;
            last.report = result.ok();
        }
        if let Some(check) = &last.report {
            report(ui, config, check);
        } else {
            caption(ui, tr("Check interrupted."));
        }
    }
}

fn source(key: u8) -> &'static str {
    if key == crate::catalog::onboard::local::physical::SLEEP {
        return tr("Sleep");
    }
    if Mouse::source(key) {
        return [
            tr("Right Click"),
            tr("Middle Click"),
            tr("Back"),
            tr("Forward"),
            tr("Scroll Up"),
            tr("Scroll Down"),
            tr("Scroll Left"),
            tr("Scroll Right"),
        ][usize::from(key - Mouse::Right as u8)];
    }
    crate::bindings::key_name(key)
}

fn report(ui: &mut Ui, config: &Config, check: &MappingCheck) {
    for (label, present) in [
        (tr("Program"), check.program),
        (tr("Focused application"), check.focus),
        (tr("Window identity"), check.window),
        (tr("Unlocked session"), check.unlocked),
    ] {
        let status = if present {
            tr("Detected")
        } else {
            tr("Unavailable")
        };
        ui.colored_label(
            if present { GREEN } else { SOFT },
            format!("{label} · {status}"),
        );
    }
    if !check.program {
        caption(ui, tr("Choose the game executable in Linked Games"));
    }
    if !check.unlocked {
        caption(ui, tr("Could not verify an unlocked desktop session."));
    }
    if !check.focus || !check.window {
        caption(
            ui,
            tr("Get the focus helper in Settings > Devices > Wayland."),
        );
        caption(
            ui,
            tr(
                "While running can still switch supported lighting, audio and profiles. Local input needs the focused game window.",
            ),
        );
    }
    if config.needs_fullscreen() && !check.fullscreen {
        caption(ui, tr("Fullscreen detection unavailable"));
    }
    if !config.needs_filter() {
        return;
    }
    ui.label(format!(
        "{} · {}",
        tr("Write access to /dev/uinput"),
        permission(check.uinput)
    ));
    for (unit, device) in &check.devices {
        let name = PRODUCTS.get(&unit.pid).map_or(tr("USB device"), |p| p.name);
        ui.label(format!("{name} · {:04X}", unit.pid));
        if device.inputs.is_empty() {
            caption(ui, tr("Device unavailable"));
        }
        for &event in &device.inputs {
            input_row(ui, event);
        }
        for (key, issue) in &device.issues {
            caption(ui, format!("{} · {}", source(*key), notice(issue)));
        }
    }
    caption(
        ui,
        tr("This check reads no keys. The app checks exclusive access when the game has focus."),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_diagnostic_expires_on_profile_edit_path_change_or_timeout() {
        let config = Config::default();
        let path = Path::new("/one/game");
        let mut snapshot = Snapshot {
            started: Instant::now(),
            program: path.to_owned(),
            config: config.clone(),
            worker: None,
            report: Some(MappingCheck::default()),
        };
        assert!(snapshot.current(path, &config));
        assert!(!snapshot.current(Path::new("/two/game"), &config));
        snapshot.config.pairs.push([4, 7]);
        assert!(!snapshot.current(path, &config));
        snapshot.config.pairs.clear();
        snapshot.started -= LIFETIME;
        assert!(!snapshot.current(path, &config));
        assert_eq!(source(4), "A");
        assert_eq!(source(Mouse::RightTilt as u8), tr("Scroll Right"));
        assert_eq!(source(Mouse::Up as u8), tr("Scroll Up"));
    }
}
