//! Keep an ordinary window close separate from a deliberate app exit.
use super::*;
use crate::tray::HideReason;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Startup {
    Normal,
    AwaitFrame,
    ToTray(Option<std::time::Instant>),
    Drawing(u64),
}

impl Startup {
    fn advance(&mut self, frame: u64) -> bool {
        match *self {
            Self::AwaitFrame => *self = Self::Drawing(frame),
            Self::Drawing(first) if first != frame => {
                *self = Self::Normal;
                return true;
            }
            _ => {}
        }
        false
    }
}

/// How far inside the window its edges can be dragged.
pub(super) const RESIZE_EDGE: f32 = 6.;
const RESIZE_CORNER: f32 = 12.;

/// The edges end where the corners begin.
fn resize_zones(r: Rect) -> [(Rect, ResizeDirection, CursorIcon); 8] {
    use CursorIcon::{ResizeHorizontal, ResizeNeSw, ResizeNwSe, ResizeVertical};
    use ResizeDirection::*;
    let corner =
        |at: Pos2| Rect::from_center_size(at, Vec2::splat(RESIZE_CORNER * 2.)).intersect(r);
    let across = r.shrink2(vec2(RESIZE_CORNER, 0.));
    let down = r.shrink2(vec2(0., RESIZE_CORNER));
    let (top, bottom) = (r.top() + RESIZE_EDGE, r.bottom() - RESIZE_EDGE);
    let (left, right) = (r.left() + RESIZE_EDGE, r.right() - RESIZE_EDGE);
    [
        (across.with_max_y(top), North, ResizeVertical),
        (across.with_min_y(bottom), South, ResizeVertical),
        (down.with_max_x(left), West, ResizeHorizontal),
        (down.with_min_x(right), East, ResizeHorizontal),
        (corner(r.left_top()), NorthWest, ResizeNwSe),
        (corner(r.right_top()), NorthEast, ResizeNeSw),
        (corner(r.left_bottom()), SouthWest, ResizeNeSw),
        (corner(r.right_bottom()), SouthEast, ResizeNwSe),
    ]
}

/// The window has no system frame, so its own edges start the system's resize.
/// They sit above every page, panel and dialog.
pub(super) fn resize_edges(ctx: &Context, r: Rect) {
    if ctx.input(|i| i.viewport().maximized.unwrap_or(false)) {
        return;
    }
    for (i, (zone, direction, cursor)) in resize_zones(r).into_iter().enumerate() {
        let handle = Area::new(Id::new(("resize", i)))
            .order(Order::Tooltip)
            .fixed_pos(zone.min)
            .constrain(false)
            .sense(Sense::hover())
            .show(ctx, |ui| {
                // Not `Sense::drag`: the keyboard must not stop here.
                ui.allocate_exact_size(zone.size(), Sense::DRAG).1
            })
            .inner
            .on_hover_cursor(cursor);
        if handle.drag_started_by(PointerButton::Primary) {
            ctx.send_viewport_cmd(ViewportCommand::BeginResize(direction));
        }
    }
}

impl App {
    // A layout pass may be discarded. Wait for eframe to return on a
    // different frame before allowing the supervisor to remove the backup.
    pub(super) fn confirm_restart(&mut self, ctx: &Context) {
        if !matches!(self.startup, Startup::AwaitFrame | Startup::Drawing(_))
            || self.closing
            || ctx.input(|i| i.viewport().close_requested())
        {
            return;
        }
        if !self.startup.advance(ctx.cumulative_frame_nr()) {
            ctx.request_repaint();
        } else if crate::update::ready().is_err() {
            self.finish_exit(ctx);
        }
    }

    /// Desktop hosts may register asynchronously. Give the tray a brief
    /// opportunity to appear, and never hide a window the user has started using.
    pub(super) fn try_start_in_tray(&mut self, ctx: &Context) {
        let Startup::ToTray(since) = self.startup else {
            return;
        };
        self.startup = Startup::Normal;
        if self.modal_input_blocked()
            || self.load_error.is_some()
            || self.tray.is_none()
            || !self.notice.is_empty()
            || crate::tray::show_requested(ctx)
            || ctx.input(|i| {
                i.viewport().close_requested()
                    || i.events.iter().any(|e| {
                        matches!(
                            e,
                            Event::PointerButton { pressed: true, .. }
                                | Event::Key { pressed: true, .. }
                                | Event::MouseWheel { .. }
                        )
                    })
            })
        {
            return;
        }
        let start = since.unwrap_or_else(std::time::Instant::now);
        if start.elapsed() >= Duration::from_secs(2) {
            return;
        }
        if since.is_none() || !self.hide_to_tray(HideReason::Startup) {
            self.startup = Startup::ToTray(Some(start));
            ctx.request_repaint_after(Duration::from_millis(60));
        }
    }

    pub(super) fn close_app_mic(&self, to_tray: bool) {
        if let Some(s) = self.app_audio.get(&crate::catalog::levels::Flow::Capture)
            && !(to_tray && s.keep_mic && s.opened())
        {
            s.stop();
        }
    }

    // Revoke input consent before a pending write or a failed backup can
    // defer or cancel Quit. A queued lighting scene or mixer surface may
    // reach its worker before another window focus update.
    pub(super) fn close_live_inputs(&mut self, to_tray: bool) {
        self.clear_button_playback();
        self.close_app_mic(to_tray);
        self.product.stop_mic_check();
        self.mixer.stop_live_desk();
        self.mixer.stop_taps();
        if let Some(s) = &self.mixer.session {
            s.stop();
        }
        if let Some(s) = &self.surround
            && s.mode.captures_mic()
        {
            s.stop();
        }
    }

    fn end_capture(&mut self, to_tray: bool) {
        self.stop_animation_preview();
        self.stop_meter();
        self.stop_bridge();
        self.mixer.close_desk();
        self.close_live_inputs(to_tray);
        self.freyja.stop();
        self.product.stop_previews();
        self.studio.stop_ambient_preview();
        self.product.oled.leave();
        self.editor.game_take = None;
        if let Some(mut recorder) = self.recorder.take() {
            recorder.stop(&mut self.seq.steps);
            self.finish_recording();
        }
    }

    fn hide_to_tray(&mut self, reason: HideReason) -> bool {
        if self.tray.as_ref().is_some_and(|tray| tray.hide(reason)) {
            self.updates.hiding_window();
            self.end_capture(true);
            self.switching.last_menu = None;
            return true;
        }
        false
    }

    /// A tray object can outlive its desktop host or have an exit queued.
    /// Keep the accessible name in sync without attempting to hide anything.
    pub(super) fn window_button(
        &mut self,
        response: Response,
        index: usize,
        maximized: bool,
    ) -> Response {
        let hides = self.tray.as_ref().is_some_and(crate::tray::Tray::can_hide);
        let label = match index {
            0 => tr("Minimize window"),
            1 if maximized => tr("Restore window"),
            1 => tr("Maximize window"),
            _ if hides && cfg!(target_os = "macos") => tr("Hide window"),
            _ if hides => tr("Hide to tray"),
            _ => tr("Quit UnSynapsed"),
        };
        response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, response.enabled(), label));
        if index == 2 && hides {
            response.context_menu(|ui| {
                if ui.button(tr("Quit UnSynapsed")).clicked() {
                    ui.close();
                    self.advance_exit(ui.ctx(), true);
                }
            });
        }
        response.on_hover_text(label)
    }

    pub(super) fn quit_button(&mut self, ui: &mut Ui) {
        if command(ui, tr("Quit UnSynapsed")).clicked() {
            self.advance_exit(ui.ctx(), true);
        }
    }

    // Custom X on the title bar.
    pub(super) fn close_window(&mut self, ctx: &Context) {
        // Queued edits are committed by the visible editor. Wait for it to
        // drain the queue before giving up the native surface.
        if self.edits_pending() {
            self.close_live_inputs(self.tray.as_ref().is_some_and(crate::tray::Tray::can_hide));
            self.close_after_edits = true;
            ctx.request_repaint();
            return;
        }
        if !self.hide_to_tray(HideReason::Close) {
            self.request_exit(ctx);
        }
    }

    // Also runs for a platform close request such as Alt+F4.
    pub(super) fn guard_window_close(&mut self, ctx: &Context) {
        if self.closing || !ctx.input(|i| i.viewport().close_requested()) {
            return;
        }
        // A native Wayland close releases the surface. The tray keeps this
        // editor alive across the return from eframe, even for a dirty draft.
        #[cfg(target_os = "linux")]
        if crate::tray::releasing_window(ctx) {
            return;
        }
        if self.edits_pending() {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            self.close_window(ctx);
        } else if self.hide_to_tray(HideReason::Close) {
            #[cfg(target_os = "linux")]
            if crate::tray::releasing_window(ctx) {
                return;
            }
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
        } else {
            // The absence of a foreground draft says nothing about other
            // physical keyboards. Let the window check them before closing.
            self.request_exit(ctx);
            if !self.closing {
                ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            }
        }
    }

    pub(super) fn poll_tray(&mut self, ctx: &Context) {
        let exit = self.tray.as_ref().is_some_and(crate::tray::Tray::take_exit);
        let native_exit =
            (exit || self.exit_after_io) && ctx.input(|i| i.viewport().close_requested());
        if !native_exit {
            self.guard_window_close(ctx);
        }
        self.advance_exit(ctx, exit);
        // On Windows the tray uses WM_CLOSE to wake a hidden window. A
        // draft or a queued write must still be able to veto the close.
        if native_exit && !self.closing {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
        }
    }

    fn advance_exit(&mut self, ctx: &Context, exit: bool) {
        if exit {
            self.close_live_inputs(false);
            self.stop_bridge();
            self.product.stop_previews();
        }
        if let Some(error) = self.poll_backup_write(ctx)
            && (exit || self.exit_after_io || self.close_after_edits)
        {
            self.exit_after_io = false;
            self.close_after_edits = false;
            self.info(error);
            if let Some(tray) = &self.tray {
                tray.show();
            }
            return;
        }
        if exit {
            self.exit_after_io = true;
            // A receiver scan can otherwise wait for a choice until timeout.
            // Let confirmed requests finish their hardware verification.
            if self.pair.scanning() {
                let _ = self.worker.submit(Job::StopPairing);
            }
            // These queues are drained by the visible editor. Normal worker
            // completions, including a device read, progress while hidden.
            #[cfg(windows)]
            if (self.writing_import() || self.studio_writing() || self.writes.in_progress())
                && let Some(tray) = &self.tray
            {
                tray.show();
            }
        }
        if self.close_after_edits {
            if self.exit_after_io || self.desk.message.is_some() || self.confirmation.is_some() {
                self.close_after_edits = false;
            } else if !self.edits_pending() && self.pending.is_none() {
                self.close_after_edits = false;
                self.close_window(ctx);
            } else {
                ctx.request_repaint_after(Duration::from_millis(100));
            }
        }
        if !self.exit_after_io || self.closing {
            return;
        }
        if self.bridge_exit_notice(ctx) {
            return;
        }
        // tick skips run_devices while exiting. Settle the last explicit click
        // here, then let replies finish any accepted write before teardown.
        self.flush_polling_edits(ctx);
        if self.exit_io_pending() {
            ctx.request_repaint_after(Duration::from_millis(100));
            return;
        }
        self.exit_after_io = false;
        if self.finishing_exit {
            // We already resolved every draft. Only the lighting shutdown
            // was deferred, so don't ask about the same discard a second time.
            self.finish_exit(ctx);
            return;
        }
        self.updates.cancel();
        self.request_exit(ctx);
        #[cfg(windows)]
        if !self.closing
            && !self.exit_after_io
            && let Some(tray) = &self.tray
        {
            // Finishing a recording can itself create an unsaved draft.
            tray.show();
        }
    }

    fn bridge_exit_notice(&mut self, ctx: &Context) -> bool {
        if !self.poll_bridge(ctx, false) {
            return false;
        }
        self.exit_after_io = false;
        if let Some(tray) = &self.tray {
            tray.show();
        }
        true
    }

    // Native close (without a tray) and tray Exit must drain the same work.
    // In particular import completions are consumed on the next visible frame.
    fn exit_io_pending(&self) -> bool {
        self.bridge_busy()
            || self.writing_import()
            || self.wifi.busy()
            || self.studio_writing()
            || self.backup_writing()
            || self.edits_pending()
            || self.pending.is_some()
    }
    // The foreground editor owns every exit prompt. Read its live decision
    // so cancelling immediately releases startup on all workspaces.
    pub(super) fn confirming_exit(&self) -> bool {
        self.desk.changes.confirming_exit()
            || self.game_lights.confirm_exit
            || self.confirming_macro_exit()
            || self.confirming_studio_exit()
    }

    pub(super) fn request_exit(&mut self, ctx: &Context) {
        self.automatic_audio.cancel();
        self.shortcuts.revoke_launches();
        self.end_capture(false);
        if self.bridge_exit_notice(ctx) {
            return;
        }
        if self.assignment_pending() {
            self.defer_assignment(assignment::Leave::Exit);
            ctx.request_repaint();
            return;
        }
        // A just-completed animation save may have cleared the draft.
        // Drain it first, including while a tray exit skips normal UI ticks.
        if self.game_library_pending() {
            self.poll_game_library(ctx, false);
        }
        if self.exit_io_pending() || self.game_library_pending() {
            self.exit_after_io = true;
            ctx.request_repaint_after(Duration::from_millis(100));
            return;
        }
        if self.animation_dirty() {
            self.game_lights.confirm_exit = true;
        } else {
            self.exit_after_animation(ctx);
        }
    }

    pub(super) fn exit_after_animation(&mut self, ctx: &Context) {
        if self.dirty() {
            self.confirm_macro_exit();
        } else {
            self.exit_after_macros(ctx);
        }
    }

    pub(super) fn exit_after_macros(&mut self, ctx: &Context) {
        // The next start opens unsaved lighting again. Only ask if it can't.
        if self.keep_draft() {
            self.finish_exit(ctx);
        } else {
            self.confirm_studio_exit();
        }
    }

    pub(super) fn finish_exit(&mut self, ctx: &Context) {
        self.shortcuts.suspend();
        let room = self.wifi.stop_room();
        if self.wifi.hue.stop() || room || self.wifi.busy() {
            self.finishing_exit = true;
            self.exit_after_io = true;
            ctx.request_repaint_after(Duration::from_millis(90));
            return;
        }
        // Window owns all workers and the staged installer. Leave the tray
        // intact until every editor has finished restoring temporary state.
        self.closing = true;
        ctx.request_repaint();
    }
}

#[cfg(test)]
mod buttons;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mic_capture_requires_new_consent_each_time_and_stops_on_tray_exit() {
        use crate::catalog::levels::{Flow::Capture, surround::Session};
        use crate::tray::Action;
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        app.tray = Some(crate::tray::Tray::mock(&ctx, true, false));
        let new = || levels::AppSession::from(Session::simulated_app_mic(0x555));
        assert!(
            app.tray_items()
                .iter()
                .all(|i| i.action != Action::StopAppMic)
        );
        app.app_audio.insert(Capture, new());
        assert!(app.hide_to_tray(HideReason::Close));
        assert!(!app.app_audio[&Capture].opened());

        app.app_audio.insert(Capture, new());
        app.app_audio.get_mut(&Capture).unwrap().keep_mic = true;
        assert!(app.hide_to_tray(HideReason::Close));
        assert!(app.app_audio[&Capture].opened());
        app.hardware.refresh(Err("Scan failed".into()), false);
        assert!(app.hardware.inventory_failed());
        let stop = app.tray_items().remove(0);
        assert!(stop.arrival.is_none() && !stop.same_device(&stop));
        assert_eq!(stop.action, Action::StopAppMic);
        app.choose_tray_item(stop);
        assert!(!app.app_audio[&Capture].opened());

        app.app_audio.insert(Capture, new());
        assert!(!app.app_audio[&Capture].keep_mic);
        app.app_audio.get_mut(&Capture).unwrap().keep_mic = true;
        app.end_capture(false);
        assert!(!app.app_audio[&Capture].opened());
    }

    #[test]
    fn acknowledgement_requires_a_completed_frame_and_runs_once() {
        let mut startup = Startup::AwaitFrame;
        assert!(!startup.advance(4));
        assert!(!startup.advance(4));
        assert!(startup.advance(5));
        assert!(!startup.advance(6));
        assert!(!Startup::Normal.advance(1));
    }

    fn close_event() -> RawInput {
        let mut input = RawInput::default();
        input
            .viewports
            .get_mut(&ViewportId::ROOT)
            .unwrap()
            .events
            .push(ViewportEvent::Close);
        input
    }

    // Even a clean exit may take several frames to get acknowledgements.
    fn finish_tray_exit(app: App, ctx: &Context, input: RawInput) {
        assert!(app.tray.is_some());
        finish_close(app, ctx, input);
    }

    fn finish_close(app: App, ctx: &Context, mut input: RawInput) {
        let mut window = Window::create(|| app);
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        loop {
            let mut done = false;
            let output = ctx.run_logic(&input, |ctx| done = window.tick(ctx));
            let commands = output
                .viewport_commands
                .get(&ViewportId::ROOT)
                .map(Vec::as_slice)
                .unwrap_or_default();
            if done {
                assert_eq!(commands, [ViewportCommand::Close]);
                return;
            }
            if input.viewports[&ViewportId::ROOT]
                .events
                .contains(&ViewportEvent::Close)
            {
                assert_eq!(commands, [ViewportCommand::CancelClose]);
            } else {
                assert!(commands.is_empty(), "{commands:?}");
            }
            assert!(
                std::time::Instant::now() < deadline,
                "Exit did not complete"
            );
            std::thread::sleep(Duration::from_millis(1));
            input = RawInput::default();
        }
    }

    #[test]
    fn every_edge_and_corner_resizes_unless_maximized() {
        let r = Rect::from_min_size(Pos2::ZERO, vec2(1000., 700.));
        for (at, wanted) in [
            (pos2(500., 2.), ResizeDirection::North),
            (pos2(500., 698.), ResizeDirection::South),
            (pos2(2., 350.), ResizeDirection::West),
            (pos2(998., 350.), ResizeDirection::East),
            (pos2(9., 9.), ResizeDirection::NorthWest),
            (pos2(991., 9.), ResizeDirection::NorthEast),
            (pos2(9., 691.), ResizeDirection::SouthWest),
            (pos2(991., 691.), ResizeDirection::SouthEast),
        ] {
            for maximized in [false, true] {
                let ctx = Context::default();
                let mut clicked = false;
                let mut frame = |events: Vec<Event>| {
                    let mut input = RawInput {
                        screen_rect: Some(r),
                        events,
                        ..Default::default()
                    };
                    input
                        .viewports
                        .get_mut(&ViewportId::ROOT)
                        .unwrap()
                        .maximized = Some(maximized);
                    crate::ui::offscreen_frame(&ctx, input, |ui| {
                        let page = ui.interact(r, Id::new("page"), Sense::click_and_drag());
                        clicked |= page.is_pointer_button_down_on();
                        resize_edges(ui.ctx(), r);
                    })
                };
                for _ in 0..3 {
                    frame(vec![Event::PointerMoved(at)]);
                }
                let out = frame(vec![Event::PointerButton {
                    pos: at,
                    button: PointerButton::Primary,
                    pressed: true,
                    modifiers: Modifiers::NONE,
                }]);
                let resizing = out.viewport_output[&ViewportId::ROOT]
                    .commands
                    .contains(&ViewportCommand::BeginResize(wanted));
                assert_eq!(resizing, !maximized, "{wanted:?}");
                assert_eq!(clicked, maximized, "{wanted:?}");
            }
        }
    }

    #[test]
    fn no_tray_falls_back_to_normal_quit_and_protects_dirty_macros() {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        app.seq.steps.push(Step::Delay(100));
        let output = ctx.run_logic(&close_event(), |ctx| app.guard_window_close(ctx));
        assert_eq!(
            output.viewport_commands[&ViewportId::ROOT].as_slice(),
            &[ViewportCommand::CancelClose]
        );
        assert!(!app.closing);
        app.seq.steps.clear();
        let output = ctx.run_logic(&RawInput::default(), |ctx| app.close_window(ctx));
        assert!(output.viewport_commands.is_empty());
        assert!(app.closing);
        finish_close(app, &ctx, RawInput::default());
    }

    #[test]
    fn close_and_tray_exit_both_protect_unsaved_assignments() {
        for tray in [false, true] {
            let ctx = Context::default();
            let mut app = App::workspace(&ctx);
            app.page = Screen::Customize;
            app.desk.assignment = true;
            app.desk.changes.note(&app.action, None, true, true);
            if tray {
                app.tray = Some(crate::tray::Tray::mock(&ctx, true, true));
                let output = ctx.run_logic(&RawInput::default(), |ctx| app.poll_tray(ctx));
                if cfg!(windows) {
                    assert!(
                        output.viewport_commands[&ViewportId::ROOT]
                            .contains(&ViewportCommand::Visible(true))
                    );
                }
            } else {
                let out = ctx.run_logic(&close_event(), |ctx| app.guard_window_close(ctx));
                assert!(
                    out.viewport_commands[&ViewportId::ROOT]
                        .contains(&ViewportCommand::CancelClose)
                );
            }
            assert!(!app.closing);
            assert!(app.desk.changes.asking());
            assert!(app.assignment_pending());
        }
    }

    #[cfg(windows)]
    #[test]
    fn posted_close_cannot_be_stolen_by_a_refresh_or_bypass_a_draft() {
        for dirty in [false, true] {
            let ctx = Context::default();
            let mut app = App::workspace(&ctx);
            let tray = crate::tray::Tray::mock(&ctx, true, false);
            tray.mock_posted_exit();
            app.tray = Some(tray);
            if dirty {
                app.seq.steps.push(Step::Delay(100));
            }
            let early = ctx.run_logic(&RawInput::default(), |ctx| app.poll_tray(ctx));
            assert!(early.viewport_commands.is_empty());
            assert!(!app.closing && !app.exit_after_io);
            if !dirty {
                finish_tray_exit(app, &ctx, close_event());
                continue;
            }
            let out = ctx.run_logic(&close_event(), |ctx| {
                app.poll_tray(ctx);
                assert!(!app.closing);
                assert!(app.tray.is_some());
            });
            let cmds = &out.viewport_commands[&ViewportId::ROOT];
            assert!(!cmds.contains(&ViewportCommand::Visible(false)));
            assert!(cmds.contains(&ViewportCommand::Visible(true)));
            assert!(cmds.contains(&ViewportCommand::CancelClose));
            assert!(!cmds.contains(&ViewportCommand::Close));
            assert_eq!(app.seq.steps, [Step::Delay(100)]);
        }
    }

    #[cfg(windows)]
    #[test]
    fn clean_hidden_exit_waits_for_accepted_work_without_restoring_the_window() {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        let tray = crate::tray::Tray::mock(&ctx, true, false);
        tray.mock_posted_exit();
        app.tray = Some(tray);
        // Issue a harmless request. The completion is only consumed by replies().
        app.pending = Some(app.worker.submit(Job::StopPairing).unwrap());
        let output = ctx.run_logic(&close_event(), |ctx| app.poll_tray(ctx));
        assert_eq!(
            output.viewport_commands[&ViewportId::ROOT],
            [ViewportCommand::CancelClose]
        );
        assert!(app.exit_after_io && !app.closing);
        assert!(app.pending.is_some() && app.tray.is_some());
        finish_tray_exit(app, &ctx, RawInput::default());
    }

    #[test]
    fn deferred_quit_stops_mic_monitors_and_cancel_does_not_restart_them() {
        use crate::catalog::levels::surround::{Mode, Session};
        for mode in [Mode::Mic, Mode::Sidetone, Mode::Live] {
            let ctx = Context::default();
            let (mut app, script) = App::scripted(&ctx);
            app.seq.steps.push(Step::Delay(100));
            app.send(Job::StopPairing);
            let (id, Job::StopPairing, _) = script.next_request().unwrap() else {
                panic!("missing work")
            };
            let mut session = Session::simulated_monitor(0x560, Default::default());
            session.mode = mode;
            app.surround = Some(session);
            app.advance_exit(&ctx, true);
            assert!(app.exit_after_io && !app.closing);
            assert_eq!(app.surround.as_ref().unwrap().opened(), mode == Mode::Live);
            script.deliver(Some(id), Reply::Acknowledged);
            app.replies();
            app.poll_tray(&ctx);
            assert!(app.confirming_exit());
            let escape = Event::Key {
                key: Key::Escape,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Modifiers::NONE,
            };
            for events in [vec![], vec![], vec![escape]] {
                offscreen_frame(
                    &ctx,
                    RawInput {
                        events,
                        ..Default::default()
                    },
                    |ui| app.macro_dialog(ui.ctx()),
                );
            }
            assert!(!app.closing && !app.exit_after_io && !app.confirming_exit());
            assert!(app.dirty());
            assert_eq!(app.surround.as_ref().unwrap().opened(), mode == Mode::Live);
        }
    }

    #[test]
    fn pending_edits_cannot_extend_mic_consent_past_a_close_without_a_tray() {
        use crate::catalog::levels::{Flow::Capture, surround::Session};
        for (available, keep) in [(false, true), (true, false), (true, true)] {
            let ctx = Context::default();
            let mut app = App::workspace(&ctx);
            app.tray = Some(crate::tray::Tray::mock(&ctx, available, false));
            app.online = true;
            app.snap.slot = 1;
            app.show_device_settings();
            let before = app.p.clone();
            app.p.options.dim = !before.options.dim;
            app.queue_edit(Section::Lights, before);
            app.app_audio
                .insert(Capture, Session::simulated_app_mic(0x555).into());
            app.app_audio.get_mut(&Capture).unwrap().keep_mic = keep;
            let _ = ctx.run_logic(&RawInput::default(), |ctx| app.close_window(ctx));
            assert!(app.close_after_edits && app.writes.in_progress());
            assert_eq!(app.app_audio[&Capture].opened(), keep && available);
        }
    }

    #[test]
    fn close_waits_for_edits_before_hiding_the_surface() {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        app.tray = Some(crate::tray::Tray::mock(&ctx, true, false));
        app.online = true;
        app.snap.slot = 1;
        app.show_device_settings();
        let before = app.p.clone();
        app.p.options.dim = !before.options.dim;
        app.queue_edit(Section::Lights, before);
        assert!(app.writes.in_progress());
        let out = ctx.run_logic(&close_event(), |ctx| app.guard_window_close(ctx));
        assert_eq!(
            out.viewport_commands[&ViewportId::ROOT],
            [ViewportCommand::CancelClose]
        );
        assert!(app.close_after_edits);
        app.writes = Default::default();
        let out = ctx.run_logic(&RawInput::default(), |ctx| app.poll_tray(ctx));
        assert!(
            out.viewport_commands[&ViewportId::ROOT].contains(&ViewportCommand::Visible(false))
        );
        assert!(!app.close_after_edits && !app.closing);
    }

    #[test]
    fn start_in_tray_waits_for_a_host_and_never_hides_errors_or_setup() {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        app.startup = Startup::ToTray(None);
        app.tray = Some(crate::tray::Tray::mock(&ctx, false, false));
        let run = |a: &mut App| {
            ctx.run_logic(&RawInput::default(), |ctx| a.try_start_in_tray(ctx))
                .viewport_commands
                .get(&ViewportId::ROOT)
                .is_some_and(|v| v.contains(&ViewportCommand::Visible(false)))
        };
        assert!(!run(&mut app));
        assert!(!run(&mut app));
        app.tray = Some(crate::tray::Tray::mock(&ctx, true, false));
        assert!(run(&mut app));
        assert!(!run(&mut app));
        app.startup = Startup::ToTray(Some(std::time::Instant::now()));
        app.load_error = Some("Read failed".into());
        assert!(!run(&mut app));
        app.load_error = None;
        app.startup = Startup::ToTray(Some(std::time::Instant::now()));
        app.welcome = Some(welcome::Welcome::new());
        assert!(!run(&mut app));
        app.welcome = None;
        app.startup = Startup::ToTray(Some(std::time::Instant::now()));
        app.info("Read failed");
        assert!(!run(&mut app));
        app.desk.message = None;
        assert!(!run(&mut app));
        app.startup = Startup::ToTray(Some(std::time::Instant::now()));
        app.tray.as_ref().unwrap().show();
        assert!(!run(&mut app));
        assert!(!run(&mut app));
        app.startup = Startup::AwaitFrame;
        assert!(!run(&mut app));
        assert!(app.startup == Startup::AwaitFrame);
    }

    #[test]
    fn x_and_alt_f4_keep_drafts_but_tray_exit_really_quits() {
        use crate::tray::Tray;
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        app.tray = Some(Tray::mock(&ctx, true, false));
        app.seq.steps.push(Step::Delay(100));
        let output = ctx.run_logic(&RawInput::default(), |ctx| app.close_window(ctx));
        assert_eq!(
            output.viewport_commands[&ViewportId::ROOT].as_slice(),
            &[ViewportCommand::Visible(false)]
        );
        let output = ctx.run_logic(&close_event(), |ctx| app.guard_window_close(ctx));
        assert_eq!(
            output.viewport_commands[&ViewportId::ROOT].as_slice(),
            &[
                ViewportCommand::Visible(false),
                ViewportCommand::CancelClose
            ]
        );
        app.tray = Some(Tray::mock(&ctx, true, true));
        let output = ctx.run_logic(&RawInput::default(), |ctx| app.poll_tray(ctx));
        if cfg!(windows) {
            assert!(
                output.viewport_commands[&ViewportId::ROOT]
                    .contains(&ViewportCommand::Visible(true))
            );
        }
        assert!(!app.closing && app.dirty());
        app.seq.steps.clear();
        app.tray = Some(Tray::mock(&ctx, true, true));
        let output = ctx.run_logic(&RawInput::default(), |ctx| {
            app.poll_tray(ctx);
            assert!(app.closing);
            app.guard_window_close(ctx);
        });
        assert!(output.viewport_commands.is_empty());
        finish_tray_exit(app, &ctx, RawInput::default());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn wayland_releases_the_window_and_keeps_dirty_drafts() {
        use crate::tray::{Tray, WindowMode};
        for path in ["startup", "X", "taskbar"] {
            let ctx = Context::default();
            let mut app = App::workspace(&ctx);
            app.tray = Some(Tray::mock_window(&ctx, true, false, WindowMode::Wayland));
            app.seq.steps.push(Step::Delay(100));
            if path != "taskbar" {
                let out = ctx.run_logic(&RawInput::default(), |ctx| {
                    if path == "startup" {
                        app.startup = Startup::ToTray(Some(std::time::Instant::now()));
                        app.try_start_in_tray(ctx);
                    } else {
                        app.close_window(ctx);
                    }
                });
                assert_eq!(
                    out.viewport_commands[&ViewportId::ROOT],
                    [ViewportCommand::Close]
                );
            }
            let out = ctx.run_logic(&close_event(), |ctx| app.guard_window_close(ctx));
            assert!(out.viewport_commands.is_empty(), "{path}");
            assert!(crate::tray::releasing_window(&ctx));
            assert!(app.dirty() && !app.closing);
            assert_eq!(app.seq.steps, [Step::Delay(100)]);
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn wayland_tray_exit_reopens_only_for_an_unsaved_draft() {
        use crate::tray::{Tray, WindowMode};
        for dirty in [false, true] {
            let ctx = Context::default();
            let mut app = App::workspace(&ctx);
            app.tray = Some(Tray::mock_window(&ctx, true, false, WindowMode::Wayland));
            if dirty {
                app.seq.steps.push(Step::Delay(100));
            }
            let _ = ctx.run_logic(&close_event(), |ctx| app.guard_window_close(ctx));
            assert!(crate::tray::releasing_window(&ctx));
            app.tray.as_ref().unwrap().mock_exit();
            let reopen = crate::tray::wait_for_show(&ctx, |ctx| {
                app.poll_tray(ctx);
                app.closing
            });
            assert_eq!(reopen, dirty);
            assert_eq!(app.closing, !dirty);
            if dirty {
                ctx.run_ui(RawInput::default(), |ui| app.macro_dialog(ui.ctx()))
                    .drop_without_applying_deltas();
                assert!(ctx.memory(|m| m.top_modal_layer().is_some()));
                assert_eq!(app.seq.steps, [Step::Delay(100)]);
            }
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn wayland_without_a_host_keeps_normal_exit_and_unsaved_prompts() {
        use crate::tray::{Tray, WindowMode};
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        app.seq.steps.push(Step::Delay(100));
        app.tray = Some(Tray::mock_window(&ctx, false, false, WindowMode::Wayland));
        let out = ctx.run_logic(&close_event(), |ctx| app.guard_window_close(ctx));
        assert_eq!(
            out.viewport_commands[&ViewportId::ROOT],
            [ViewportCommand::CancelClose]
        );
        assert!(app.dirty() && !app.closing);
        assert!(!crate::tray::releasing_window(&ctx));
        app.seq.steps.clear();
        let out = ctx.run_logic(&close_event(), |ctx| app.guard_window_close(ctx));
        assert!(out.viewport_commands.is_empty());
        assert!(app.closing);
        finish_close(app, &ctx, RawInput::default());
    }
}
