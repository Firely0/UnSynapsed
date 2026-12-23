//! The chooser displays files only while a user is editing a shortcut.
//! No external application runs while selecting or verifying the target.
use super::*;
use crate::ui::file_browser::{Browser, Kind};
use std::{
    path::Path,
    sync::{Arc, Weak, mpsc},
    time::Instant,
};

#[derive(Default)]
pub(super) struct Picker {
    web: bool,
    input: String,
    files: Browser,
    message: String,
    checking: Option<mpsc::Receiver<Result<Launch, String>>>,
}
impl Picker {
    pub(super) fn has_text(&self) -> bool {
        !self.input.is_empty()
    }
    pub(super) fn file(&mut self, path: &Path) {
        if self.checking.is_some() {
            return;
        }
        self.web = false;
        self.input = path.display().to_string();
        self.files.close();
        self.message.clear();
    }
    fn show(&mut self, ui: &mut Ui) -> Option<Launch> {
        if let Some(rx) = &self.checking {
            let result = match rx.try_recv() {
                Ok(r) => r,
                Err(mpsc::TryRecvError::Empty) => {
                    ui.spinner();
                    caption(ui, tr("Checking application…"));
                    return None;
                }
                Err(mpsc::TryRecvError::Disconnected) => Err("Check interrupted.".into()),
            };
            self.checking = None;
            match result {
                Ok(action) => return Some(action),
                Err(e) => self.message = e,
            }
        }
        ui.horizontal_wrapped(|ui| {
            if ui
                .selectable_value(&mut self.web, false, tr("Program"))
                .changed()
                || ui
                    .selectable_value(&mut self.web, true, tr("Website"))
                    .changed()
            {
                self.input.clear();
                self.message.clear();
                self.files.close();
            }
        });
        ui.add(
            TextEdit::singleline(&mut self.input)
                .desired_width(ui.available_width())
                .hint_text(if self.web {
                    "https://"
                } else if cfg!(windows) {
                    tr("Drop an .exe or .lnk, or enter its path")
                } else {
                    tr("Drop app or enter its full path")
                }),
        );
        if !self.web {
            if small(
                ui,
                if self.files.kind().is_some() {
                    tr("Cancel")
                } else {
                    tr("Browse…")
                },
            )
            .clicked()
            {
                self.files.toggle(
                    Kind::Launch,
                    Some(crate::ui::file_browser::input_path(&self.input)),
                );
            }
            if let Some(path) = self.files.show(ui) {
                self.file(&path);
            }
        }
        if !self.message.is_empty() {
            ui.colored_label(Color32::LIGHT_RED, notice(&self.message));
        }
        caption(
            ui,
            if self.web {
                tr("The shortcut opens this address in your browser.")
            } else if cfg!(windows) {
                tr(
                    "Use a local .exe or a Windows shortcut with no arguments. Review the executable before saving.",
                )
            } else {
                tr("The shortcut opens this application without arguments.")
            },
        );
        if primary(ui, tr("Use target"), !self.input.trim().is_empty()) {
            let (tx, rx) = mpsc::channel();
            let input = self.input.clone();
            let web = self.web;
            let ctx = ui.ctx().clone();
            self.checking = Some(rx);
            std::thread::spawn(move || {
                let _ = tx.send(Launch::approve(&input, web).map_err(|e| format!("{e:#}")));
                ctx.request_repaint();
            });
        }
        None
    }
}

pub(super) fn choose(ui: &mut Ui, picker: &mut Option<Picker>) -> Option<Launch> {
    if picker.is_none() {
        if small(ui, tr("Launch…")).clicked() {
            *picker = Some(Picker::default());
        }
        return None;
    }
    let choice = ui
        .push_id("choose-launch-target", |ui| picker.as_mut()?.show(ui))
        .inner;
    if choice.is_some() || small(ui, tr("Cancel launch")).clicked() {
        *picker = None;
    }
    choice
}

// Desktop listeners filter held keys. Allow independent presses while an
// earlier executable is being checked, without ever queuing future launches.
const MAX_CHECKS: usize = 4;
const MAX_PER_SECOND: usize = 12;

#[derive(Default)]
pub(super) struct Running {
    checks: Vec<mpsc::Receiver<Result<(), String>>>,
    recent: VecDeque<Instant>,
    approval: Arc<()>,
    revoked: Option<Instant>,
}

fn approved(global: &Weak<()>, stand: Option<&Weak<()>>) -> bool {
    global.upgrade().is_some() && stand.is_none_or(|source| source.upgrade().is_some())
}

impl Running {
    pub fn revoke(&mut self) {
        self.revoked = Some(Instant::now());
        if Arc::weak_count(&self.approval) != 0 {
            self.approval = Arc::default();
        }
    }

    pub fn start(
        &mut self,
        ctx: &Context,
        at: Instant,
        action: Launch,
        stand: Option<Weak<()>>,
    ) -> anyhow::Result<()> {
        self.check(ctx, at, move |approval| {
            action
                .open_if(|| approved(&approval, stand.as_ref()))
                .map_err(|e| format!("{} · {e:#}", action.label()))
        })
    }

    fn check(
        &mut self,
        ctx: &Context,
        at: Instant,
        launch: impl FnOnce(Weak<()>) -> Result<(), String> + Send + 'static,
    ) -> anyhow::Result<()> {
        // A hotkey pressed before reassignment cannot launch its new target.
        if self.revoked.is_some_and(|revoked| at <= revoked) {
            return Ok(());
        }
        let now = Instant::now();
        self.recent
            .retain(|t| now.duration_since(*t) < Duration::from_secs(1));
        anyhow::ensure!(
            self.checks.len() < MAX_CHECKS && self.recent.len() < MAX_PER_SECOND,
            "Too many launch requests. Wait a moment and press the shortcut again."
        );
        let (tx, rx) = mpsc::channel();
        let ctx = ctx.clone();
        let approval = Arc::downgrade(&self.approval);
        std::thread::Builder::new()
            .name("launch shortcut".into())
            .spawn(move || {
                let _ = tx.send(launch(approval));
                ctx.request_repaint();
            })?;
        self.recent.push_back(now);
        self.checks.push(rx);
        Ok(())
    }

    pub fn error(&mut self) -> Option<String> {
        let mut errors = Vec::new();
        self.checks.retain(|rx| {
            match rx.try_recv() {
                Ok(Ok(())) => {}
                Ok(Err(e)) => errors.push(e),
                Err(mpsc::TryRecvError::Empty) => return true,
                Err(mpsc::TryRecvError::Disconnected) => {
                    errors.push("Could not start the application.".into())
                }
            }
            false
        });
        (!errors.is_empty()).then(|| errors.join("\n"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rapid_presses_start_independent_checks_and_never_queue_a_burst() -> anyhow::Result<()> {
        let ctx = Context::default();
        let mut running = Running::default();
        let timeout = Duration::from_secs(5);
        let (started, count) = mpsc::channel();
        let mut release = vec![];
        for key in [104, 104, 105, 104] {
            let (tx, wait) = mpsc::channel();
            release.push(tx);
            let started = started.clone();
            running.check(&ctx, Instant::now(), move |approval| {
                started.send(key).unwrap();
                wait.recv_timeout(timeout).unwrap();
                assert!(approval.upgrade().is_some());
                Ok(())
            })?;
            assert_eq!(count.recv_timeout(timeout)?, key);
        }
        assert!(
            running
                .check(&ctx, Instant::now(), |_| panic!("over capacity"))
                .is_err()
        );
        assert!(running.error().is_none());
        for tx in release {
            tx.send(())?;
        }
        for rx in running.checks.drain(..) {
            assert_eq!(rx.recv_timeout(timeout)?, Ok(()));
        }
        assert!(count.try_recv().is_err());
        // Even if every OS handoff is instantaneous, a repeating source is bounded.
        running.recent = VecDeque::from([Instant::now(); MAX_PER_SECOND]);
        assert!(
            running
                .check(&ctx, Instant::now(), |_| panic!("unbounded repeat"))
                .is_err()
        );
        Ok(())
    }

    #[test]
    fn changing_a_launch_link_revokes_pending_and_earlier_presses() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        app.test_desktop(&dir);
        let mut link = Link {
            chord: Chord {
                usage: 104,
                mods: 0,
            },
            action: Destination::Launch(Launch::Website("https://example.org".into())),
            enabled: true,
        };
        assert!(app.save_global_links(vec![link.clone()]));
        let before = Instant::now();
        let approval = Arc::downgrade(&app.shortcuts.launching.approval);
        assert!(app.save_global_links(vec![link.clone()]));
        assert!(approval.upgrade().is_some());
        let (resume, wait) = mpsc::channel();
        let timeout = Duration::from_secs(5);
        app.shortcuts
            .launching
            .check(&ctx, Instant::now(), move |grant| {
                wait.recv_timeout(timeout).unwrap();
                assert!(grant.upgrade().is_none());
                Ok(())
            })?;
        link.enabled = false;
        assert!(app.save_global_links(vec![link]));
        assert!(approval.upgrade().is_none());
        let running = &mut app.shortcuts.launching;
        resume.send(())?;
        assert_eq!(running.checks.pop().unwrap().recv_timeout(timeout)?, Ok(()));
        running.check(&ctx, before, |_| panic!("stale shortcut"))?;
        assert!(running.checks.is_empty());
        let approval = Arc::downgrade(&running.approval);
        app.shortcuts.registry.errors.insert(
            Chord {
                usage: 104,
                mods: 0,
            },
            "old listener".into(),
        );
        app.worker_stopped();
        assert!(approval.upgrade().is_none());
        assert!(app.shortcuts.registry.errors.is_empty());
        let approval = Arc::downgrade(&app.shortcuts.launching.approval);
        drop(app);
        assert!(approval.upgrade().is_none());
        Ok(())
    }

    #[test]
    fn changing_the_stand_rule_only_releases_its_own_presses() {
        let mut state = State::default();
        let desktop = Arc::downgrade(&state.launching.approval);
        let sensor = state.stand.launch_approval();
        assert!(approved(&desktop, Some(&sensor)));
        state.stand.suspend();
        assert!(!approved(&desktop, Some(&sensor)));
        assert!(approved(&desktop, None));
        let next = state.stand.launch_approval();
        state.revoke_launches();
        assert!(!approved(&desktop, Some(&next)));
    }

    #[test]
    fn replacing_a_stand_revokes_only_its_pending_launches() {
        let mut app = App::workspace(&Context::default());
        let desktop = Arc::downgrade(&app.shortcuts.launching.approval);
        let sensor = app.shortcuts.stand.launch_approval();
        app.disconnect_catalog(0x028d);
        assert!(approved(&desktop, Some(&sensor)));
        app.disconnect_catalog(crate::catalog::onboard::local::StandInput::PID);
        assert!(!approved(&desktop, Some(&sensor)));
        assert!(approved(&desktop, None));
        let next = app.shortcuts.stand.launch_approval();
        assert!(approved(&desktop, Some(&next)));
    }

    #[test]
    fn tray_keeps_approved_presses_but_suspended_shortcuts_revoke_them() {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        // No native registrations or real applications.
        assert!(app.global_links().is_empty());
        app.tray = Some(crate::tray::Tray::mock(&ctx, true, false));
        let approval = Arc::downgrade(&app.shortcuts.launching.approval);
        let _ = ctx.run_logic(&RawInput::default(), |ctx| {
            app.close_window(ctx);
            app.poll_shortcuts(ctx);
        });
        assert!(!app.closing && approval.upgrade().is_some());
        app.confirmation = Some(Job::Inspect(0xab));
        let _ = ctx.run_logic(&RawInput::default(), |ctx| app.poll_shortcuts(ctx));
        assert!(approval.upgrade().is_none());
        app.confirmation = None;
        app.profile_removal = Some((crate::ui::profiles::Group::Catalog(0x028d), "Local".into()));
        let grant = Arc::downgrade(&app.shortcuts.launching.approval);
        let _ = ctx.run_logic(&RawInput::default(), |ctx| app.poll_shortcuts(ctx));
        assert!(grant.upgrade().is_none());
        app.profile_removal = None;
        let grant = Arc::downgrade(&app.shortcuts.launching.approval);
        let _ = ctx.run_logic(&RawInput::default(), |ctx| app.poll_shortcuts(ctx));
        assert!(grant.upgrade().is_some());
        app.exit_after_io = true;
        let _ = ctx.run_logic(&RawInput::default(), |ctx| app.poll_shortcuts(ctx));
        assert!(grant.upgrade().is_none());
    }

    #[test]
    fn a_slow_check_cannot_hide_another_launch_error() {
        let mut running = Running::default();
        let (_slow, pending) = mpsc::channel();
        let (tx, failed) = mpsc::channel();
        running.checks.extend([pending, failed]);
        tx.send(Err("Application changed".into())).unwrap();
        assert_eq!(running.error().as_deref(), Some("Application changed"));
        assert_eq!(running.checks.len(), 1);
        assert!(running.error().is_none());
    }
}
