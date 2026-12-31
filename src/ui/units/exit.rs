//! The tray and installer belong to the window. No single editor can know
//! whether a second keyboard still owns a temporary switch or profile mode.
use super::*;
use std::time::Instant;

pub(super) const RECOVERY_LIMIT: Duration = Duration::from_secs(10);
const RECOVERY_MESSAGE: &str = "Could not confirm that all keyboard settings were restored. Reconnect the keyboard before using it again.";

#[derive(Default, PartialEq, Eq)]
pub(super) enum Exit {
    #[default]
    Open,
    Checking(Instant),
    Unconfirmed,
    Complete,
}

#[derive(Default)]
struct Recovery {
    pending: bool,
    failed: bool,
    playback_failed: bool,
}

impl Recovery {
    fn observe(&mut self, state: Option<bool>) {
        self.pending |= state.is_none();
        self.failed |= state == Some(false);
    }
}

impl App {
    pub(super) fn stop_playback_for_exit(&mut self) -> bool {
        let mut released = self.shortcuts.stop_for_exit();
        self.mouse_shifts = Default::default();
        // Local playback is independent of the desktop shortcuts. Join
        // every session now, while its worker can still restore input mode.
        // Dropping the sessions after installer handoff loses these results.
        while let Some((&pid, _)) = self.playback.first_key_value() {
            released &= self.stop_playback(pid);
        }
        released
    }

    fn stop_for_exit(&mut self, ctx: &Context, progress: &mut Recovery) {
        // Drain the worker's answers without running profile activation,
        // polling or focus logic that could acquire a fresh lease.
        self.automatic_audio.cancel();
        self.replies();
        progress.observe(self.audio_route.stop_for_exit(ctx));
        self.poll_game_library(ctx, false);
        progress.pending |= self.game_library_pending();
        progress.playback_failed |= !self.stop_playback_for_exit();
        self.stop_keyboard_blocks();
        progress.observe(Some(self.stop_foreground_inputs_for_exit()));
        #[cfg(windows)]
        if self.hybrid_exit_needs_check() {
            progress.observe(self.hybrid_exit_ready(ctx));
        }
        #[cfg(not(windows))]
        let _ = ctx;
        if self.native_exit_needs_check() {
            progress.observe(self.native_exit_status());
        }
    }
}

impl Window {
    fn install_blocker(&self) -> Option<&'static str> {
        // The foreground checked itself immediately before staging. Check
        // every other editor, including a primary behind a numbered device.
        if self.active.is_some()
            && let Some(reason) = self.main.restart_blocker()
        {
            return Some(reason);
        }
        self.peers
            .iter()
            .filter(|(unit, _)| Some(**unit) != self.active)
            .find_map(|(_, app)| app.restart_blocker())
    }

    fn cancel_exit(&mut self, reason: Option<&'static str>) {
        self.exit = Exit::Open;
        for app in std::iter::once(&mut self.main).chain(self.peers.values_mut()) {
            app.audio_route.cancel_exit();
        }
        if self.lighting_exit.take().is_some() {
            for app in std::iter::once(&mut self.main).chain(self.peers.values_mut()) {
                if !app.hardware.lighting_disabled {
                    app.worker.resume_lighting_after_release();
                }
            }
        }
        self.foreground(|app| {
            app.closing = false;
            app.finishing_exit = false;
            app.exit_after_io = false;
            app.updates.finalize_install(false);
            if let Some(reason) = reason {
                app.info(reason);
            }
            if let Some(tray) = &app.tray {
                tray.show();
            }
        });
    }

    fn close_after_recovery(&mut self, ctx: &Context, restored: bool) -> bool {
        // A deliberate ordinary exit may be forced. An installer never can.
        if !self.foreground(|app| app.updates.finalize_install(restored)) {
            self.cancel_exit(Some("Could not schedule a restart."));
            return false;
        }
        if !restored {
            for app in std::iter::once(&mut self.main).chain(self.peers.values_mut()) {
                app.worker.abandon_stalled_lighting();
            }
        }
        self.exit = Exit::Complete;
        #[cfg(windows)]
        self.foreground(|app| {
            app.tray.take();
        });
        ctx.send_viewport_cmd(ViewportCommand::Close);
        true
    }

    pub(super) fn finish_exit(&mut self, ctx: &Context) -> bool {
        let done = self.advance_exit(ctx);
        if !done && ctx.input(|i| i.viewport().close_requested()) {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
        }
        done
    }

    fn advance_exit(&mut self, ctx: &Context) -> bool {
        let since = match self.exit {
            Exit::Complete => return true,
            Exit::Unconfirmed => return false,
            Exit::Open => {
                self.main.devices.api.revoke();
                if self.foreground(|app| app.updates.staged.is_some())
                    && let Some(reason) = self.install_blocker()
                {
                    self.cancel_exit(Some(reason));
                    return false;
                }
                // This path only runs for an actual exit. Minimize and hide
                // to tray keep their players. Direct close and restart need
                // the same acknowledgements as Exit from the tray.
                self.lighting_exit =
                    self.start_lighting_release(crate::worker::LightingRelease::All);
                let now = Instant::now();
                self.exit = Exit::Checking(now);
                now
            }
            Exit::Checking(since) => since,
        };
        let mut progress = self.check_editors(|app, progress| app.stop_for_exit(ctx, progress));
        if let Some(transition) = &mut self.lighting_exit {
            progress.observe(transition.poll());
        }
        self.resolve_exit(ctx, progress, since.elapsed())
    }

    fn check_editors(&mut self, mut check: impl FnMut(&mut App, &mut Recovery)) -> Recovery {
        // Editors retain unresolved releases and leases. Recheck them each
        // frame so a worker can still confirm restoration after a local timeout.
        let mut progress = Recovery::default();
        self.primary.run(|| check(&mut self.main, &mut progress));
        for (&unit, app) in &mut self.peers {
            Scope::Device(unit).run(|| check(app, &mut progress));
        }
        // Joined playback workers have no later acknowledgement to wait
        // for. Keep those failures, but recheck live leases on every pass.
        self.release_failed |= progress.playback_failed;
        progress.failed |= self.release_failed;
        progress
    }

    fn lighting_unconfirmed(&self) -> bool {
        self.lighting_exit
            .as_ref()
            .is_some_and(|release| !release.confirmed())
    }

    fn audio_exit_messages(&self) -> impl Iterator<Item = &'static str> {
        std::iter::once(self.main.as_ref())
            .chain(self.peers.values().map(Box::as_ref))
            .flat_map(|app| app.audio_route.exit_messages())
    }

    fn animation_pending(&self) -> bool {
        self.main.game_library_pending()
            || self.peers.values().any(|app| app.game_library_pending())
    }

    fn unconfirmed_reason(&self) -> &'static str {
        if let Some(message) = self.audio_exit_messages().next() {
            message
        } else if self.animation_pending() {
            "Wait for the animation library to finish."
        } else if self.lighting_unconfirmed() {
            "Could not confirm lighting or keyboard restoration."
        } else {
            RECOVERY_MESSAGE
        }
    }

    fn resolve_exit(&mut self, ctx: &Context, progress: Recovery, elapsed: Duration) -> bool {
        if progress.pending && elapsed < RECOVERY_LIMIT {
            ctx.request_repaint_after(Duration::from_millis(30));
        } else if progress.failed || progress.pending {
            if self.foreground(|app| app.updates.staged.is_some()) {
                self.cancel_exit(Some(self.unconfirmed_reason()));
            } else {
                self.exit = Exit::Unconfirmed;
                self.foreground(|app| {
                    if let Some(tray) = &app.tray {
                        tray.show();
                    }
                });
            }
            ctx.request_repaint();
        } else {
            return self.close_after_recovery(ctx, true);
        }
        false
    }

    pub(super) fn exit_dialog(&mut self, ctx: &Context) -> bool {
        match self.exit {
            Exit::Open => return false,
            Exit::Checking(since) if since.elapsed() >= Duration::from_millis(300) => {
                Modal::new(Id::new("restoring-keyboard")).show(ctx, |ui| {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(tr(if self.audio_exit_messages().next().is_some() {
                            "Stopping system audio…"
                        } else if self.animation_pending() {
                            "Wait for the animation library to finish."
                        } else if self.lighting_unconfirmed() {
                            "Stopping lighting…"
                        } else {
                            "Restoring keyboard settings…"
                        }));
                    });
                });
            }
            Exit::Unconfirmed => {
                let decision = Modal::new(Id::new("exit-without-restore")).show(ctx, |ui| {
                    ui.set_width(420.);
                    heading(ui, crate::APP_NAME);
                    ui.label(tr(self.unconfirmed_reason()));
                    // The primary warning above can be accompanied by a
                    // separate failure to save a Windows app's output.
                    for message in self.audio_exit_messages().skip(1) {
                        ui.label(tr(message));
                    }
                    ui.horizontal_wrapped(|ui| {
                        if command(ui, tr("Cancel")).clicked() {
                            Some(false)
                        } else if command(ui, tr("Exit anyway")).clicked() {
                            Some(true)
                        } else {
                            None
                        }
                    })
                    .inner
                });
                if decision.inner == Some(true) {
                    self.close_after_recovery(ctx, false);
                } else if decision.inner == Some(false) || decision.should_close() {
                    self.cancel_exit(None);
                }
            }
            _ => {}
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn editors(ctx: &Context) -> (Window, Unit) {
        let mut window = Window::create(|| App::workspace(ctx));
        let unit = Unit::new(0x02b3, b"second", 1);
        let mut peer = Box::new(App::with_art(ctx, window.main.artwork.clone()));
        peer.devices.current = Some((unit, 2));
        window.peers.insert(unit, peer);
        (window, unit)
    }

    // Script both workers so exit cannot pass just because one happened
    // to finish before the test checked the window.
    fn pending_lighting(window: &mut Window, ctx: &Context) -> Vec<crate::worker::script::Script> {
        let scripts = std::iter::once(&mut window.main)
            .chain(window.peers.values_mut())
            .map(|app| {
                let (worker, script) = crate::worker::Worker::scripted();
                app.worker = worker;
                script
            })
            .collect::<Vec<_>>();
        assert!(!window.finish_exit(ctx));
        assert!(matches!(window.exit, Exit::Checking(_)));
        assert!(window.lighting_unconfirmed());
        scripts
    }

    fn confirm_lighting(window: &mut Window, ctx: &Context) {
        let scripts = pending_lighting(window, ctx);
        for script in scripts {
            assert!(matches!(
                script.acknowledge_lighting(Ok(())),
                crate::worker::LightingRelease::All
            ));
        }
    }

    #[test]
    fn cancelling_deferred_exit_allows_the_editor_to_draw_again() {
        let ctx = Context::default();
        let (mut window, _) = editors(&ctx);
        window.main.finishing_exit = true;
        window.main.closing = true;
        window.main.exit_after_io = true;
        window.cancel_exit(None);
        assert!(!window.main.finishing_exit && !window.main.closing);
        assert!(!window.main.exit_after_io);
    }

    #[cfg(windows)]
    #[test]
    fn an_app_output_save_failing_during_exit_requires_confirmation() {
        let ctx = Context::default();
        let (mut window, _) = editors(&ctx);
        let fail = window.main.audio_route.simulate_pending_app_output();
        window.main.closing = true;
        confirm_lighting(&mut window, &ctx);
        assert!(!window.tick(&ctx));
        assert!(matches!(window.exit, Exit::Checking(_)));
        let warning = "Windows did not confirm the app output. Check Volume Mixer.";
        assert_eq!(window.unconfirmed_reason(), warning);
        fail();
        assert!(!window.tick(&ctx));
        assert!(window.exit == Exit::Unconfirmed);
        assert_eq!(window.unconfirmed_reason(), warning);
        assert!(window.close_after_recovery(&ctx, false));
        assert!(window.exit == Exit::Complete);
    }

    #[test]
    fn recovery_polls_every_editor_in_its_own_scope_and_waits_for_all() {
        let ctx = Context::default();
        let (mut window, unit) = editors(&ctx);
        window.main.tray = Some(crate::tray::Tray::mock(&ctx, true, false));
        window.main.closing = true;
        window.exit = Exit::Checking(Instant::now());
        let mut seen = Vec::new();
        let progress = window.check_editors(|app, progress| {
            let current = crate::catalog::units::selected();
            assert_eq!(current, app.devices.current.map(|(u, _)| u));
            seen.push(current);
            progress.observe(current.is_some().then_some(false));
        });
        assert_eq!(seen, [None, Some(unit)]);
        assert!(progress.failed && progress.pending);
        assert!(!window.resolve_exit(&ctx, progress, Duration::ZERO));
        assert!(matches!(window.exit, Exit::Checking(_)));
        assert!(window.main.tray.is_some());
        let pending = window.check_editors(|_, report| report.observe(None));
        assert!(!window.resolve_exit(&ctx, pending, RECOVERY_LIMIT));
        assert!(window.exit == Exit::Unconfirmed);
        assert!(window.main.tray.is_some());
        // A second native close cannot double as consent to abandon recovery.
        let mut raw = RawInput::default();
        raw.viewports
            .get_mut(&ViewportId::ROOT)
            .unwrap()
            .events
            .push(ViewportEvent::Close);
        let out = ctx.run_logic(&raw, |ctx| assert!(!window.tick(ctx)));
        assert!(out.viewport_commands[&ViewportId::ROOT].contains(&ViewportCommand::CancelClose));
        window.cancel_exit(None);
        assert!(!window.main.closing && window.exit == Exit::Open);
        window.main.closing = true;
        confirm_lighting(&mut window, &ctx);
        let out = ctx.run_logic(&RawInput::default(), |ctx| assert!(window.tick(ctx)));
        assert!(out.viewport_commands[&ViewportId::ROOT].contains(&ViewportCommand::Close));
        #[cfg(windows)]
        assert!(window.main.tray.is_none());
    }

    #[test]
    fn a_pending_editor_cannot_mask_a_failed_release_in_another_editor() {
        for secondary in [false, true] {
            let ctx = Context::default();
            let (mut window, unit) = editors(&ctx);
            if secondary {
                assert!(window.focus_workspace(Some(unit)));
            }
            let dir = tempfile::tempdir().unwrap();
            let (send, receive) = std::sync::mpsc::channel();
            window.foreground(|app| {
                app.updates.install = Some(send);
                app.updates.staged = Some(crate::update::test_staged(&dir));
                app.closing = true;
            });
            window.exit = Exit::Checking(Instant::now());
            let progress = window.check_editors(|app, progress| {
                if app.closing {
                    // This editor's worker will be ready on the next frame.
                    progress.observe(None);
                } else {
                    // A consumed handle leaves only the owner's release error.
                    // A transient notice must not be needed to preserve it.
                    app.simulate_failed_key_release();
                    app.desk.message = None;
                }
                app.stop_for_exit(&ctx, progress);
            });
            assert!(progress.pending && progress.failed);
            assert!(!window.resolve_exit(&ctx, progress, Duration::ZERO));
            assert!(matches!(window.exit, Exit::Checking(_)));
            assert!(window.foreground(|app| app.updates.staged.is_some()));
            assert!(receive.try_recv().is_err());

            // The next frame uses the real cleanup checks for both editors.
            assert!(!window.tick(&ctx));
            assert!(window.exit == Exit::Open);
            window.foreground(|app| {
                assert_eq!(app.desk.message.as_deref(), Some(RECOVERY_MESSAGE));
                assert!(!app.closing && app.updates.staged.is_none());
                app.closing = true;
            });
            // An ordinary retry still needs explicit consent. Even forcing
            // that exit must not revive the abandoned installer.
            confirm_lighting(&mut window, &ctx);
            assert!(!window.tick(&ctx));
            assert!(window.exit == Exit::Unconfirmed);
            assert!(window.close_after_recovery(&ctx, false));
            assert!(receive.try_recv().is_err());
            assert_eq!(std::fs::read(dir.path().join("app")).unwrap(), b"old");
        }
    }

    #[test]
    fn an_unconfirmed_shortcut_release_outlives_the_staged_install_and_pending_peer() {
        let ctx = Context::default();
        let (mut window, _) = editors(&ctx);
        let dir = tempfile::tempdir().unwrap();
        let (send, receive) = std::sync::mpsc::channel();
        window.main.updates.install = Some(send);
        window.main.updates.staged = Some(crate::update::test_staged(&dir));
        window.main.shortcuts.playback_failed("Failed release");
        window.main.finish_exit(&ctx);
        assert!(window.main.closing);
        window.exit = Exit::Checking(Instant::now());
        let progress = window.check_editors(|app, progress| {
            app.stop_for_exit(&ctx, progress);
            if app.devices.current.is_some() {
                progress.observe(None);
            }
        });
        assert!(progress.pending && progress.failed);
        assert!(!window.resolve_exit(&ctx, progress, Duration::ZERO));
        assert!(window.main.updates.staged.is_some());
        assert!(receive.try_recv().is_err());

        // The foreground handle was already joined on the first pass.
        // Reporting its error elsewhere does not verify a release.
        assert!(window.main.halt_on_failure());
        window.main.desk.message = None;
        assert!(!window.tick(&ctx));
        assert!(window.exit == Exit::Open);
        assert!(!window.main.closing && window.main.updates.staged.is_none());
        assert_eq!(window.main.desk.message.as_deref(), Some(RECOVERY_MESSAGE));
        window.main.finish_exit(&ctx);
        confirm_lighting(&mut window, &ctx);
        assert!(!window.tick(&ctx));
        assert!(window.exit == Exit::Unconfirmed);
        assert!(window.close_after_recovery(&ctx, false));
        assert!(receive.try_recv().is_err());
        assert_eq!(std::fs::read(dir.path().join("app")).unwrap(), b"old");
    }

    #[test]
    fn removing_an_editor_keeps_only_real_release_failures_for_exit() {
        for failure in ["none", "keys", "shortcut"] {
            let ctx = Context::default();
            let (mut window, unit) = editors(&ctx);
            let peer = window.peers.get_mut(&unit).unwrap();
            match failure {
                "keys" => peer.simulate_failed_key_release(),
                "shortcut" => peer.shortcuts.playback_failed("Failed release"),
                _ => peer.info("Unrelated notice"),
            }
            window.synchronize(&ctx, true);
            assert!(window.peers.is_empty());
            assert!(window.check_taps.is_empty());
            window.synchronize(&ctx, true);
            let dir = tempfile::tempdir().unwrap();
            let (send, receive) = std::sync::mpsc::channel();
            window.main.updates.install = Some(send);
            window.main.updates.staged = Some(crate::update::test_staged(&dir));
            window
                .main
                .info("Ordinary information must not prevent restart.");
            window.main.closing = true;
            confirm_lighting(&mut window, &ctx);
            let clean = failure == "none";
            assert_eq!(window.tick(&ctx), clean, "{failure}");
            assert_eq!(receive.try_recv().is_ok(), clean);
            if !clean {
                assert!(window.exit == Exit::Open);
                assert!(window.main.updates.staged.is_none());
                window.main.closing = true;
                confirm_lighting(&mut window, &ctx);
                assert!(!window.tick(&ctx));
                assert!(window.exit == Exit::Unconfirmed);
                assert!(window.close_after_recovery(&ctx, false));
                assert!(receive.try_recv().is_err());
            }
        }
    }

    #[test]
    fn a_late_confirmation_can_clear_a_local_timeout_while_another_editor_finishes() {
        let ctx = Context::default();
        let (mut window, _) = editors(&ctx);
        window.main.closing = true;
        let elapsed = Duration::from_secs(8);
        window.exit = Exit::Checking(Instant::now());
        // Native recovery can time out before the window's overall deadline.
        // Both owners can still receive a verified completion while waiting.
        let progress = window.check_editors(|app, progress| {
            progress.observe(app.closing.then_some(false));
        });
        assert!(progress.failed && progress.pending);
        assert!(!window.resolve_exit(&ctx, progress, elapsed));
        assert!(matches!(window.exit, Exit::Checking(_)));
        assert!(window.tick(&ctx));
        assert!(window.exit == Exit::Complete);
    }

    #[test]
    fn a_staged_update_is_dropped_if_another_editor_is_dirty_or_restore_is_uncertain() {
        use std::sync::mpsc;
        for secondary in [false, true] {
            let ctx = Context::default();
            let (mut window, unit) = editors(&ctx);
            if secondary {
                assert!(window.focus_workspace(Some(unit)));
            }
            let dir = tempfile::tempdir().unwrap();
            let (send, receive) = mpsc::channel();
            window.foreground(|app| {
                app.updates.install = Some(send);
                app.updates.staged = Some(crate::update::test_staged(&dir));
                app.closing = true;
            });
            let hidden = if secondary {
                &mut window.main
            } else {
                window.peers.get_mut(&unit).unwrap()
            };
            hidden.seq.steps.push(Step::Delay(100));
            assert!(!window.finish_exit(&ctx));
            assert!(receive.try_recv().is_err());
            assert!(window.exit == Exit::Open);
            let hidden = if secondary {
                &mut window.main
            } else {
                window.peers.get_mut(&unit).unwrap()
            };
            assert!(hidden.dirty());
            hidden.seq.steps.clear();
            window.foreground(|app| {
                assert!(!app.closing && app.updates.staged.is_none());
                app.updates.staged = Some(crate::update::test_staged(&dir));
                app.closing = true;
            });
            window.exit = Exit::Checking(Instant::now());
            let progress = window.check_editors(|app, p| p.observe(Some(app.closing)));
            assert!(!window.resolve_exit(&ctx, progress, Duration::ZERO));
            assert!(window.exit == Exit::Open);
            window.foreground(|app| {
                assert_eq!(app.desk.message.as_deref(), Some(RECOVERY_MESSAGE));
                assert!(!app.closing && app.updates.staged.is_none());
                app.closing = true;
            });
            confirm_lighting(&mut window, &ctx);
            assert!(window.finish_exit(&ctx));
            assert!(receive.try_recv().is_err());
            assert_eq!(std::fs::read(dir.path().join("app")).unwrap(), b"old");
        }
    }

    #[test]
    fn a_failed_lighting_release_cancels_an_update_or_asks_before_direct_exit() {
        for staged in [false, true] {
            let ctx = Context::default();
            let (mut window, _) = editors(&ctx);
            let dir = tempfile::tempdir().unwrap();
            let (send, receive) = std::sync::mpsc::channel();
            if staged {
                window.main.updates.install = Some(send);
                window.main.updates.staged = Some(crate::update::test_staged(&dir));
            }
            window.main.closing = true;
            let scripts = pending_lighting(&mut window, &ctx);
            scripts[0].acknowledge_lighting(Ok(()));
            scripts[1].acknowledge_lighting(Err("disconnected".into()));
            assert!(!window.tick(&ctx));
            assert!(receive.try_recv().is_err());
            assert!(window.main.updates.staged.is_none());
            if staged {
                assert!(window.exit == Exit::Open);
                assert!(!window.main.closing);
            } else {
                assert!(window.exit == Exit::Unconfirmed);
            }
        }
    }

    #[test]
    fn a_verified_exit_schedules_the_installer_exactly_once() {
        let ctx = Context::default();
        let (mut window, _) = editors(&ctx);
        let dir = tempfile::tempdir().unwrap();
        let (send, receive) = std::sync::mpsc::channel();
        window.main.updates.install = Some(send);
        window.main.updates.staged = Some(crate::update::test_staged(&dir));
        window.main.closing = true;
        let scripts = pending_lighting(&mut window, &ctx);
        scripts[0].acknowledge_lighting(Ok(()));
        assert!(!window.tick(&ctx));
        assert!(receive.try_recv().is_err());
        scripts[1].acknowledge_lighting(Ok(()));
        assert!(window.tick(&ctx));
        assert!(receive.try_recv().is_ok());
        assert!(window.tick(&ctx));
        assert!(receive.try_recv().is_err());
        assert_eq!(std::fs::read(dir.path().join("app")).unwrap(), b"old");
    }
}
