use super::*;

impl Editor {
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
        let record = self.editor.record.for_take(&self.seq.steps);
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
            self.editor.record_at = ui.input(|i| i.time) + self.editor.record.start as f64;
            self.recorder = Some(Recorder::new(record.timing).with_shortcut(
                record.shortcut,
                self.editor.record_start,
                ui.input(|i| record.triggered(i)),
            ));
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
        Ok(take)
    }
    pub(in crate::ui) fn game_recording(&mut self, root: &mut Ui) {
        let Some(mut take) = self.editor.game_take.take() else {
            return;
        };
        let Some(r) = self.recorder.as_mut() else {
            return;
        };
        let ctx = root.ctx().clone();
        let status = take.status();
        let mut end = root.input(|i| {
            i.viewport().close_requested()
                || i.viewport().minimized == Some(true)
                || i.key_pressed(Key::Escape)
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
                    end = true;
                }
            });
        });
        // The indicator is a non-activating viewport. It is present for the
        // entire take and is destroyed as soon as the take finishes.
        if ctx.embed_viewports() {
            end = true;
        } else {
            ctx.show_viewport_immediate(
                ViewportId::from_hash_of("game-take"),
                ViewportBuilder::default()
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
                        end = true;
                    }
                },
            );
        }
        let result = if let Some(error) = self.shortcuts.registry.errors.get(&take.key) {
            Err(anyhow::anyhow!("{error}"))
        } else if end {
            Ok(false)
        } else {
            take.poll(r, &mut self.seq.steps, self.editor.take_movement)
        };
        if matches!(result, Ok(true)) {
            ctx.request_repaint_after(Duration::from_millis(if take.active() { 4 } else { 100 }));
            self.editor.game_take = Some(take);
        } else {
            r.stop(&mut self.seq.steps);
            self.recorder = None;
            self.finish_recording();
            if let Err(e) = result {
                self.info(e.to_string());
            }
            ctx.request_repaint();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Step::*;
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
