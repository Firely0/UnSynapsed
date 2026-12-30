use super::*;
use crate::recorder::{End, Outcome};

fn reason(end: &End) -> String {
    match end {
        End::Manual => tr("Stop"),
        End::Escape => "Esc",
        End::Shortcut => tr("Shortcut"),
        End::Focus => tr("Window lost focus."),
        End::Display => tr("Display configuration changed"),
        End::Capacity => tr("8,192-event limit reached."),
        End::Overflow => tr("Input buffer full."),
        End::Timeout => tr("Two-minute limit reached."),
        End::Failed(message) => return notice(message),
    }
    .to_owned()
}

pub(super) fn status(report: &Outcome, count: usize) -> String {
    let summary = if count == 0 {
        tr("Recording stopped. No new events.").to_owned()
    } else {
        trf!(
            "Recorded {0} events · Save to keep this take locally",
            count
        )
    };
    if report.complete() {
        return format!(
            "{summary} · {} · {} ms",
            reason(&report.reason),
            report.elapsed
        );
    }
    let mut lines = vec![
        tr("Incomplete recording. Check the timeline before assigning.").to_owned(),
        format!("{} · {} ms", reason(&report.reason), report.elapsed),
    ];
    if report.released {
        lines.push(tr("Held inputs were released at the end.").to_owned());
    }
    if report.shortened {
        lines.push(tr("Long pauses were shortened to 60 seconds.").to_owned());
    }
    lines.push(summary);
    lines.join("\n")
}

impl Editor {
    pub(in crate::ui) fn record_frame(
        &mut self,
        ctx: &Context,
        recorder: &mut Recorder,
        steps: &mut Vec<Step>,
    ) -> (f64, bool) {
        let Some(at) = self.record_at else {
            return (0., recorder.capture(ctx, steps, self.take_movement));
        };
        let remaining = at - ctx.input(|i| i.time);
        let stop = ctx.input(|i| {
            if !i.focused || i.events.contains(&Event::WindowFocused(false)) {
                Some(End::Focus)
            } else if i.key_pressed(Key::Escape) {
                Some(End::Escape)
            } else {
                record_pressed(i, recorder.shortcut()).then_some(End::Shortcut)
            }
        });
        if let Some(reason) = stop {
            return (remaining, recorder.end(steps, reason));
        }
        if remaining > 0. {
            ctx.request_repaint_after(Duration::from_millis(50));
        } else {
            // The frame crossing zero still carries input from the countdown.
            // Arm the native recorder at the end of this frame, so both input
            // sources start with the next batch even if the UI was stalled.
            self.record_at = None;
            recorder.clock((ctx.input(|i| i.time) * 1000.).round() as u64);
            ctx.request_repaint();
        }
        (remaining, true)
    }

    pub(super) fn change_type(&mut self, seq: &mut Sequence, kind: MacroLayout) {
        if seq.steps.iter().any(|s| !matches!(s, Step::Part(_))) {
            return;
        }
        self.remember(seq.clone());
        self.phase = Default::default();
        seq.steps = kind.initial();
        self.clear_selection();

        self.reveal = true;
    }
    // Use the selected gap in a standard macro and the current section in a
    // phased recording. Never append before the first header.
    pub(super) fn take_gap(&self, steps: &[Step]) -> usize {
        let at = self.insert_at(steps.len());
        if let Some(c) = Commands::new(steps) {
            return c.next_gap(at);
        }
        if matches!(steps.first(), Some(Step::Part(_))) {
            if !self.all
                && self.row.is_none()
                && self.anchor.is_none()
                && self.extra.is_empty()
                && matches!(steps.first(), Some(Step::Part(MacroPart::Press)))
            {
                return phases::Rows::new(steps, self.phase)
                    .end(self.phase.active)
                    .unwrap_or(steps.len());
            }
            at.max(1)
        } else {
            at
        }
    }
    pub(super) fn insert_take(&mut self, seq: &mut Sequence, take: Vec<Step>) -> Result<usize> {
        let before = seq.clone();
        let mut at = self.take_gap(&seq.steps);
        let mut take = if parts::layout(&seq.steps)? == MacroLayout::Sequence {
            parts::commands(&take)?
        } else {
            take
        };
        Self::prepare_insert(&seq.steps, &mut at, &mut take);
        let n = take.len();
        if n == 0 {
            return Ok(0);
        }
        if !self.insert_at_gap(seq, at, take.clone()) {
            self.clipboard = take;
            anyhow::bail!(
                "That position overlaps a held input. The recording is on the macro clipboard. Select another gap and paste."
            );
        }
        self.remember(before);
        self.show_properties = false;
        Ok(n)
    }
}

impl App {
    pub(super) fn begin_take(&mut self, ui: &Ui) {
        if self.recorder.is_some() {
            return;
        }
        let mut record = self.editor.record.for_take(&self.seq.steps);
        // A legacy conflict must not prevent a manual take or turn a
        // recorded key into a stop request, including during the countdown.
        if self.recording_conflict().is_some() {
            record.shortcut = None;
        }
        self.editor.take_movement = record.tracking;
        if self.seq.steps.len() >= 8192 {
            self.info("This macro already has 8,192 events. Start a new macro or remove events before recording.");
        } else if self.editor.game_name.is_some() {
            match self.arm_game() {
                Ok(take) => {
                    self.editor.record_start = self.seq.steps.len();
                    self.editor.game_take = Some(take);
                    self.recorder = Some(Recorder::new(record.timing));
                    ui.ctx().request_repaint();
                }
                Err(e) => self.info(e.to_string()),
            }
        } else if !ui.input(|i| record.tracking.available(i)) {
            self.info("Cannot determine this window’s screen position. Move it to the primary display or select Scale window to screen in Record options.");
        } else {
            self.editor.record_start = self.seq.steps.len();
            self.editor.record_at =
                (record.start > 0).then(|| ui.input(|i| i.time) + record.start as f64);
            let mut recorder = Recorder::new(record.timing).with_shortcut(
                record.shortcut,
                self.editor.record_start,
                ui.input(|i| record_pressed(i, record.shortcut)),
            );
            if self.editor.record_at.is_none() {
                recorder.clock((ui.input(|i| i.time) * 1000.).round() as u64);
            }
            self.recorder = Some(recorder);
            ui.ctx().request_repaint();
        }
    }
    pub(super) fn arm_game(&self) -> Result<crate::recorder::game::Take> {
        let name = self
            .editor
            .game_name
            .as_ref()
            .filter(|n| self.game_links().get(*n).is_some_and(|g| !g.removed))
            .context("Choose an available linked game.")?;
        let chord = self
            .editor
            .record
            .shortcut
            .context("Choose a function key in Record options.")?;
        ensure!(
            !self.assigned_shortcut(chord),
            "{} already has an action in App Shortcuts. Choose a free recording key.",
            chord.label()
        );
        let mut take = crate::recorder::game::Take::arm(
            self.game_links()[name].filename(name).to_owned(),
            self.editor.game_keys.clone(),
            chord,
            self.editor.record.start,
        )?;
        take.program = self.game_links()[name].program.clone();
        take.record_wheel = self.editor.game_scroll;
        #[cfg(target_os = "linux")]
        if crate::foreground::LINUX_SESSION.wayland {
            ensure!(
                crate::games::wayland::available(),
                "Wayland needs a compatible focus provider. On GNOME or KDE, enable UnSynapsed Focus."
            );
            take.select_sources(self.editor.game_sources)?;
            ensure!(
                self.record_inputs_ready(&take),
                "USB device disconnected. Refresh the device list."
            );
        }
        Ok(take)
    }
    #[cfg(target_os = "linux")]
    fn record_inputs_ready(&self, take: &crate::recorder::game::Take) -> bool {
        take.sources_ready(|u, mouse| {
            self.usb_input_available(&u, mouse)
                && (self.hardware.arrivals.get(&u.pid) == Some(&u)
                    || self.hardware.units.contains(&u))
        })
    }
    pub(in crate::ui) fn game_recording(&mut self, root: &mut Ui) {
        let Some(mut take) = self.editor.game_take.take() else {
            return;
        };
        #[cfg(target_os = "linux")]
        let available = self.record_inputs_ready(&take);
        #[cfg(not(target_os = "linux"))]
        let available = true;
        let Some(r) = self.recorder.as_mut() else {
            return;
        };
        let ctx = root.ctx().clone();
        let error = self.shortcuts.registry.errors.get(&take.key);
        #[cfg(target_os = "linux")]
        let pending =
            !take.active() && error.is_some_and(|e| e == crate::hotkeys::wayland::PENDING);
        #[cfg(not(target_os = "linux"))]
        let pending = false;
        let status = if pending {
            tr("Waiting for Wayland shortcut approval.").to_owned()
        } else {
            take.status()
        };
        let mut end = root.input(|i| {
            if i.viewport().close_requested() || i.viewport().minimized == Some(true) {
                Some(End::Focus)
            } else {
                i.key_pressed(Key::Escape).then_some(End::Escape)
            }
        });
        CentralPanel::default().show(root, |ui| {
            ui.vertical_centered(|ui| {
                ui.add_space(100.);
                heading(ui, tr("Game recording"));
                ui.heading(&status);
                ui.label(trf!(
                    "{0} events  ·  Two-minute limit",
                    self.seq
                        .steps
                        .len()
                        .saturating_sub(self.editor.record_start)
                ));
                ui.label(tr(
                    "Only selected game controls are included. Leaving the game stops recording.",
                ));
                if command(
                    ui,
                    if take.active() {
                        tr("Stop")
                    } else {
                        tr("Cancel")
                    },
                )
                .clicked()
                {
                    end = Some(End::Manual);
                }
            });
        });
        // The indicator is a non-activating viewport. It is present for the
        // entire take and is destroyed as soon as the take finishes.
        if ctx.embed_viewports() {
            end = Some(End::Display);
        } else {
            ctx.show_viewport_immediate(
                ViewportId::from_hash_of("game-take"),
                crate::native_viewport()
                    .with_title(tr("UnSynapsed · Recording"))
                    .with_inner_size([318., 64.])
                    .with_position([16., 16.])
                    .with_active(false)
                    .with_always_on_top()
                    .with_taskbar(false)
                    .with_resizable(false)
                    .with_decorations(false)
                    .with_mouse_passthrough(true),
                |ui, _| {
                    CentralPanel::default()
                        .frame(Frame::new().fill(PANEL).inner_margin(9))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.colored_label(
                                    if take.active() {
                                        Color32::LIGHT_RED
                                    } else {
                                        GREEN
                                    },
                                    "●",
                                );
                                ui.label(
                                    RichText::new(if take.active() {
                                        tr("UnSynapsed · Game recording")
                                    } else {
                                        tr("UnSynapsed · Ready")
                                    })
                                    .strong(),
                                );
                            });
                            ui.add(Label::new(&status).truncate());
                        });
                    if ui.input(|i| i.viewport().close_requested()) {
                        end = Some(End::Manual);
                    }
                },
            );
        }
        let result = if let Some(end) = end {
            r.outcome.reason = end;
            Ok(false)
        } else if !available {
            Err(anyhow::anyhow!(
                "USB device disconnected. Refresh the device list."
            ))
        } else if let Some(error) = error.filter(|_| !pending) {
            Err(anyhow::anyhow!("{error}"))
        } else {
            take.poll(r, &mut self.seq.steps, self.editor.take_movement)
        };
        if matches!(result, Ok(true)) {
            ctx.request_repaint_after(Duration::from_millis(if take.active() { 4 } else { 100 }));
            self.editor.game_take = Some(take);
        } else {
            if let Err(e) = result {
                r.outcome.reason = End::Failed(e.to_string());
            }
            self.finish_recording();
            ctx.request_repaint();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Step::*;

    #[test]
    fn incomplete_drafts_stay_visible_and_never_offer_assignment() {
        for reason in [
            End::Capacity,
            End::Focus,
            End::Overflow,
            End::Timeout,
            End::Display,
            End::Failed("The game window changed.".into()),
        ] {
            let ctx = Context::default();
            let mut app = App::workspace(&ctx);
            app.editor.record.bind_after_record = true;
            app.seq.steps = vec![Down(4), Up(4)];
            let mut recorder = Recorder::new(0);
            recorder.clock(1000);
            recorder.clock(1234);
            recorder.end(&mut app.seq.steps, reason);
            app.recorder = Some(recorder);
            assert!(!app.finish_recording());
            assert!(app.recorder.is_none() && app.editor.pending.is_none());
            assert_eq!(app.seq.steps, [Down(4), Up(4)]);
            assert!(app.msg.contains("234 ms"));
            assert!(app.msg.contains(tr(
                "Incomplete recording. Check the timeline before assigning."
            )));
            assert!(app.library.macros.is_empty());
        }
    }

    #[test]
    fn countdown_boundary_never_records_keystrokes_or_pointer_events_from_the_wait() {
        let mut editor = Editor {
            record_at: Some(1.),
            ..Default::default()
        };
        let ctx = Context::default();
        let mut recorder = Recorder::new(3);
        let mut steps = Vec::new();
        let key = |key, pressed| Event::Key {
            key,
            physical_key: Some(key),
            pressed,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        for t in [0.99, 1.01, 1.02] {
            let events = if t < 1.02 {
                vec![
                    key(Key::Num3, true),
                    key(Key::Num3, false),
                    Event::PointerButton {
                        pos: Pos2::ZERO,
                        button: PointerButton::Primary,
                        pressed: true,
                        modifiers: Modifiers::NONE,
                    },
                ]
            } else {
                vec![key(Key::A, true), key(Key::A, false)]
            };
            crate::ui::offscreen_frame(
                &ctx,
                RawInput {
                    time: Some(t),
                    events,
                    ..Default::default()
                },
                |ui| {
                    let (_, active) = editor.record_frame(ui.ctx(), &mut recorder, &mut steps);
                    assert!(active);
                },
            );
            if t < 1.02 {
                assert!(steps.is_empty(), "{t}: {steps:?}");
            }
        }
        assert_eq!(steps, [Down(4), Up(4)]);
    }
    #[test]
    fn selected_gap_and_active_phase_receive_the_take() -> Result<()> {
        let mut editor = Editor::default();
        let mut seq = Sequence {
            name: "demo".into(),
            steps: vec![Wheel(false), Wheel(true)],
        };
        editor.focus_event(0);
        editor.insert_take(&mut seq, vec![Down(7), Up(7)])?;
        assert_eq!(seq.steps, [Wheel(false), Down(7), Up(7), Wheel(true)]);
        editor.change_type(&mut seq, MacroLayout::Phased);
        assert_eq!(seq.steps.len(), 4);
        seq.steps.clear();
        editor.change_type(&mut seq, MacroLayout::Phased);
        editor.focus_event(1);
        editor.insert_take(&mut seq, vec![Wheel(true)])?;
        assert_eq!(
            seq.steps,
            [
                Part(MacroPart::Press),
                Part(MacroPart::Hold),
                Wheel(true),
                Part(MacroPart::Release)
            ]
        );
        Ok(())
    }
    #[test]
    fn sequence_recording_reuses_first_marker_and_has_no_extra_delays() -> Result<()> {
        let mut ed = Editor::default();
        let mut seq = Sequence {
            name: "demo".into(),
            steps: vec![],
        };
        ed.change_type(&mut seq, MacroLayout::Sequence);
        ed.insert_take(&mut seq, vec![Down(4), Delay(5), Up(4)])?;
        ed.insert_take(&mut seq, vec![Wheel(true)])?;
        assert_eq!(
            seq.steps,
            [
                Part(MacroPart::Sequence),
                Down(4),
                Up(4),
                Part(MacroPart::Sequence),
                Wheel(true)
            ]
        );
        Ok(())
    }
}
