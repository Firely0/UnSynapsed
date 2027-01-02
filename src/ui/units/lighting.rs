//! Keep the editor frozen until the owning worker acknowledges explicit
//! lighting release. Preferences are committed only after the barrier.
use super::*;
use crate::worker::LightingRelease;
use std::{
    sync::mpsc::{Receiver, TryRecvError},
    time::Instant,
};

pub(super) struct LightingTransition {
    action: LightingRelease,
    tickets: Vec<Receiver<Result<(), String>>>,
    errors: Vec<String>,
    deadline: Instant,
}

impl LightingTransition {
    pub(super) fn confirmed(&self) -> bool {
        self.tickets.is_empty() && self.errors.is_empty()
    }

    pub(super) fn poll(&mut self) -> Option<bool> {
        let errors = &mut self.errors;
        self.tickets.retain(|ticket| match ticket.try_recv() {
            Ok(Ok(())) => false,
            Ok(Err(e)) => {
                errors.push(e);
                false
            }
            Err(TryRecvError::Disconnected) => {
                errors.push("Device worker stopped".into());
                false
            }
            Err(TryRecvError::Empty) => true,
        });
        // The same deadline travels to the worker. A disconnected receiver
        // cannot pin the whole editor, or start a queued reset after timeout.
        if !self.tickets.is_empty() && Instant::now() >= self.deadline {
            self.tickets.clear();
            self.errors.push("Timeout".to_owned());
        }
        self.tickets.is_empty().then_some(self.errors.is_empty())
    }
}

impl App {
    // Prune queued resumes before consuming any delayed scene replies.
    // The saved startup grants and profile preferences are not changed.
    fn prepare_lighting_release(&mut self, unit: Option<Unit>, endpoint: Option<u16>) {
        if let Some(unit) = unit {
            if let Some(pid) = endpoint {
                self.studio.relinquish_endpoint(pid, unit);
                self.devices.reset_lighting.insert((pid, unit));
            } else {
                self.studio.relinquish(&[unit.folder()].into());
            }
            let hardware = &self.hardware;
            let dedicated = route(self.pid).pid;
            self.studio.startup.retain(|target, expected| {
                if expected.is_some_and(|(pid, u)| u == unit && endpoint.is_none_or(|p| p == pid)) {
                    return false;
                }
                let pid = match *target {
                    crate::studio::Output::Product(model) => hardware.profile_connection(model),
                    _ => Some(dedicated),
                };
                pid.is_none_or(|pid| {
                    hardware.arrival(pid) != Some(unit) || endpoint.is_some_and(|p| p != pid)
                })
            });
            if self.hardware.arrival(dedicated) == Some(unit)
                && endpoint.is_none_or(|p| p == dedicated)
            {
                self.writes.cancel_lighting();
            }
        } else {
            self.writes.cancel_lighting();
            self.studio = Default::default();
        }
    }
}

impl Window {
    fn lighting_owner(&mut self, unit: Unit) -> Option<&mut App> {
        if let Some(app) = self.peers.get_mut(&unit) {
            return Some(app.as_mut());
        }
        self.main
            .hardware
            .arrivals
            .values()
            .any(|&u| u == unit)
            .then_some(self.main.as_mut())
    }

    pub(super) fn start_lighting_release(
        &mut self,
        action: LightingRelease,
    ) -> Option<LightingTransition> {
        let unit = match &action {
            LightingRelease::All => None,
            LightingRelease::Device(unit) | LightingRelease::Reset(_, unit) => Some(*unit),
        };
        let deadline = Instant::now() + exit::RECOVERY_LIMIT;
        let mut tickets = Vec::new();
        if let Some(unit) = unit {
            let Some(owner) = self.lighting_owner(unit) else {
                self.foreground(|app| app.info("The device reconnected. Read the settings again."));
                return None;
            };
            let endpoint = match &action {
                LightingRelease::Reset(pid, _) => Some(*pid),
                _ => None,
            };
            owner.prepare_lighting_release(Some(unit), endpoint);
            tickets.push(owner.worker.release_lighting(action.clone(), deadline));
        } else {
            self.chroma.set(false);
            for app in std::iter::once(&mut self.main).chain(self.peers.values_mut()) {
                app.prepare_lighting_release(None, None);
                tickets.push(app.worker.release_lighting(action.clone(), deadline));
            }
        }
        Some(LightingTransition {
            action,
            tickets,
            deadline,
            errors: Vec::new(),
        })
    }

    pub(super) fn begin_device_release(&mut self, unit: Unit) {
        if self.lighting_transition.is_some() || unit.bluetooth {
            return;
        }
        self.lighting_transition = self.start_lighting_release(LightingRelease::Device(unit));
    }

    pub(super) fn begin_global_release(&mut self) {
        if self.lighting_transition.is_none() {
            self.lighting_transition = self.start_lighting_release(LightingRelease::All);
        }
    }

    fn reset_target(&mut self, row: u16, unit: Unit) -> Option<crate::ui::control_target::Target> {
        if unit.bluetooth || !self.main.inventory_available() {
            return None;
        }
        let owner = self.lighting_owner(unit)?;
        let pid = owner
            .hardware
            .dock_route(row)
            .map_or(row, |route| route.pid);
        if !owner.scene_ready()
            || owner.exit_after_io
            || !owner.local_endpoints().any(|id| id == pid)
            || owner.hardware.arrival(pid) != Some(unit)
            || !crate::catalog::PRODUCTS.contains_key(&pid)
            || !crate::catalog::scenes::reset_candidate(pid)
        {
            return None;
        }
        Some(owner.control_target(pid))
    }

    pub(super) fn confirm_reset(&mut self, row: u16, unit: Unit) {
        if let Some(target) = self.reset_target(row, unit) {
            self.lighting_confirmation = Some((row, unit, target));
        } else {
            self.foreground(|app| app.info("The device reconnected. Read the settings again."));
        }
    }

    fn begin_reset(&mut self, row: u16, unit: Unit, target: crate::ui::control_target::Target) {
        if self.lighting_transition.is_some() {
            return;
        }
        if self.reset_target(row, unit).as_ref() != Some(&target) {
            self.foreground(|app| app.info("The device or profile changed. Read controls again."));
            return;
        }
        self.lighting_transition =
            self.start_lighting_release(LightingRelease::Reset(target.pid, unit));
    }

    pub(super) fn poll_lighting_transition(&mut self, ctx: &Context) -> bool {
        let Some(mut transition) = self.lighting_transition.take() else {
            return false;
        };
        // Process all worker replies, but no auto-play, profile activation,
        // reconnect restore or new user writes while the barrier is pending.
        self.primary.run(|| self.main.replies());
        for (&unit, app) in &mut self.peers {
            Scope::Device(unit).run(|| app.replies());
        }
        if transition.poll().is_none() {
            self.lighting_transition = Some(transition);
            ctx.request_repaint_after(Duration::from_millis(30));
        } else {
            // Fail closed if restoration failed: do not re-arm a potentially
            // orphaned stream. Show an error instead of claiming success.
            match transition.action {
                LightingRelease::All => self.change_lighting(LightingPreference::Management, false),
                LightingRelease::Device(unit) => {
                    let mut disabled = self.main.hardware.lighting_excluded.clone();
                    disabled.insert(unit.folder());
                    self.persist_device_lighting(disabled, false)
                }
                LightingRelease::Reset(pid, unit) => {
                    if let Some(app) = self.lighting_owner(unit) {
                        app.prepare_lighting_release(Some(unit), Some(pid));
                        app.studio.refresh_panel(pid);
                        app.hardware.forget_reading(pid);
                        if app.hardware.selected == Some(pid) {
                            app.hardware
                                .readings
                                .retain(|(c, _, _)| !c.device_lighting());
                        }
                        app.hardware.queue_read(pid);
                    }
                }
            }
            if !transition.errors.is_empty() {
                self.foreground(|app| {
                    app.info(format!(
                        "Could not confirm lighting restoration.\n\n{}",
                        transition.errors.join("\n")
                    ))
                });
            }
            ctx.request_repaint();
        }
        if ctx.input(|i| i.viewport().close_requested()) {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
        }
        true
    }

    pub(super) fn lighting_dialog(&mut self, ctx: &Context) -> bool {
        if self.lighting_transition.is_some() {
            Modal::new(Id::new("lighting-release")).show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(tr("Stopping lighting…"));
                });
            });
            return true;
        }
        if self.lighting_confirmation.is_some() {
            let dialog = Modal::new(Id::new("reset-lighting")).show(ctx, |ui| {
                ui.set_width(420.);
                heading(ui, tr("Reset Lighting"));
                ui.label(tr("Stop other RGB applications first. Reset only the selected device to supported native Static lighting. Saved settings are kept."));
                ui.horizontal_wrapped(|ui| {
                    if command(ui, tr("Cancel")).clicked() { Some(false) }
                    else if command(ui, tr("Reset Lighting")).clicked() { Some(true) }
                    else { None }
                }).inner
            });
            if let Some(confirmed) = dialog.inner {
                if let Some((row, unit, target)) = self.lighting_confirmation.take()
                    && confirmed
                {
                    self.begin_reset(row, unit, target);
                }
                ctx.request_repaint();
            } else if dialog.should_close() {
                self.lighting_confirmation = None;
            }
            return true;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reset_confirmation_cannot_follow_a_changed_profile() {
        let ctx = Context::default();
        let mut window = Window::create(|| App::workspace(&ctx));
        let product = crate::catalog::PRODUCTS
            .values()
            .find(|p| crate::catalog::scenes::reset_candidate(p.pid))
            .unwrap();
        let unit = Unit::new(product.pid, b"lighting", 1);
        window.main.hardware.connected.push(unit.pid);
        window.main.hardware.arrivals.insert(unit.pid, unit);
        window.confirm_reset(unit.pid, unit);
        let (row, arrival, target) = window.lighting_confirmation.take().unwrap();
        let profiles = window
            .main
            .library
            .products
            .entry(product.model)
            .or_default();
        profiles.selected.push_str("-changed");
        window.begin_reset(row, arrival, target);
        assert!(window.lighting_transition.is_none());
    }

    #[test]
    fn release_waits_for_every_worker_and_keeps_a_failed_result() {
        let (a, ar) = std::sync::mpsc::channel();
        let (b, br) = std::sync::mpsc::channel();
        let mut transition = LightingTransition {
            action: LightingRelease::All,
            deadline: Instant::now() + exit::RECOVERY_LIMIT,
            tickets: vec![ar, br],
            errors: Vec::new(),
        };
        assert_eq!(transition.poll(), None);
        a.send(Err("Unconfirmed restoration".into())).unwrap();
        assert_eq!(transition.poll(), None);
        b.send(Ok(())).unwrap();
        assert_eq!(transition.poll(), Some(false));
        assert_eq!(transition.poll(), Some(false));
    }

    #[test]
    fn native_close_without_a_tray_stops_mic_even_when_a_release_blocks_exit() {
        use crate::catalog::levels::{Flow::Capture, surround::Session};
        let ctx = Context::default();
        let mut window = Window::create(|| App::workspace(&ctx));
        window
            .main
            .app_audio
            .insert(Capture, Session::simulated_app_mic(0x555).into());
        window.main.app_audio.get_mut(&Capture).unwrap().keep_mic = true;
        let mut input = RawInput::default();
        input
            .viewports
            .get_mut(&ViewportId::ROOT)
            .unwrap()
            .events
            .push(ViewportEvent::Close);
        let (_ack, ticket) = std::sync::mpsc::channel();
        window.lighting_transition = Some(LightingTransition {
            action: LightingRelease::All,
            tickets: vec![ticket],
            deadline: Instant::now() + exit::RECOVERY_LIMIT,
            errors: Vec::new(),
        });
        let output = ctx.run_logic(&input, |ctx| assert!(!window.tick(ctx)));
        assert!(window.lighting_transition.is_some());
        assert!(
            output.viewport_commands[&ViewportId::ROOT].contains(&ViewportCommand::CancelClose)
        );
        assert!(!window.main.app_audio[&Capture].opened());
    }

    #[test]
    fn a_stale_stop_app_mic_spares_a_new_mixer_but_queued_quit_stops_it_immediately() {
        use crate::catalog::levels::{
            Flow::Capture,
            surround::{Session, broadcast},
        };
        use crate::tray::Tray;
        for quit in [false, true] {
            let ctx = Context::default();
            let mut window = Window::create(|| App::workspace(&ctx));
            let app = &mut window.main;
            app.app_audio
                .insert(Capture, Session::simulated_app_mic(0x555).into());
            let stale = app.tray_items().remove(0);
            app.app_audio.clear();
            app.mixer.session = Some(broadcast::Session::simulated_stream_mic());
            let tray = Tray::mock(&ctx, true, quit);
            tray.mock_choose(stale);
            app.tray = Some(tray);
            let (_ack, ticket) = std::sync::mpsc::channel();
            window.lighting_transition = Some(LightingTransition {
                action: LightingRelease::All,
                tickets: vec![ticket],
                deadline: Instant::now() + exit::RECOVERY_LIMIT,
                errors: Vec::new(),
            });
            let _ = ctx.run_logic(&RawInput::default(), |ctx| assert!(!window.tick(ctx)));
            assert!(window.lighting_transition.is_some());
            assert_eq!(window.main.mixer.session.as_ref().unwrap().started(), !quit);
            let tray = window.main.tray.as_ref().unwrap();
            assert_eq!(tray.take_exit(), quit);
            assert!(tray.capture_request().is_none());
        }
    }

    #[test]
    fn stop_mic_survives_newer_navigation_and_quit_survives_a_release_barrier() {
        use crate::catalog::levels::{Flow::Capture, surround::Session};
        use crate::tray::{Action, Tray};
        for quit in [false, true] {
            let ctx = Context::default();
            let mut window = Window::create(|| App::workspace(&ctx));
            let peer = Unit::new(0x555, b"audio", 1);
            window.peers.insert(peer, Box::new(App::workspace(&ctx)));
            for app in [&mut window.main, window.peers.get_mut(&peer).unwrap()] {
                app.app_audio
                    .insert(Capture, Session::simulated_app_mic(0x555).into());
                app.app_audio.get_mut(&Capture).unwrap().keep_mic = true;
                assert!(app.app_audio[&Capture].opened());
            }
            let tray = Tray::mock(&ctx, true, quit);
            let mut input = RawInput::default();
            if quit {
                #[cfg(windows)]
                tray.mock_posted_exit();
                input
                    .viewports
                    .get_mut(&ViewportId::ROOT)
                    .unwrap()
                    .events
                    .push(ViewportEvent::Close);
            } else {
                let mut item = window.main.tray_items().remove(0);
                assert_eq!(item.action, Action::StopAppMic);
                tray.mock_choose(item.clone());
                item.action = Action::Open;
                tray.mock_choose(item);
            }
            window.main.tray = Some(tray);
            let (_ack, ticket) = std::sync::mpsc::channel();
            window.lighting_transition = Some(LightingTransition {
                action: LightingRelease::All,
                tickets: vec![ticket],
                deadline: Instant::now() + exit::RECOVERY_LIMIT,
                errors: Vec::new(),
            });
            let output = ctx.run_logic(&input, |ctx| assert!(!window.tick(ctx)));
            assert!(window.lighting_transition.is_some());
            assert!(!window.main.app_audio[&Capture].opened());
            assert!(!window.peers[&peer].app_audio[&Capture].opened());
            let tray = window.main.tray.as_ref().unwrap();
            if quit {
                assert!(
                    output.viewport_commands[&ViewportId::ROOT]
                        .contains(&ViewportCommand::CancelClose)
                );
                let _ = ctx.run_logic(&RawInput::default(), |_| assert!(tray.take_exit()));
            } else {
                assert_eq!(tray.take_item().unwrap().action, Action::Open);
            }
            assert!(tray.capture_request().is_none());
        }
    }

    #[test]
    fn release_timeout_unfreezes_the_editor_and_ignores_a_late_confirmation() {
        let ctx = Context::default();
        let mut window = Window::create(|| App::workspace(&ctx));
        let unit = Unit::new(0x0f1f, b"controller", 1);
        window.main.hardware.arrivals.insert(unit.pid, unit);
        let (ack, ticket) = std::sync::mpsc::channel();
        window.lighting_transition = Some(LightingTransition {
            action: LightingRelease::Reset(unit.pid, unit),
            tickets: vec![ticket],
            deadline: Instant::now(),
            errors: Vec::new(),
        });
        assert!(window.poll_lighting_transition(&ctx));
        assert!(!window.poll_lighting_transition(&ctx));
        assert!(
            window
                .main
                .devices
                .reset_lighting
                .contains(&(unit.pid, unit))
        );
        assert!(
            window
                .main
                .desk
                .message
                .as_deref()
                .unwrap()
                .contains("Timeout")
        );
        assert!(ack.send(Ok(())).is_err());
    }

    #[test]
    fn exit_vetoes_native_close_until_lighting_is_acknowledged() {
        let ctx = Context::default();
        let mut window = Window::create(|| App::workspace(&ctx));
        let (ack, ticket) = std::sync::mpsc::channel();
        window.main.closing = true;
        window.exit = Exit::Checking(std::time::Instant::now());
        window.lighting_exit = Some(LightingTransition {
            action: LightingRelease::All,
            deadline: Instant::now() + exit::RECOVERY_LIMIT,
            tickets: vec![ticket],
            errors: Vec::new(),
        });
        let mut close = RawInput::default();
        close
            .viewports
            .get_mut(&ViewportId::ROOT)
            .unwrap()
            .events
            .push(ViewportEvent::Close);
        let pending = ctx.run_logic(&close, |ctx| assert!(!window.tick(ctx)));
        assert_eq!(
            pending.viewport_commands[&ViewportId::ROOT],
            [ViewportCommand::CancelClose]
        );
        ack.send(Ok(())).unwrap();
        let done = ctx.run_logic(&RawInput::default(), |ctx| assert!(window.tick(ctx)));
        assert_eq!(
            done.viewport_commands[&ViewportId::ROOT],
            [ViewportCommand::Close]
        );
    }

    #[test]
    fn release_does_not_treat_a_disconnected_worker_as_success() {
        let (a, ar) = std::sync::mpsc::channel();
        drop(a);
        let mut transition = LightingTransition {
            action: LightingRelease::All,
            deadline: Instant::now() + exit::RECOVERY_LIMIT,
            tickets: vec![ar],
            errors: Vec::new(),
        };
        assert_eq!(transition.poll(), Some(false));
    }
}
