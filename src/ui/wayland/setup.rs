//! On demand only. Checking the desktop and exporting helpers never starts
//! an input session or installs anything.
use super::entry::Entry;
use super::*;
use crate::hotkeys::wayland::{DesktopCheck, InputEvent, InputKind, NodeAccess};
use std::{path::PathBuf, sync::mpsc};

#[derive(Default)]
pub(in crate::ui) struct Setup {
    unit: Option<Unit>,
    checked: Option<DesktopCheck>,
    entry: Entry,
    browser: file_browser::Browser,
    path: String,
    pointer: bool,
    pending: Option<mpsc::Receiver<Outcome>>,
    saved: Option<Result<PathBuf, ()>>,
    stopped: bool,
}

enum Outcome {
    Checked(Option<Unit>, DesktopCheck, Entry),
    Saved(Result<PathBuf, ()>),
}

fn export(parent: PathBuf, pointer: bool) -> Result<PathBuf, ()> {
    if !file_browser::local(&parent) || !parent.is_dir() {
        return Err(());
    }
    let dest = parent.join("focus-helpers");
    crate::games::wayland::export(&dest, pointer).map_err(|_| ())?;
    Ok(dest)
}
impl Setup {
    fn start(&mut self, ui: &Ui, job: impl FnOnce() -> Outcome + Send + 'static) {
        let (tx, rx) = mpsc::channel();
        let ctx = ui.ctx().clone();
        self.stopped = std::thread::Builder::new()
            .name("Wayland setup".into())
            .spawn(move || {
                let _ = tx.send(job());
                ctx.request_repaint();
            })
            .is_err();
        self.pending = (!self.stopped).then_some(rx);
    }

    fn update(&mut self, ui: &Ui, choices: &[(Unit, String)]) {
        if self
            .unit
            .is_some_and(|u| !choices.iter().any(|(k, _)| *k == u))
        {
            self.unit = None;
            self.checked = None;
        }
        if let Some(rx) = &self.pending {
            match rx.try_recv() {
                Ok(Outcome::Checked(unit, check, entry)) => {
                    self.entry = entry;
                    self.checked = (unit == self.unit).then_some(check)
                }
                Ok(Outcome::Saved(result)) => self.saved = Some(result),
                Err(mpsc::TryRecvError::Disconnected) => self.stopped = true,
                Err(mpsc::TryRecvError::Empty) => {
                    ui.ctx().request_repaint_after(Duration::from_millis(150));
                    return;
                }
            }
            self.pending = None;
        }
    }

    fn check(&mut self, ui: &Ui, registration: Option<bool>) {
        let unit = self.unit;
        self.checked = None;
        self.start(ui, move || {
            let entry = Entry::update(registration);
            Outcome::Checked(unit, DesktopCheck::read(unit), entry)
        });
    }

    pub(in crate::ui) fn show(&mut self, ui: &mut Ui, choices: &[(Unit, String)]) {
        self.update(ui, choices);
        caption(
            ui,
            tr(
                "Check focus, desktop portals and Linux permissions without reading input or changing access.",
            ),
        );
        ui.add_enabled_ui(self.pending.is_none(), |ui| {
            if !choices.is_empty() {
                let old = self.unit;
                ui.horizontal_wrapped(|ui| {
                    input_choice(ui, tr("USB device"), &mut self.unit, choices);
                });
                if self.unit != old {
                    self.checked = None;
                }
            }
            if command(ui, tr("Check Wayland")).clicked() {
                self.check(ui, None);
            }
        });
        if let Some(result) = &self.checked {
            report(ui, result, self.unit.is_some());
            let action = ui
                .add_enabled_ui(self.pending.is_none(), |ui| {
                    portal_entry(ui, result.registered, self.entry)
                })
                .inner;
            if action.is_some() {
                self.check(ui, action);
            }
        }
        if self.pending.is_some() {
            ui.spinner();
        }
        if self.stopped {
            caption(ui, tr("Check interrupted."));
        }
        ui.add_space(6.);
        ui.collapsing(tr("GNOME and Plasma focus helpers"), |ui| self.helpers(ui));
    }

    fn helpers(&mut self, ui: &mut Ui) {
        caption(
            ui,
            tr(
                "Export to a new focus-helpers folder. Open README.md there to set up your desktop. Nothing is installed automatically.",
            ),
        );
        ui.add_enabled_ui(self.pending.is_none(), |ui| {
            let changed = ui
                .checkbox(
                    &mut self.pointer,
                    tr("Include pointer and window positions for movement recording and playback"),
                )
                .changed();
            if self.browser.path_row(
                ui,
                &mut self.path,
                file_browser::Kind::Folder,
                tr("Choose a folder"),
            ) || changed
            {
                self.saved = None;
            }
            if ui
                .add_enabled_ui(
                    !self.path.is_empty() && self.browser.kind().is_none(),
                    |ui| command(ui, tr("Export")),
                )
                .inner
                .clicked()
            {
                let parent = file_browser::input_path(&self.path).to_owned();
                let pointer = self.pointer;
                self.saved = None;
                self.start(ui, move || Outcome::Saved(export(parent, pointer)));
            }
        });
        match &self.saved {
            Some(Ok(dest)) => {
                ui.add(
                    Label::new(trf!("Exported to {0}", dest.display()))
                        .selectable(true)
                        .wrap(),
                );
                caption(
                    ui,
                    tr(
                        "On KDE, choose System Settings > KWin Scripts > Install from File. Open UnSynapsed-Focus.kwinscript, enable UnSynapsed Focus and apply. For GNOME, see README.md.",
                    ),
                );
            }
            Some(Err(())) => caption(
                ui,
                tr(
                    "Could not create focus-helpers. Choose a writable folder where it does not already exist.",
                ),
            ),
            None => {}
        }
    }
}

fn report(ui: &mut Ui, check: &DesktopCheck, selected: bool) {
    ui.add_space(4.);
    ui.label(format!(
        "{} · {}",
        tr("Focused application"),
        if check.focus {
            tr("Detected")
        } else {
            tr("Unavailable")
        }
    ));
    if !check.focus {
        caption(
            ui,
            tr(
                "Wayland needs a compatible focus provider. On GNOME or KDE, enable UnSynapsed Focus.",
            ),
        );
    }
    caption(
        ui,
        tr("Portal versions show what the desktop offers. You still need to approve each session."),
    );
    Grid::new("wayland-portals")
        .num_columns(2)
        .spacing(vec2(22., 4.))
        .show(ui, |ui| {
            for (name, version) in [
                ("GlobalShortcuts", check.shortcuts),
                ("RemoteDesktop", check.remote),
                ("ScreenCast", check.screen),
                ("Clipboard", check.clipboard),
            ] {
                ui.label(name);
                if let Some(n) = version {
                    ui.colored_label(GREEN, format!("v{n}"));
                } else {
                    ui.colored_label(SOFT, tr("Unavailable"));
                }
                ui.end_row();
            }
        });
    if check.shortcuts.is_none() {
        caption(
            ui,
            tr("If GlobalShortcuts is unavailable, you can choose a USB source in App Shortcuts."),
        );
    }
    ui.separator();
    ui.label(format!(
        "{} · {}",
        tr("Write access to /dev/uinput"),
        permission(check.uinput)
    ));
    if selected {
        if check.inputs.is_empty() {
            ui.label(tr("Device unavailable"));
        } else {
            let readable = check
                .inputs
                .iter()
                .filter(|e| e.read == NodeAccess::Granted)
                .count();
            ui.label(trf!(
                "Readable input interfaces · {0} of {1}",
                readable,
                check.inputs.len()
            ));
            for &event in &check.inputs {
                input_row(ui, event);
            }
        }
        caption(
            ui,
            tr(
                "USB input access is separate from device settings. Grant access only to the devices you trust on this computer.",
            ),
        );
    }
}

fn portal_entry(ui: &mut Ui, registered: bool, entry: Entry) -> Option<bool> {
    ui.separator();
    ui.label(format!(
        "{} · {}",
        tr("Portal app ID"),
        if registered {
            crate::hotkeys::wayland::APP_ID
        } else {
            tr("Unknown")
        }
    ));
    match entry {
        Entry::Missing if !registered => {
            caption(
                ui,
                tr(
                    "If the desktop asks for an app ID, add a hidden .desktop file for this copy. This never starts UnSynapsed at sign-in or grants permissions.",
                ),
            );
            return command(ui, tr("Add portal entry"))
                .clicked()
                .then_some(true);
        }
        Entry::Present => {
            return command(ui, tr("Remove portal entry"))
                .clicked()
                .then_some(false);
        }
        Entry::Different => {
            caption(
                ui,
                tr("Another desktop entry exists for UnSynapsed. It was left unchanged."),
            );
        }
        Entry::Failed => {
            caption(ui, tr("Could not manage the portal entry for this copy."));
        }
        Entry::Missing => {}
    }
    None
}

pub(in crate::ui) fn permission(access: NodeAccess) -> &'static str {
    match access {
        NodeAccess::Granted => tr("Access allowed"),
        NodeAccess::Denied => tr("Access denied"),
        NodeAccess::Unavailable => tr("Unavailable"),
    }
}

pub(in crate::ui) fn input_row(ui: &mut Ui, input: InputEvent) {
    let kind = match input.kind {
        InputKind::Keyboard => tr("Keyboard"),
        InputKind::Mouse => tr("Mouse"),
        InputKind::Both => tr("Keyboard + mouse"),
        InputKind::Other => tr("Other"),
    };
    ui.horizontal_wrapped(|ui| {
        ui.monospace(format!("/dev/input/event{}", input.number));
        if let Some(n) = input.interface {
            ui.label(trf!("USB interface {0}", n));
        }
        ui.label(kind);
        let color = match input.read {
            NodeAccess::Granted => GREEN,
            NodeAccess::Denied => Color32::from_rgb(250, 182, 94),
            NodeAccess::Unavailable => SOFT,
        };
        ui.add(Label::new(RichText::new(permission(input.read)).color(color)).extend());
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn export_requires_a_new_local_subfolder_and_never_upgrades_an_existing_helper() {
        let tmp = tempfile::tempdir().unwrap();
        assert!(export("relative".into(), false).is_err());
        let out = export(tmp.path().into(), false).unwrap();
        assert_eq!(out, tmp.path().join("focus-helpers"));
        assert!(out.join("README.md").is_file());
        let js = out.join("gnome/extension.js");
        assert!(
            std::fs::read_to_string(&js)
                .unwrap()
                .contains("const allowPointer = false;")
        );
        assert!(export(tmp.path().into(), true).is_err());
        assert!(
            std::fs::read_to_string(js)
                .unwrap()
                .contains("const allowPointer = false;")
        );
    }

    #[test]
    fn the_check_is_explicit_translated_and_discarded_after_reconnect() {
        let original = Unit::new(0x0228, b"one", 1);
        let replacement = Unit::new(0x0228, b"two", 2);
        let mut check = DesktopCheck {
            remote: Some(2),
            screen: Some(4),
            inputs: vec![
                InputEvent {
                    number: 5,
                    interface: Some(0),
                    kind: InputKind::Keyboard,
                    read: NodeAccess::Granted,
                },
                InputEvent {
                    number: 300,
                    interface: Some(2),
                    kind: InputKind::Other,
                    read: NodeAccess::Denied,
                },
                InputEvent {
                    number: 9,
                    interface: None,
                    kind: InputKind::Both,
                    read: NodeAccess::Unavailable,
                },
            ],
            ..Default::default()
        };
        for &lang in Language::ALL {
            lang.activate();
            let ctx = Context::default();
            configure(&ctx);
            let mut setup = Setup {
                unit: Some(original),
                checked: Some(check.clone()),
                ..Default::default()
            };
            let screen = |s: &mut Setup, unit| {
                crate::ui::offscreen_frame(
                    &ctx,
                    RawInput {
                        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(380., 1440.))),
                        ..Default::default()
                    },
                    |ui| {
                        s.show(ui, &[(unit, "Razer".to_string())]);
                        s.helpers(ui);
                    },
                )
                .shapes
                .into_iter()
                .filter_map(|s| match s.shape {
                    Shape::Text(t) if !t.galley.text().is_empty() => {
                        assert!(
                            t.visual_bounding_rect().right() <= 382.,
                            "{lang:?} {:?} {:?}",
                            t.galley.text(),
                            t.visual_bounding_rect()
                        );
                        Some(t.galley.text().to_owned())
                    }
                    _ => None,
                })
                .collect::<Vec<_>>()
            };
            let labels = screen(&mut setup, original);
            assert!(labels.iter().any(|s| s == tr("Check Wayland")));
            let line = trf!("Readable input interfaces · {0} of {1}", 1, 3);
            assert!(labels.contains(&line));
            assert!(labels.iter().any(|s| s == tr("Add portal entry")));
            setup.entry = Entry::Present;
            setup.checked.as_mut().unwrap().registered = true;
            let registered = screen(&mut setup, original);
            assert!(!registered.iter().any(|s| s == tr("Add portal entry")));
            assert!(registered.iter().any(|s| s == tr("Remove portal entry")));
            assert!(labels.iter().any(|s| s == "/dev/input/event300"));
            assert!(labels.iter().any(|s| s == tr("Access denied")));
            assert!(setup.pending.is_none() && !setup.pointer && setup.saved.is_none());
            let (tx, rx) = mpsc::channel();
            setup.pending = Some(rx);
            tx.send(Outcome::Checked(
                Some(original),
                check.clone(),
                Entry::Missing,
            ))
            .unwrap();
            assert!(!screen(&mut setup, replacement).contains(&line));
            assert!(setup.checked.is_none() && setup.unit.is_none());
            check.focus = !check.focus;
        }
    }
}
