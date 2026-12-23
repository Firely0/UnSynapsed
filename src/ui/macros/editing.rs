//! Local timeline operations. Contiguous selections can also be wrapped or retimed.
use super::*;
use crate::catalog::onboard::local::desktop;
use std::ops::Range;
#[cfg(test)]
mod tests;

pub(super) fn name_issue(
    name: &str,
    saved: Option<&str>,
    macros: &[Sequence],
) -> Option<&'static str> {
    if name.trim().is_empty() || name.contains('\0') || name.len() > 99 {
        return Some("Enter a macro name of 1–99 bytes");
    }
    if macros.iter().filter(|m| m.name == name).count() > usize::from(Some(name) == saved) {
        return Some("A different macro already uses this name");
    }
    None
}

pub(super) fn playback(binding: &Binding) -> String {
    let mode = match binding.kind {
        ActionKind::MacroRepeat => trf!("Play {0}×", binding.count),
        ActionKind::MacroQueue => tr("Queue").into(),
        ActionKind::MacroHeld => tr("While held").to_owned(),
        ActionKind::MacroToggle => tr("Toggle").to_owned(),
        ActionKind::Shortcut => return tr("Play in UnSynapsed").to_owned(),
        _ => return tr("Other assignment").to_owned(),
    };
    if binding.value != 0 {
        trf!("{0} · onboard slot {1}", mode, binding.value)
    } else {
        trf!("{0} · local name", mode)
    }
}

#[cfg(test)]
fn write_backup(out: impl std::io::Write, macros: &[Sequence]) -> Result<()> {
    write_organized_backup(out, macros, Default::default())
}
pub(super) fn write_organized_backup(
    out: impl std::io::Write,
    macros: &[Sequence],
    folders: crate::model::folders::Folders,
) -> Result<()> {
    ensure!(
        (1..=4096).contains(&macros.len()),
        "Export 1–4096 macros at a time"
    );
    ensure!(
        macros.iter().all(|m| !m.name.trim().is_empty()
            && m.name.len() <= 99
            && !m.name.contains('\0')
            && m.steps.len() <= 100_000),
        "Export needs a valid name and at most 100,000 events per macro"
    );
    for m in macros {
        m.validate_structure()?;
    }
    Sequence::dependency_order(macros, macros)?;
    folders.validate(macros)?;
    let lib = Library {
        folders,
        macros: macros.to_vec(),
        ..Default::default()
    };
    serde_json::to_writer_pretty(out, &lib)?;
    Ok(())
}

#[derive(Clone, Copy)]
pub(super) enum RowAction {
    Earlier,
    Later,
    Duplicate,
    Delete,
}

#[derive(Default, Clone, Copy, PartialEq)]
pub(super) enum Timing {
    #[default]
    Fixed,
    Random,
    Scale,
    Freeze,
    Remove,
}

pub(super) struct DelayEdit {
    mode: Timing,
    fixed_ms: u32,
    random: [u32; 2],
    percent: u32,
    fill: bool,
}

impl Default for DelayEdit {
    fn default() -> Self {
        Self {
            mode: Timing::Fixed,
            fixed_ms: 100,
            random: [100, 250],
            percent: 100,
            fill: false,
        }
    }
}

impl DelayEdit {
    pub(super) fn for_recording(mode: usize, fixed_ms: u32, random: [u32; 2]) -> Self {
        Self {
            mode: match mode {
                1 => Timing::Fixed,
                2 => Timing::Random,
                _ => Timing::Remove,
            },
            fixed_ms,
            random,
            fill: true,
            ..Default::default()
        }
    }
    pub(super) fn transform(&self, source: &[Step]) -> Vec<Step> {
        let mut seed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .subsec_nanos();
        let [a, b] = self.random;
        let scale = |ms| {
            ((u64::from(ms) * u64::from(self.percent) + 50) / 100).min(u64::from(u32::MAX)) as u32
        };
        let mut next = |lo: u32, hi: Option<u32>| match self.mode {
            Timing::Fixed => Step::Delay(self.fixed_ms),
            Timing::Random => Step::RandomDelay(a.min(b), a.max(b)),
            Timing::Scale => match hi {
                Some(hi) => Step::RandomDelay(scale(lo).min(5000), scale(hi).min(5000)),
                None => Step::Delay(scale(lo)),
            },
            Timing::Freeze => {
                // Sample each range independently, leaving literal delays alone.
                let Some(hi) = hi else { return Step::Delay(lo) };
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                let offset = u64::from(seed) % (u64::from(lo.abs_diff(hi)) + 1);
                Step::Delay(lo.min(hi) + offset as u32)
            }
            Timing::Remove => unreachable!(),
        };
        let fill = self.fill && matches!(self.mode, Timing::Fixed | Timing::Random);
        let mut out = Vec::with_capacity(source.len());
        let mut previous_event = false;
        for step in source {
            if matches!(step, Step::Part(_) | Step::LoopStart(_) | Step::LoopEnd) {
                out.push(step.clone());
                previous_event = false;
            } else if let Step::Delay(ms) | Step::RandomDelay(ms, _) = step {
                if self.mode != Timing::Remove {
                    let hi = if let Step::RandomDelay(_, hi) = *step {
                        Some(hi)
                    } else {
                        None
                    };
                    out.push(next(*ms, hi));
                }
                previous_event = false;
            } else {
                if fill && previous_event {
                    out.push(next(0, None));
                }
                out.push(step.clone());
                previous_event = true;
            }
        }
        out
    }
}

impl Editor {
    pub(super) fn clear_selection(&mut self) {
        self.row = None;
        self.anchor = None;
        self.all = false;
        self.drag = None;
        self.extra.clear();
        self.inline = None;
        self.focus_input = false;
        self.capture_key = false;
        self.show_properties = false;
    }
    pub(super) fn selection(&self, count: usize) -> Option<Range<usize>> {
        if self.all {
            return (count != 0).then_some(0..count);
        }
        if !self.extra.is_empty() {
            return None;
        }
        let row = self.row.filter(|&i| i < count)?;
        let start = self.anchor.filter(|&i| i < count).unwrap_or(row);
        Some(start.min(row)..start.max(row) + 1)
    }
    pub(super) fn set_range(&mut self, r: Range<usize>) {
        self.clear_selection();
        if !r.is_empty() {
            self.row = Some(r.end - 1);
            if r.len() > 1 {
                self.anchor = Some(r.start);
                self.show_properties = true;
            }
        }
        self.reveal = true;
    }
    pub(super) fn click_row(&mut self, index: usize, extend: bool, count: usize) {
        if extend && let Some(row) = self.row {
            self.extra.clear();
            self.inline = None;
            self.capture_key = false;
            self.anchor.get_or_insert(row);
            self.row = Some(index);
            self.all = false;
            self.show_properties = true;
        } else {
            let mut rows = self.indices(count);
            if !rows.insert(index) {
                rows.remove(&index);
            }
            self.select_rows(rows);
        }
        self.reveal = false;
    }
}

impl App {
    // Validating a nested timeline can expand thousands of actions. Reuse
    // the result until a row changes or a saved dependency is replaced.
    pub(super) fn playback_summary(&mut self) -> String {
        if let Some((draft, status, _)) = &self.editor.playback_summary
            && *draft == self.seq
        {
            return status.clone();
        }
        let library = &self.library.macros;
        let status = match self.seq.encode_in(library) {
            Ok(bytes) => trf!("Onboard format · {0} bytes", bytes.len()),
            Err(_) => match desktop::check_draft(&self.seq, library) {
                Ok(()) => {
                    tr("Local playback · Assign the saved macro in Key Binds or App Shortcuts.")
                        .into()
                }
                Err(issue) => trf!("Draft only · {0}", notice(issue.to_string())),
            },
        };
        let can_hold = desktop::held_chord(&self.seq).is_some();
        self.editor.playback_summary = Some((self.seq.clone(), status.clone(), can_hold));
        status
    }

    /// Return the previous draft so the caller can group the edit into its
    /// undo history. Saving and assigning still require separate reviews.
    pub(super) fn hold_action(&mut self, ui: &mut Ui) -> Option<Sequence> {
        if self.recorder.is_some() || self.editor.loading || self.load_error.is_some() {
            return None;
        }
        self.playback_summary();
        if !matches!(self.editor.playback_summary, Some((_, _, true))) {
            return None;
        }
        if !command(ui, tr("Hold until release"))
            .on_hover_text(tr("Hold all keys and buttons in this macro until you release the assigned control. Requires UnSynapsed."))
            .clicked()
        {
            return None;
        }
        let held = desktop::held_chord(&self.seq)?;
        self.editor.clear_selection();
        self.editor.phase = Default::default();
        self.editor.reveal = true;
        self.editor.view = 0;
        Some(std::mem::replace(&mut self.seq, held))
    }

    pub(super) fn local_status(&mut self, ui: &mut Ui) {
        ui.add_space(6.);
        Frame::new()
            .fill(PANEL)
            .corner_radius(5)
            .inner_margin(12)
            .show(ui, |ui| {
                ui.set_width(226.);
                overline(
                    ui,
                    if self.dirty() {
                        tr("UNSAVED CHANGES")
                    } else if self.editor.saved.is_some() {
                        tr("SAVED LOCALLY")
                    } else {
                        tr("LOCAL DRAFT")
                    },
                );
                let (_, count) = self.editor.action_counts(&self.seq.steps);
                let delays = self
                    .seq
                    .steps
                    .iter()
                    .filter(|s| matches!(s, Step::Delay(_) | Step::RandomDelay(..)))
                    .count();
                caption(ui, trf!("{0} events · {1} delays", count, delays));
                if let Some(issue) = &self.load_error {
                    caption(ui, notice(issue));
                } else if count > 0 {
                    caption(ui, self.playback_summary());
                    let save = self.dirty() || self.editor.saved.is_none();
                    if self.recorder.is_none()
                        && !self.editor.loading
                        && command(
                            ui,
                            if save {
                                tr("Save and assign…")
                            } else {
                                tr("Assign to device…")
                            },
                        )
                        .clicked()
                    {
                        if save && let Err(e) = self.save_current() {
                            self.info(format!("Could not save this macro. {e:#}"));
                        } else if !self.macro_update_open() {
                            self.remember_location();
                            self.editor.view = 1;
                            self.editor.start_binding = Some(BindingStart::PickDevice);
                        }
                    }
                    if !self.editor.show_properties
                        && let Some(before) = self.hold_action(ui)
                    {
                        self.editor.remember(before);
                        return;
                    }
                }
                if count > 0 {
                    if count > 1
                        && (delays > 0 || !matches!(self.seq.steps.first(), Some(Step::Part(_))))
                        && command(ui, tr("Edit all delays")).clicked()
                    {
                        self.editor.clear_selection();
                        self.editor.all = true;
                        self.editor.show_properties = true;
                    }
                    if count > 1 {
                        caption(
                            ui,
                            tr("Click an event, then Shift-click another to edit a range."),
                        );
                    }
                }
            });
    }

    pub(super) fn row_actions(&mut self, ui: &mut Ui) {
        let count = self.seq.steps.len();
        let (n, total) = self.editor.action_counts(&self.seq.steps);
        if n > 0 {
            let first = self.editor.selected(0);
            let last = self.editor.selected(count.saturating_sub(1));
            if n > 1 {
                caption(ui, trf!("{0} selected", n));
            }
            ui.horizontal_wrapped(|ui| {
                for (action, label, enabled) in [
                    (RowAction::Earlier, tr("Up"), !first),
                    (RowAction::Later, tr("Down"), !last),
                    (RowAction::Duplicate, tr("Duplicate"), count + n <= 100_000),
                    (RowAction::Delete, tr("Remove"), true),
                ] {
                    if ui
                        .add_enabled(enabled, Raised(Button::new(label), false))
                        .clicked()
                    {
                        if matches!(action, RowAction::Delete) && n == total {
                            self.ask(Intent::Clear);
                        } else {
                            self.editor.row_action(&mut self.seq.steps, action);
                        }
                    }
                }
            });
        }
        if total > 0 && !self.editor.all && small(ui, tr("Clear timeline…")).clicked() {
            self.ask(Intent::Clear);
        }
    }

    pub(super) fn delay_tools(&mut self, ui: &mut Ui) {
        let Some(range) = self.editor.selection(self.seq.steps.len()) else {
            return;
        };
        if range.len() < 2 {
            return;
        }
        let selected = &self.seq.steps[range.clone()];
        let gaps = selected
            .iter()
            .filter(|s| matches!(s, Step::Delay(_) | Step::RandomDelay(..)))
            .count();
        ui.separator();
        overline(ui, tr("DELAY SETTINGS"));
        caption(ui, trf!("{0} delays in selection", gaps));
        let settings = &mut self.editor.delay_edit;
        ui.horizontal_wrapped(|ui| {
            for (mode, name) in [
                (Timing::Fixed, tr("Fixed")),
                (Timing::Random, tr("Random")),
                (Timing::Scale, tr("Scale")),
                (Timing::Freeze, tr("Freeze")),
                (Timing::Remove, tr("Remove")),
            ] {
                ui.selectable_value(&mut settings.mode, mode, name);
            }
        });
        match settings.mode {
            Timing::Fixed => {
                ui.add(
                    DragValue::new(&mut settings.fixed_ms)
                        .range(1..=60000)
                        .suffix(" ms"),
                );
            }
            Timing::Random => {
                ui.horizontal_wrapped(|ui| {
                    let [lo, hi] = &mut settings.random;
                    ui.add(DragValue::new(lo).range(0..=5000).suffix(" ms"));
                    ui.label(tr("to"));
                    ui.add(DragValue::new(hi).range(0..=5000).suffix(" ms"));
                });
                caption(
                    ui,
                    tr(
                        "Each playback picks a fresh delay from the range. Use Freeze to prepare fixed timings for the device.",
                    ),
                );
            }
            Timing::Freeze => {
                caption(
                    ui,
                    tr(
                        "Pick a fixed time for each randomized delay. Regular delays stay unchanged.",
                    ),
                );
            }
            Timing::Scale => {
                ui.add(
                    DragValue::new(&mut settings.percent)
                        .range(1..=1000)
                        .suffix(tr("% of original")),
                );
            }
            Timing::Remove => {
                caption(ui, tr("Remove only delay events from this selection."));
            }
        }
        let can_fill = matches!(settings.mode, Timing::Fixed | Timing::Random);
        if can_fill {
            ui.checkbox(&mut settings.fill, tr("Also add missing delays"));
        }
        let enabled = if settings.mode == Timing::Freeze {
            selected.iter().any(|s| matches!(s, Step::RandomDelay(..)))
        } else {
            gaps > 0 || (can_fill && settings.fill)
        };
        if primary(ui, tr("Apply to selection"), enabled) {
            let new = settings.transform(selected);
            if crate::bindings::motion::size(&self.seq.steps)
                - crate::bindings::motion::size(selected)
                + crate::bindings::motion::size(&new)
                > 100_000
            {
                self.msg = "Too many events for a portable draft".into();
                return;
            }
            let result = range.start..range.start + new.len();
            self.seq.steps.splice(range, new);
            self.editor.set_range(result);
        }
        ui.separator();
    }
}
