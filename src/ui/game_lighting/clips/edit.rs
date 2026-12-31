//! Local animation edits. A preview uses the decoded draft. Only Save or
//! Export publishes a copy, and only the explicit test can light hardware.
use super::*;
use crate::ui::pixels::Pen;
use std::collections::VecDeque;

const HISTORY: usize = 12;

struct Step {
    clip: Arc<Animation>,
    frame: usize,
    dirty: bool,
}

#[derive(Default)]
pub(super) struct Editor {
    pen: Pen,
    undo: VecDeque<Step>,
    redo: Vec<Step>,
    dragging: bool,
    pub dirty: bool,
}

enum Action {
    Paint(Vec<[u8; 3]>),
    Time(Duration),
    Insert(bool),
    Remove,
    Earlier,
    Later,
}

impl Editor {
    fn change(
        &mut self,
        clip: &mut Arc<Animation>,
        frame: &mut usize,
        action: Action,
    ) -> anyhow::Result<()> {
        // Keep one checkpoint per stroke or duration drag. Animation shares
        // all untouched planes, even for large imported keyboard clips.
        let checkpoint = (!self.dragging).then(|| Step {
            clip: clip.clone(),
            frame: *frame,
            dirty: self.dirty,
        });
        let a = Arc::make_mut(clip);
        let i = *frame;
        match action {
            Action::Paint(pixels) => a.paint(i, pixels)?,
            Action::Time(hold) => a.set_source_duration(i, hold)?,
            Action::Insert(duplicate) => {
                a.insert_after(i, duplicate)?;
                *frame += 1;
            }
            Action::Remove => {
                a.remove(i)?;
                *frame = i.min(a.frame_count() - 1);
            }
            Action::Earlier if i > 0 => {
                a.swap_adjacent(i - 1)?;
                *frame -= 1;
            }
            Action::Later if i + 1 < a.frame_count() => {
                a.swap_adjacent(i)?;
                *frame += 1;
            }
            _ => return Ok(()),
        }
        if let Some(step) = checkpoint {
            if self.undo.len() == HISTORY {
                self.undo.pop_front();
            }
            self.undo.push_back(step);
        }
        self.redo.clear();
        self.dirty = true;
        Ok(())
    }

    fn history(&mut self, clip: &mut Arc<Animation>, frame: &mut usize, redo: bool) {
        let Some(step) = (if redo {
            self.redo.pop()
        } else {
            self.undo.pop_back()
        }) else {
            return;
        };
        let current = Step {
            clip: std::mem::replace(clip, step.clip),
            frame: std::mem::replace(frame, step.frame),
            dirty: std::mem::replace(&mut self.dirty, step.dirty),
        };
        if redo {
            self.undo.push_back(current);
        } else {
            self.redo.push(current);
        }
        self.dragging = false;
    }

    pub(super) fn show(
        &mut self,
        ui: &mut Ui,
        clip: &mut Arc<Animation>,
        frame: &mut usize,
    ) -> anyhow::Result<bool> {
        let (_, cols) = clip.dimensions();
        let mut pixels = clip.colors(*frame).unwrap().to_vec();
        self.pen.tools(ui);
        ui.add_space(5.);
        ui.vertical_centered(|ui| self.pen.canvas(ui, &mut pixels, cols));
        let mut action = (pixels != clip.colors(*frame).unwrap()).then_some(Action::Paint(pixels));
        let mut history = None;
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(!self.undo.is_empty(), Button::new(tr("Undo")))
                .clicked()
            {
                history = Some(false);
            }
            if ui
                .add_enabled(!self.redo.is_empty(), Button::new(tr("Redo")))
                .clicked()
            {
                history = Some(true);
            }
            if command(ui, tr("Clear")).clicked()
                && clip.colors(*frame).unwrap().iter().any(|c| *c != [0; 3])
            {
                action = Some(Action::Paint(vec![
                    [0; 3];
                    clip.colors(*frame).unwrap().len()
                ]));
            }
            let mut ms = clip.source_duration(*frame).unwrap().as_secs_f64() * 1000.;
            ui.label(tr("Duration"));
            if ui
                .add(
                    DragValue::new(&mut ms)
                        .range(0.0..=3_600_000.0)
                        .speed(1.)
                        .max_decimals(3)
                        .suffix(" ms"),
                )
                .changed()
                && ms.is_finite()
            {
                action = Some(Action::Time(Duration::from_secs_f64(ms / 1000.)));
            }
        });
        if clip.source_duration(*frame) < clip.frame_duration(*frame) {
            caption(
                ui,
                tr("The file keeps this duration. Playback holds each frame for at least 33 ms."),
            );
        }
        ui.horizontal_wrapped(|ui| {
            for (label, enabled, op) in [
                ("Add frame", true, Action::Insert(false)),
                ("Duplicate", true, Action::Insert(true)),
                ("Earlier", *frame > 0, Action::Earlier),
                ("Later", *frame + 1 < clip.frame_count(), Action::Later),
                ("Delete", clip.frame_count() > 1, Action::Remove),
            ] {
                if ui.add_enabled(enabled, Button::new(tr(label))).clicked() {
                    action = Some(op);
                }
            }
        });
        let down = ui.input(|i| i.pointer.any_down());
        if let Some(redo) = history {
            self.history(clip, frame, redo);
        } else if let Some(action) = action {
            let result = self.change(clip, frame, action);
            self.dragging = down && result.is_ok();
            result?;
        } else {
            self.dragging &= down;
            return Ok(false);
        }
        Ok(true)
    }
}

pub(super) fn new_clip(ui: &mut Ui) -> Option<Selected> {
    let mut create = None;
    ui.menu_button(tr("New"), |ui| {
        for (kind, rows, cols) in Animation::canvases() {
            let title = format!("{}  ·  {cols} × {rows}", kind_name(kind));
            if ui.button(title).clicked() {
                let blank = (Duration::from_millis(100), vec![[0; 3]; rows * cols]);
                let clip = Animation::from_frames(kind, rows, cols, [blank])
                    .expect("supported blank canvas");
                create = Some(Selected::draft(Arc::new(clip), false));
                ui.close();
            }
        }
    });
    create
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_canvas_types_support_undo_and_redo_without_touching_source() -> anyhow::Result<()> {
        for (kind, rows, cols) in Animation::canvases() {
            let mut draft = Arc::new(Animation::from_frames(
                kind,
                rows,
                cols,
                [(Duration::from_millis(100), vec![[17; 3]; rows * cols])],
            )?);
            let original = draft.clone();
            let mut i = 0;
            let mut panel = Editor::default();
            panel.change(&mut draft, &mut i, Action::Insert(true))?;
            panel.change(&mut draft, &mut i, Action::Paint(vec![[1; 3]; rows * cols]))?;
            panel.dragging = true;
            panel.change(&mut draft, &mut i, Action::Paint(vec![[2; 3]; rows * cols]))?;
            panel.dragging = false;
            panel.change(&mut draft, &mut i, Action::Earlier)?;
            assert_eq!(i, 0);
            assert_eq!(draft.colors(i).unwrap()[0], [2; 3]);
            let bytes = draft.encode();
            for _ in 0..3 {
                panel.history(&mut draft, &mut i, false);
            }
            assert_eq!(i, 0);
            assert!(!panel.dirty);
            assert!(Arc::ptr_eq(&draft, &original));
            for _ in 0..3 {
                panel.history(&mut draft, &mut i, true);
            }
            assert_eq!(bytes, draft.encode());
            assert_eq!(draft.frame_count(), 2);
            panel.history(&mut draft, &mut i, false);
            assert_eq!(i, 1);
            panel.change(&mut draft, &mut i, Action::Remove)?;
            assert!(panel.redo.is_empty());
            assert_eq!(draft.encode(), original.encode());
            assert!(panel.change(&mut draft, &mut i, Action::Remove).is_err());
            for _ in 0..(HISTORY * 2) {
                panel.change(&mut draft, &mut i, Action::Insert(true))?;
            }
            assert_eq!(panel.undo.len(), HISTORY);
        }
        Ok(())
    }
}
