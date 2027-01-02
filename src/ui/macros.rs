//! Local macro workspace. Editing, recording and importing never write to the mouse.
use super::*;
use crate::recorder::Movement;
use crate::synapse;
use anyhow::{Context as _, Result, ensure};
use std::path::PathBuf;
mod commands;
use commands::Commands;
mod editing;
mod events;
mod export;
mod folders;
mod hand;
#[cfg(test)]
mod interaction_tests;
mod key_binds;
mod motion;
pub(super) mod on_the_fly;
mod phases;
mod properties;
mod record_options;
mod recording;
mod routes;
mod storage;
mod switches;
mod updates;
use crate::bindings::parts::{self, Layout as MacroLayout};
mod timeline;
use editing::{DelayEdit, RowAction};
use events::{Drag, Tool};
use std::collections::BTreeSet;

pub(super) fn button_label(model: &Model, key: u16) -> String {
    let number = key as u8;
    for &(base, n) in model.plates {
        if (base..base + n).contains(&number) {
            return trf!("{0}-button plate · {1}", n, plates::label(base, n, number));
        }
    }
    model
        .buttons
        .iter()
        .find(|p| p.0 == number)
        .map_or_else(|| trf!("Button {0}", number), |p| tr(p.1).to_owned())
}

/// Editor preferences only. Restoring them cannot start or arm a recording.
#[derive(Clone, Copy, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(default)]
pub(super) struct RecordSettings {
    start: u8,
    pub(super) timing: usize,
    fixed_ms: u32,
    random: [u32; 2],
    pub(super) shortcut: Option<crate::hotkeys::Chord>,
    pub(super) tracking: Movement,
    bind_after_record: bool,
    sort: folders::Sort,
}
impl Default for RecordSettings {
    fn default() -> Self {
        Self {
            start: 0,
            timing: 0,
            fixed_ms: 200,
            random: [200, 500],
            shortcut: None,
            tracking: Movement::Off,
            bind_after_record: false,
            sort: Default::default(),
        }
    }
}
impl RecordSettings {
    fn for_take(mut self, steps: &[Step]) -> Self {
        if matches!(steps.first(), Some(Step::Part(_))) {
            self.timing = 3;
            self.tracking = Movement::Off;
        }
        self
    }
    pub(super) fn is_default(&self) -> bool {
        self == &Self::default()
    }
    pub(super) fn valid(self) -> bool {
        self.start <= 5
            && self.timing <= 3
            && self.fixed_ms <= 999_999
            && self.random.into_iter().all(|ms| ms <= 5000)
            && self.shortcut.is_none_or(Self::usable)
    }
    fn usable(chord: crate::hotkeys::Chord) -> bool {
        let crate::hotkeys::Chord { usage, mods } = chord;
        if mods >= 16
            || !matches!(usage, 4..=115)
            || matches!(usage, 41 | 42 | 69 | 76)
            || crate::bindings::key_name(usage) == "?"
        {
            return false;
        }
        // Keep editor and system shortcuts available, even with Shift.
        let command = if cfg!(target_os = "macos") { 8 } else { 1 };
        !((mods & command != 0 && matches!(usage, 4 | 6 | 7 | 20 | 22 | 25 | 26 | 27 | 28 | 29))
            || (mods & 4 != 0 && usage == 61))
    }
}

fn record_pressed(input: &InputState, key: Option<crate::hotkeys::Chord>) -> bool {
    key.is_some_and(|c| keyboard::capture(input) == Some((c.usage, c.mods)))
}

pub(super) fn record_conflict_warning(key: crate::hotkeys::Chord) -> String {
    trf!(
        "{0} already has an action in App Shortcuts. Choose a free recording key.",
        key.label()
    )
}

#[derive(Default)]
pub(super) struct Editor {
    pub(super) record: RecordSettings,
    pub(super) store_record: bool,
    shortcut_warning: bool,
    shortcut_conflict: Option<crate::hotkeys::Chord>,
    undo: Vec<Sequence>,
    redo: Vec<Sequence>,
    all: bool,
    show_properties: bool,
    extra: BTreeSet<usize>,
    clipboard: Vec<Step>,
    inline: Option<usize>,
    input: String,
    focus_input: bool,
    launch_web: bool,
    capture_key: bool,
    phase: phases::State,
    pub(super) record_at: Option<f64>,
    pub(super) take_movement: Movement,
    pub(super) listening: bool,
    game_name: Option<String>,
    game_keys: Vec<u8>,
    game_scroll: bool,
    #[cfg(target_os = "linux")]
    game_sources: crate::catalog::onboard::local::physical::record::Sources,
    pub(super) game_take: Option<crate::recorder::game::Take>,
    original: Sequence,
    pub(super) playback_summary: Option<(Sequence, routes::Review)>,
    saved: Option<String>,
    pending: Option<Intent>,
    rename: Option<String>,
    drag: Option<Drag>,
    search: String,
    organization: folders::Organization,
    row: Option<usize>,
    anchor: Option<usize>,
    delay_edit: DelayEdit,
    reveal: bool,

    pub(super) view: usize,
    start_binding: Option<BindingStart>,
    pub(super) armed: Option<on_the_fly::Armed>,
    take_target: Option<on_the_fly::Target>,
    record_start: usize,
    pub(super) import_open: bool,
    libraries: imports::Libraries,
    files: file_browser::Browser,
    path: String,
    report: String,
    xml_review: Option<Box<export::Review>>,
    pub(super) storage: Option<storage::Request>,
    updates: updates::Changes,
    pub(super) onboard: Option<u16>,
    pub(super) loading: bool,
}

#[derive(Clone, Copy)]
enum LibraryAction {
    Duplicate,
    Rename,
    Remove,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SelectionCommand {
    Cut,
    Copy,
    Paste,
    Duplicate,
    Delete,
    SelectAll,
}

enum BindingStart {
    PickDevice,
    Recorded,
}

enum Intent {
    Reload,
    AssignTake,
    Library(usize, LibraryAction),
    Close,
    New,
    InFolder(crate::model::folders::Folder),
    Load(usize),
    Device(u16),
    Remove,
    Clear,
}

impl Editor {
    // A zero ID in a saved profile links to the local sequence by name.
    // An explicit onboard ID must match the selected copy, even when two
    // onboard sequences have the same name and different events.
    fn matches_slot(&self, id: u16) -> bool {
        id == 0 || self.onboard.is_none_or(|slot| slot == id)
    }

    fn remember(&mut self, seq: Sequence) {
        if self.undo.len() == 64 {
            self.undo.remove(0);
        }
        self.undo.push(seq);
        self.redo.clear();
    }
    fn undo_redo(&mut self, seq: &mut Sequence, redo: bool) {
        let (from, to) = if redo {
            (&mut self.redo, &mut self.undo)
        } else {
            (&mut self.undo, &mut self.redo)
        };
        if let Some(prev) = from.pop() {
            to.push(std::mem::replace(seq, prev));
            self.clear_selection();
            self.phase.closed = [false; 3];
            self.reveal = true;
        }
    }
    // A sequence separates *presses*. Inserting via the tray, a take or
    // the clipboard inside a loop must keep that loop in one press.
    fn prepare_insert(steps: &[Step], at: &mut usize, incoming: &mut Vec<Step>) {
        let marker = Step::Part(MacroPart::Sequence);
        if steps.first() != Some(&marker) {
            incoming.retain(|s| *s != marker);
            if matches!(steps.first(), Some(Step::Part(_))) {
                *at = (*at).max(1);
            }
            return;
        }
        let inside = steps[..*at]
            .iter()
            .rev()
            .take_while(|s| **s != marker)
            .fold(0_i32, |depth, step| match step {
                Step::LoopStart(_) => depth + 1,
                Step::LoopEnd => depth - 1,
                _ => depth,
            })
            > 0;
        if inside {
            incoming.retain(|s| *s != marker);
        } else if steps.len() == 1 {
            *at = 1;
            if incoming.first() == Some(&marker) {
                incoming.remove(0);
            }
        } else if !incoming.is_empty() {
            while *at < steps.len() && steps[*at] != marker {
                *at += 1;
            }
            if incoming.first() != Some(&marker) {
                incoming.insert(0, marker);
            }
        }
    }
    fn insert_steps(&mut self, seq: &mut Sequence, mut steps: Vec<Step>) {
        let mut at = self.take_gap(&seq.steps);
        Self::prepare_insert(&seq.steps, &mut at, &mut steps);
        self.insert_at_gap(seq, at, steps);
    }
    fn select(&mut self, seq: &Sequence, saved: bool) {
        self.phase = Default::default();
        self.undo.clear();
        self.redo.clear();
        self.clear_selection();
        self.show_properties = false;
        self.original = seq.clone();
        self.organization.destination.clear();
        self.start_binding = None;
        self.take_target = None;
        self.saved = saved.then(|| seq.name.clone());
        self.reveal = true;
        self.onboard = None;
    }
}

impl App {
    pub(super) fn configure_macro(&mut self, name: Option<String>) {
        if self.defer_assignment(assignment::Leave::ConfigureMacro(name.clone())) {
            return;
        }
        self.go(Screen::Macro);
        self.editor.view = 0;
        if let Some(name) = name
            && self.editor.saved.as_deref() != Some(&name)
            && let Some(i) = self.library.macros.iter().position(|m| m.name == name)
        {
            self.ask(Intent::Load(i));
        }
    }
    fn empty_macro() -> Sequence {
        Sequence {
            name: tr("New macro").to_owned(),
            steps: Vec::new(),
        }
    }

    /// The first empty editor can already be open when the user chooses a
    /// language during setup. Leave saved names and in-progress edits alone.
    pub(super) fn translate_empty_macro(&mut self, language: Language) {
        if self.editor.saved.is_none()
            && self.editor.onboard.is_none()
            && self.editor.rename.is_none()
            && self.editor.undo.is_empty()
            && self.editor.redo.is_empty()
            && self.recorder.is_none()
            && !self.dirty()
            && self.seq == Self::empty_macro()
        {
            self.seq.name = language.text("New macro").to_owned();
            self.editor.original.name.clone_from(&self.seq.name);
        }
    }

    pub(super) fn first_macro(&mut self) {
        if let Some(first) = self
            .library
            .macros
            .iter()
            .min_by_key(|s| s.name.to_lowercase())
        {
            self.open_sequence(first.clone(), true);
        } else if self.seq == Sequence::default() && self.editor.saved.is_none() && !self.dirty() {
            self.open_sequence(Self::empty_macro(), false);
        }
    }
    pub(super) fn open_sequence(&mut self, seq: Sequence, saved: bool) {
        self.editor.record.timing = if saved {
            self.library.folders.delay_mode(&seq.name) as usize
        } else {
            0
        };
        self.editor.select(&seq, saved);
        self.seq = seq;
    }
    pub(super) fn dirty(&self) -> bool {
        self.editor.original != self.seq
            || (self.editor.saved.is_none()
                && self.editor.onboard.is_none()
                && !self.seq.steps.is_empty())
    }
    pub(super) fn commit_library(&mut self, mut lib: Library) -> Result<()> {
        ensure!(
            self.load_error.is_none(),
            "Resolve the local library error before saving"
        );
        let model = route(self.pid).model;
        lib.retire_switches();
        lib.folders.record_new(&self.library, &lib.macros);
        crate::game_input::quick::Keyboard::initialize_devices(&self.library, &mut lib);
        self.preserve_local_playback(&lib)?;
        lib.save(model, &self.library)?;
        self.install_library_edit(lib);
        Ok(())
    }
    pub(in crate::ui) fn install_library_edit(&mut self, lib: Library) {
        if self.library.macros != lib.macros {
            self.macro_library_changed();
        }
        self.library = lib;
        self.recheck_game_returns();
        self.review_changed_links();
    }
    pub(in crate::ui) fn reload_renamed_switches(&mut self, before: &Library) {
        if let Some(name) = &self.editor.saved
            && !self.dirty()
            && before.macros.contains(&self.seq)
            && let Some(updated) = self.library.macros.iter().find(|m| &m.name == name)
            && updated != &self.seq
        {
            self.open_sequence(updated.clone(), true);
        }
    }
    fn staged_macro(&self) -> Result<Library> {
        if let Some(issue) = editing::name_issue(
            &self.seq.name,
            self.editor.saved.as_deref(),
            &self.library.macros,
        ) {
            anyhow::bail!(issue);
        }
        let mut next = self.library.clone();
        let old = self
            .editor
            .saved
            .as_ref()
            .and_then(|old| next.macros.iter().position(|m| &m.name == old));
        ensure!(
            self.editor.saved.is_none() || old.is_some(),
            "The saved macro no longer exists. Reopen the library."
        );
        if let Some(i) = old {
            let before = &next.macros[i].name;
            for p in &mut next.profiles {
                p.rename_local(before, &self.seq.name);
            }
            for profiles in next.products.values_mut() {
                profiles.rename_macro(before, &self.seq.name);
            }
            let old_name = before.clone();
            next.macros[i] = self.seq.clone();
            if old_name != self.seq.name {
                next.folders.delay_modes.remove(&old_name);
                if let Some(date) = next.folders.created.remove(&old_name) {
                    next.folders.created.insert(self.seq.name.clone(), date);
                }
                if let Some(p) = next.folders.entries.remove(&old_name) {
                    next.folders.entries.insert(self.seq.name.clone(), p);
                }
                for (idx, m) in next.macros.iter_mut().enumerate() {
                    if idx != i {
                        for step in &mut m.steps {
                            if let Step::Macro(name) = step
                                && *name == old_name
                            {
                                name.clone_from(&self.seq.name);
                            }
                        }
                    }
                }
            }
        } else {
            next.folders
                .place(&self.seq.name, &self.editor.organization.destination)?;
            next.macros.push(self.seq.clone())
        }
        next.folders
            .set_delay_mode(&self.seq.name, self.editor.record.timing as u8);
        Sequence::dependency_order([&self.seq], &next.macros)?;
        Ok(next)
    }
    fn save_current(&mut self) -> Result<()> {
        let next = self.staged_macro()?;
        let changes = updates::Changes::between(
            &self.library,
            &next,
            self.editor.saved.as_deref(),
            &self.seq.name,
        );
        self.commit_library(next)?;
        self.editor.updates = changes;
        if let Some(old) = self.editor.saved.clone() {
            self.follow_macro_name(&old, &self.seq.name.clone());
            let old = &old;
            self.p.rename_local(old, &self.seq.name);
            if self.local_macro.as_ref() == Some(old) {
                self.local_macro = Some(self.seq.name.clone());
            }
        }
        self.editor.original = self.seq.clone();
        self.editor.saved = Some(self.seq.name.clone());
        self.editor.search.clear();
        self.editor.view = 0;
        self.editor.onboard = None;
        self.msg = format!("Saved “{}” locally", self.seq.name);
        Ok(())
    }
    fn unique_name(&self, base: &str) -> String {
        let mut stem = base.to_string();
        while stem.len() > 82 {
            stem.pop();
        }
        let mut name = stem.clone();
        let mut i = 1;
        while self.library.macros.iter().any(|v| v.name == name) || self.seq.name == name {
            name = format!("{stem} ({i})");
            i += 1;
        }
        name
    }
    fn ask(&mut self, action: Intent) {
        if self.dirty() || matches!(action, Intent::Remove | Intent::Clear) {
            self.editor.pending = Some(action);
        } else {
            self.execute(action);
        }
    }
    pub(super) fn refresh_macros(&mut self) {
        if self.recorder.is_some()
            || self.editor.game_take.is_some()
            || self.editor.pending.is_some()
            || self.editor.loading
        {
            return;
        }
        self.ask(Intent::Reload);
    }
    fn reload_macros(&mut self, loaded: Result<Library>) -> Result<()> {
        let loaded = loaded?;
        // A macro refresh cannot activate a changed profile or replace the
        // device editor's baseline. Leave the current draft open on conflict.
        let current = &self.library;
        let compatible = loaded.stored_slots == current.stored_slots
            && loaded.onboard == current.onboard
            && loaded.products == current.products
            && loaded.selected == current.selected
            && loaded.profiles == current.profiles;
        ensure!(
            compatible,
            "Profiles changed outside UnSynapsed. Reopen the app to load them together."
        );
        self.set_library(Ok(loaded));
        if let Some(id) = self.editor.onboard {
            if self.online {
                self.send(Job::Import(id));
                return Ok(());
            }
            self.msg = "Device offline. Showing the local library.".into();
        }
        let target = self
            .editor
            .saved
            .as_ref()
            .and_then(|name| self.library.macros.iter().find(|s| &s.name == name))
            .or_else(|| {
                self.library
                    .macros
                    .iter()
                    .min_by_key(|s| s.name.to_lowercase())
            })
            .cloned();
        let saved = target.is_some();
        self.open_sequence(target.unwrap_or_else(Self::empty_macro), saved);
        self.editor.search.clear();
        self.editor.drag = None;
        Ok(())
    }
    fn execute(&mut self, action: Intent) {
        match action {
            Intent::Close => {}
            Intent::AssignTake => {
                if self.editor.view != 1 {
                    self.remember_location();
                }
                self.editor.view = 1;
                self.editor.start_binding = Some(BindingStart::Recorded);
            }
            Intent::Reload => {
                if let Err(error) = self.reload_macros(Library::load(route(self.pid).model)) {
                    self.info(format!(
                        "Could not refresh the macro library. Your edits are still open. {error:#}"
                    ));
                }
            }
            Intent::Library(index, operation) => {
                let Some(m) = self.library.macros.get(index).cloned() else {
                    return;
                };
                if matches!(operation, LibraryAction::Duplicate) {
                    let parent = self
                        .library
                        .folders
                        .entries
                        .get(&m.name)
                        .cloned()
                        .unwrap_or_default();
                    let timing = self.library.folders.delay_mode(&m.name);
                    self.open_sequence(
                        Sequence {
                            name: self.unique_name(&m.name),
                            steps: m.steps,
                        },
                        false,
                    );
                    self.editor.record.timing = timing as usize;
                    self.editor.organization.destination = parent;
                } else {
                    self.open_sequence(m, true);
                }
                if matches!(operation, LibraryAction::Remove) {
                    self.ask(Intent::Remove);
                } else {
                    self.editor.rename = Some(self.seq.name.clone());
                }
            }
            Intent::InFolder(folder) => {
                self.execute(Intent::New);
                self.editor.organization.destination = folder;
            }
            Intent::New => {
                self.open_sequence(
                    Sequence {
                        name: (1..)
                            .map(|i| trf!("Macro {0}", i))
                            .find(|n| {
                                self.seq.name != *n
                                    && !self.library.macros.iter().any(|m| m.name == *n)
                            })
                            .unwrap(),
                        steps: vec![],
                    },
                    false,
                );
                self.editor.rename = Some(self.seq.name.clone());
                self.editor.view = 0;
            }
            Intent::Load(i) => {
                if let Some(m) = self.library.macros.get(i) {
                    self.open_sequence(m.clone(), true);
                }
            }
            Intent::Device(id) => {
                self.send(Job::Import(id));
            }
            Intent::Remove => {
                let Some(name) = self.editor.saved.as_deref() else {
                    return;
                };
                if let Some(reason) = self.macro_blocker(name) {
                    self.info(reason);
                    return;
                }
                let mut next = self.library.clone();
                next.macros.retain(|m| m.name != name);
                next.folders.entries.remove(name);
                next.folders.created.remove(name);
                next.folders.delay_modes.remove(name);
                match self.commit_library(next) {
                    Ok(()) => {
                        if self.local_macro.is_some() && self.local_macro == self.editor.saved {
                            self.local_macro = None;
                        }
                        self.open_sequence(Sequence::default(), false);
                        self.first_macro();
                        self.msg = "Removed the local copy. Device settings are unchanged.".into();
                    }
                    Err(e) => self.info(format!("Could not delete this macro. {e:#}")),
                }
            }
            Intent::Clear => {
                self.editor.remember(self.seq.clone());
                self.editor.clear_selection();
                let kind = parts::layout(&self.seq.steps).unwrap_or(MacroLayout::Standard);
                self.seq.steps = kind.initial();
                self.editor.phase = Default::default();
            }
        }
    }

    pub(super) fn import_paths(&mut self, paths: &[PathBuf]) {
        if self.editor.pending.is_some() {
            return;
        }
        self.import_source(imports::Source::Macros(paths.to_vec()));
    }
    pub(super) fn macro_imported(&mut self, first: usize, report: String) {
        if !self.dirty()
            && let Some(s) = self.library.macros.get(first)
        {
            self.open_sequence(s.clone(), true);
        }
        self.editor.view = 0;
        self.editor.search.clear();
        self.editor.report = report;
        self.editor.import_open = true;
    }

    pub(super) fn confirm_macro_exit(&mut self) {
        self.editor.pending = Some(Intent::Close);
    }

    pub(super) fn confirming_macro_exit(&self) -> bool {
        matches!(self.editor.pending, Some(Intent::Close))
    }

    pub(super) fn macro_dialog(&mut self, ctx: &Context) {
        if self.folder_dialog(ctx) {
            return;
        }
        if let Some(action) = self.editor.pending.as_ref() {
            let (title, message, accept) = match action {
                Intent::AssignTake => (
                    tr("Assign this recording?"),
                    tr(
                        "Save the macro locally and choose the device, profile and key. You can review the assignment in Customize.",
                    ),
                    "",
                ),
                Intent::Reload => (
                    tr("Unsaved macro changes"),
                    tr("Save the macro locally before refreshing the library?"),
                    tr("Discard and refresh"),
                ),
                Intent::Close => (
                    tr("Unsaved macro changes"),
                    tr("Save the macro locally before closing UnSynapsed?"),
                    tr("Discard and close"),
                ),
                Intent::Clear => (
                    tr("Clear all events?"),
                    tr("Save afterwards to update the local macro."),
                    tr("Clear"),
                ),
                Intent::Remove => (
                    tr("Delete the saved macro?"),
                    tr(
                        "This removes the local copy and its unsaved edits. Your devices stay unchanged.",
                    ),
                    tr("Delete"),
                ),
                _ => (
                    tr("Unsaved macro changes"),
                    tr("Save the macro locally before switching?"),
                    tr("Discard"),
                ),
            };
            let mut answer = None;
            let mut save = false;
            let can_save = !matches!(action, Intent::Clear | Intent::Remove);
            let modal = Modal::new(Id::new("discard-macro")).show(ctx, |ui| {
                ui.set_width(430.);
                heading(ui, title);
                ui.label(message);
                if matches!(action, Intent::AssignTake)
                    && let Some(target) = &mut self.editor.take_target
                {
                    target.choose(ui);
                }
                caption(
                    ui,
                    trf!("{0} · {1} events", self.seq.name, self.seq.steps.len()),
                );
                if can_save && let Some(error) = &self.load_error {
                    ui.colored_label(Color32::LIGHT_RED, notice(error));
                }
                ui.horizontal_wrapped(|ui| {
                    if command(ui, tr("Cancel")).clicked() {
                        answer = Some(false)
                    }
                    if !accept.is_empty() && command(ui, accept).clicked() {
                        answer = Some(true)
                    }
                    let save_label = if matches!(action, Intent::AssignTake) {
                        tr("Save and assign")
                    } else {
                        tr("Save locally")
                    };
                    if can_save && primary(ui, save_label, self.load_error.is_none()) {
                        save = true;
                        answer = Some(true);
                    }
                });
            });
            if modal.should_close() {
                answer = Some(false);
            }
            if answer == Some(false) {
                self.editor.take_target = None;
            }
            if let Some(yes) = answer
                && let Some(action) = self.editor.pending.take()
                && yes
            {
                if save && let Err(e) = self.save_current() {
                    self.info(format!(
                        "Could not save this macro. Your changes are still open. {e:#}"
                    ));
                    return;
                }
                if matches!(action, Intent::Close) {
                    self.exit_after_macros(ctx);
                } else {
                    self.execute(action)
                }
            }
        } else if let Some(name) = &mut self.editor.rename {
            let out = Modal::new(Id::new("rename")).show(ctx, |ui| {
                ui.set_width(320.);
                heading(ui, tr("Macro name"));
                let field = ui.add(TextEdit::singleline(name).desired_width(312.));
                if !field.has_focus() {
                    field.request_focus();
                }
                let error = editing::name_issue(
                    name.trim(),
                    self.editor.saved.as_deref(),
                    &self.library.macros,
                );
                if let Some(issue) = error {
                    caption(ui, notice(issue));
                } else {
                    caption(
                        ui,
                        trf!(
                            "{0} of 99 bytes · Save to update local assignments.",
                            name.len()
                        ),
                    );
                }
                let mut done = None;
                ui.horizontal(|ui| {
                    if command(ui, tr("Cancel")).clicked() {
                        done = Some(false);
                    }
                    if primary(ui, tr("OK"), error.is_none())
                        || (error.is_none() && ui.input(|i| i.key_pressed(Key::Enter)))
                    {
                        done = Some(true);
                    }
                });
                done
            });
            if out.should_close() || out.inner.is_some() {
                let name = self
                    .editor
                    .rename
                    .take()
                    .unwrap_or_default()
                    .trim()
                    .to_owned();
                if out.inner == Some(true) && !name.trim().is_empty() && name != self.seq.name {
                    self.editor.remember(self.seq.clone());
                    self.seq.name = name;
                }
            }
        } else if self.editor.import_open {
            let modal = Modal::new(Id::new("macro-files")).show(ctx, |ui| {
                ui.set_width((ctx.content_rect().width() - 84.).clamp(270., 495.));
                heading(ui, tr("Import & export macros"));
                ScrollArea::vertical().max_height((ctx.content_rect().height() - 155.).max(145.)).auto_shrink([false, true]).show(ui, |ui| {
                    if self.editor.xml_review.is_some() {
                        self.xml_confirmation(ui);
                        return;
                    }
                    ui.label(tr("Review an installed macro library"));
                    if let Some(source) = self.editor.libraries.choose(ui, None) {
                        self.editor.files.close();
                        self.import_paths(&source.paths);
                    }
                    ui.add_space(8.);
                    ui.label(tr("Or choose a file or folder"));
                    caption(ui, tr("UnSynapsed, Synapse 2–4, Logitech, Corsair, SteelSeries, ROCCAT, Swarm II and Glorious CORE"));
                    self.editor.files.import_row(ui, &mut self.editor.path);
                    if command(ui, tr("Review import")).clicked() {
                        let path = file_browser::input_path(&self.editor.path).to_owned();
                        self.import_paths(&[path]);
                    }
                    caption(ui, tr("Saved macros are kept. Name conflicts get a numbered suffix. Import leaves your devices unchanged."));
                    ui.separator();
                    caption(ui, trf!("Current macro · {0} · {1} events, including unsaved edits", self.seq.name, self.seq.steps.len()));
                    ui.horizontal_wrapped(|ui| {
                        for (current, xml, label) in [
                            (true, false, tr("Export current JSON")),
                            (false, false, tr("Export saved library JSON")),
                            (true, true, tr("Export current XML")),
                            (false, true, tr("Export saved library XML")),
                        ] {
                            if ui.add_enabled(current || !self.library.macros.is_empty(), Raised(Button::new(label), false)).clicked() {
                                self.editor.report = self.export_macros(current, xml).unwrap_or_else(|e| format!("Export failed · {e:#}"));
                            }
                        }
                    });
                    caption(
                        ui,
                        tr("JSON preserves folders and all editor actions. XML creates one file per macro, including nested macros, using this display’s scale. Some Synapse versions skip multimedia actions in XML."),
                    );
                    caption(ui, tr("Files can include keystrokes and commands. Keep them private and review actions before using another player."));
                    if !self.editor.report.is_empty() {
                        ui.label(notice(&self.editor.report));
                        if small(ui, tr("Copy report")).clicked() {
                            ui.ctx().copy_text(self.editor.report.clone());
                        }
                    }
                });
                if command(ui, tr("Close")).clicked() {
                    self.editor.import_open = false;
                }
            });
            if modal.should_close() {
                self.editor.import_open = false;
            }
            if !self.editor.import_open {
                self.editor.files.close();
                self.editor.libraries = Default::default();
                self.editor.xml_review = None;
            }
        }
    }
    pub(super) fn open_files(&mut self) {
        self.editor.xml_review = None;
        self.editor.import_open = true;
    }
    pub(super) fn macro_header(&mut self, ui: &mut Ui, o: Pos2) {
        self.artwork.symbol(ui, "layers", o + vec2(21., 101.), 21.);
        let mut sub = child(ui, rect(o, 44., 87., 230., 31.), "macro-name");
        let mut action = None;
        let picker = ComboBox::from_id_salt("names")
            .width(230.)
            .height(460.)
            .truncate()
            .selected_text(&self.seq.name)
            .close_behavior(PopupCloseBehavior::CloseOnClickOutside)
            .show_ui(&mut sub, |ui| {
                action = self.library_picker(ui);
            });
        if picker.inner.is_none() {
            self.editor.organization.sort_open = false;
        }
        if let Some(a) = action {
            Popup::close_all(ui.ctx());
            self.editor.search.clear();
            self.ask(a);
        }
        let c = o + vec2(297., 101.);
        let menu = hit(
            ui,
            Rect::from_center_size(c, Vec2::splat(28.)),
            "macro-menu",
        );
        for x in [-6., 0., 6.] {
            ui.painter().circle_filled(
                c + vec2(x, 0.),
                2.,
                if menu.hovered() { GREEN } else { INK },
            );
        }
        Popup::from_toggle_button_response(&menu)
            .frame(
                Frame::new()
                    .fill(BLACK)
                    .stroke(Stroke::new(1., EDGE))
                    .inner_margin(5),
            )
            .show(|ui| {
                ui.set_width(170.);
                ui.spacing_mut().item_spacing.y = 1.;
                if ui.button(tr("Add folder")).clicked() {
                    self.add_folder(vec![]);
                    ui.close();
                }
                for (i, t) in [
                    tr("Add"),
                    tr("Import"),
                    tr("Rename"),
                    tr("Duplicate"),
                    tr("Export"),
                    tr("Delete"),
                ]
                .into_iter()
                .enumerate()
                {
                    if matches!(i, 2 | 5) {
                        ui.separator();
                    }
                    if ui
                        .add_enabled(
                            i != 5 || self.editor.saved.is_some(),
                            Button::selectable(false, t).min_size(vec2(170., 25.)),
                        )
                        .clicked()
                    {
                        match i {
                            0 => self.ask(Intent::New),
                            1 | 4 => self.open_files(),
                            2 => self.editor.rename = Some(self.seq.name.clone()),
                            3 => {
                                if self.dirty() {
                                    self.info("Save your changes before duplicating this macro.");
                                } else {
                                    let parent = self
                                        .library
                                        .folders
                                        .entries
                                        .get(&self.seq.name)
                                        .cloned()
                                        .unwrap_or_default();
                                    let timing = self.editor.record.timing;
                                    self.open_sequence(
                                        Sequence {
                                            name: self.unique_name(&self.seq.name),
                                            steps: self.seq.steps.clone(),
                                        },
                                        false,
                                    );
                                    self.editor.record.timing = timing;
                                    self.editor.organization.destination = parent;
                                    self.editor.rename = Some(self.seq.name.clone());
                                }
                            }
                            _ => self.ask(Intent::Remove),
                        }
                        ui.close();
                    }
                }
            });
        line(ui, o + vec2(320., 91.), o + vec2(320., 111.), EDGE);
        if link_at(ui, o + vec2(331., 101.), tr("New Macro")) {
            self.ask(Intent::New);
        }
        let center = ui.max_rect().center_top();
        let names = [tr("MY MACROS"), tr("KEY BINDS")];
        let width = names
            .iter()
            .map(|t| text_width(ui, t, 12.) + 20.)
            .fold(90., f32::max);
        // Keep the tab centres symmetric even when one translation is longer.
        let x = (center.x - width - 8.).max(o.x + 345. + text_width(ui, tr("New Macro"), 14.));
        for (i, t) in names.into_iter().enumerate() {
            if desktop::tab(
                ui,
                rect(pos2(x, center.y), i as f32 * (width + 16.), 86., width, 30.),
                (Screen::Macro, i),
                t,
                self.editor.view == i,
            ) && self.editor.view != i
            {
                self.remember_location();
                self.editor.view = i;
            }
        }
        let right = ui.max_rect().right_top();
        if self.online
            || self
                .hardware
                .connected
                .iter()
                .any(|&pid| self.storage_request(pid).is_some())
        {
            self.onboard_menu(ui, right);
        }
        self.artwork
            .symbol(ui, "book", right + vec2(-54.5, 101.), 20.);
        if hit(ui, rect(right, -71., 87., 32., 28.), "macro-guide")
            .on_hover_text(tr("Macro tutorial"))
            .clicked()
        {
            self.editor.view = 0;
            self.open_tutorial(guides::Topic::Macro);
        }
        self.artwork
            .symbol(ui, "help", right + vec2(-21., 101.), 20.);
        if hit(ui, rect(right, -32., 90., 22., 22.), "macro-help").clicked() {
            self.info("Choose a macro by name. Use … to rename, import or export. Click an event value to edit it. Click or drag an item from Add to insert it. Select rows individually or Shift-click a range. Right-click a row for editing options. Drag the dots to reorder. Click either loop marker to set the repeat count.\n\nUse Ctrl+A to select all, Ctrl+C/X/V to copy, cut or paste rows, Ctrl+D to duplicate, Delete to remove, Ctrl+Z to undo, Ctrl+Y to redo and Ctrl+S to save locally. On macOS use Command.\n\nRecord inserts after the selection. In a phased macro, select Press, Hold or Release first. Escape or losing focus stops an editor recording. Use Key Binds to assign a saved macro or review existing assignments.");
        }
    }
    fn onboard_menu(&mut self, ui: &mut Ui, right: Pos2) {
        self.artwork
            .symbol(ui, "memory", right + vec2(-88., 101.), 18.);
        let book = hit(ui, rect(right, -104., 87., 32., 28.), "onboard-lib")
            .on_hover_text(tr("Onboard macros"));
        Popup::from_toggle_button_response(&book)
            .align(RectAlign::BOTTOM_END)
            .show(|ui| {
                ui.set_width(320.);
                overline(ui, tr("ONBOARD MEMORY"));
                self.storage_controls(ui);
                if !self.online {
                    return;
                }
                if self.snap.ids.is_empty() {
                    caption(ui, tr("No readable macros on the connected mouse."));
                }
                let mut read = None;
                let mut remove = None;
                ScrollArea::vertical().max_height(300.).show(ui, |ui| {
                    for &id in &self.snap.ids {
                        ui.horizontal_wrapped(|ui| {
                            if ui
                                .selectable_label(
                                    self.editor.onboard == Some(id),
                                    onboard_macro_name(&self.snap, id),
                                )
                                .clicked()
                            {
                                read = Some(id);
                            }
                            if small(ui, tr("Delete")).clicked() {
                                remove = Some(id);
                            }
                        });
                    }
                });
                if self.ready() {
                    if let Some(id) = read {
                        self.ask(Intent::Device(id));
                        ui.close();
                    }
                    if let Some(id) = remove {
                        self.send(Job::PrepareDelete(id));
                        ui.close();
                    }
                }
                self.upload_controls(ui);
            });
    }
    pub(super) fn macros(&mut self, ui: &mut Ui) {
        let area = workspace_rect(ui.max_rect());
        if self.editor.view == 1 {
            self.binds_view(ui, area);
            return;
        }
        if self.editor.pending.is_none()
            && self.editor.rename.is_none()
            && !self.editor.import_open
            && self.editor.organization.dialog.is_none()
        {
            self.offer_tutorial(guides::Topic::Macro, ui);
        }
        let o = area.min + vec2(88., 20.);
        let height = area.height() - 24.;
        let mut tools = child(ui, rect(o, 0., 0., 250., height), "tools");
        let actions = Tool::ALL;
        let layout = parts::layout(&self.seq.steps).unwrap_or(MacroLayout::Standard);
        ScrollArea::vertical()
            .id_salt("add")
            .show(&mut tools, |ui| {
                let (b, _) = ui.allocate_exact_size(
                    vec2(250., 50. + 40. * actions.len() as f32),
                    Sense::hover(),
                );
                ui.painter().rect_filled(b, 5, PANEL);
                let a = b.min;
                text(
                    ui,
                    a + vec2(10., 21.),
                    Align2::LEFT_CENTER,
                    tr("ADD"),
                    15.,
                    INK,
                );
                for (i, (kind, label, icon)) in actions.into_iter().enumerate() {
                    let label = tr(label);
                    let y = 60. + 40. * i as f32;
                    let row = rect(a, 4., y - 19., 242., 38.);
                    if let Some(why) = kind.unavailable(layout) {
                        let mut muted = child(ui, row, ("disabled", i));
                        muted.set_opacity(0.35);
                        self.event_symbol(&muted, icon, a + vec2(20., y));
                        fit_label(
                            &muted,
                            rect(a, 42., y - 18., 172., 36.),
                            Align::LEFT,
                            label,
                            12.,
                            INK,
                        );
                        ui.interact(row, ui.id().with(("disabled-tool", i)), Sense::hover())
                            .on_hover_text(tr(why));
                        continue;
                    }
                    let res = ui.interact(row, ui.id().with(("tool", i)), Sense::click_and_drag());
                    if res.hovered() {
                        ui.painter().rect_filled(row, 2, BG);
                    }
                    self.event_symbol(ui, icon, a + vec2(20., y));
                    if res.hovered() || res.dragged() {
                        timeline::grip(ui, a + vec2(228., y), SOFT);
                    }
                    if res.drag_started_by(PointerButton::Primary) {
                        self.editor.drag = Some(Drag::Tool(kind));
                    }
                    fit_label(
                        ui,
                        rect(a, 42., y - 18., 172., 36.),
                        Align::LEFT,
                        label,
                        12.,
                        INK,
                    );
                    if res.clicked() {
                        self.add_tool(kind, self.editor.take_gap(&self.seq.steps));
                    }
                }
                if self.load_error.is_some() || self.dirty() || !self.seq.steps.is_empty() {
                    self.local_status(ui);
                }
            });
        let center = rect(o, 260., 0., 600., height);
        ui.painter().rect_filled(center, 4, PANEL);
        self.timeline(ui, center);
        if self.editor.show_properties || self.editor.all {
            let before = self.seq.clone();
            let r = rect(o, 870., 0., 304., height);
            ui.painter().rect_filled(r, 4, PANEL);
            let mut sub = child(ui, r.shrink(13.), "event-props");
            ScrollArea::vertical()
                .id_salt("properties")
                .show(&mut sub, |ui| {
                    self.properties(ui);
                });
            if before != self.seq {
                self.editor.remember(before);
            }
        }
    }
    pub(super) fn refresh_macro_key_entry(&mut self) -> bool {
        // A page change can skip the field's normal click-away cleanup.
        // Returning to the timeline must not rearm that old key field.
        if self.page != Screen::Macro || self.editor.view != 0 {
            self.editor.listening = false;
            self.editor.shortcut_conflict = None;
            if self.editor.capture_key {
                self.editor.capture_key = false;
                self.editor.inline = None;
            }
        }
        self.editor.capture_key || self.editor.listening
    }

    /// A field here is waiting for the next key or mouse button.
    pub(super) fn macro_waits_for_input(&self, ctx: &Context) -> bool {
        self.editor.capture_key || self.editor.listening || key_binds::picking(ctx)
    }

    fn can_edit_rows(&self, ui: &Ui) -> bool {
        ui.is_enabled()
            && self.desk.guide.is_none()
            && ui.input(|i| i.focused)
            && self.recorder.is_none()
            && self.editor.game_take.is_none()
            && self.editor.armed.is_none()
            && !self.editor.capture_key
            && self.editor.inline.is_none()
            && !self.editor.listening
            && self.editor.pending.is_none()
            && self.editor.rename.is_none()
            && self.editor.organization.dialog.is_none()
            && self.desk.message.is_none()
            && self.confirmation.is_none()
            && !self.editor.import_open
    }
    // Shortcuts, the selection toolbar and the row menu use the same
    // clipboard, pairing rules, clear confirmation and undo boundary.
    fn selection_command(&mut self, command: SelectionCommand) {
        use SelectionCommand::*;
        let (selected, total) = self.editor.action_counts(&self.seq.steps);
        match command {
            SelectAll => {
                self.editor.clear_selection();
                self.editor.all = total > 0;
                if self.editor.all && self.seq.steps.len() == 1 {
                    self.editor.row = Some(0);
                }
                self.editor.show_properties = self.editor.all;
                return;
            }
            Paste if self.editor.clipboard.is_empty() => return,
            Paste => {}
            _ if selected == 0 => return,
            Copy | Cut => {
                self.editor.clipboard = self.editor.copy_rows(&self.seq.steps);
                if command == Copy {
                    return;
                }
                let rows = self.editor.action_indices(&self.seq.steps);
                self.editor
                    .select_rows(events::Pairs::new(&self.seq.steps).complete(rows));
            }
            Delete if selected == total => return self.ask(Intent::Clear),
            Duplicate | Delete => {}
        }
        let before = self.seq.clone();
        if command == Paste {
            self.editor
                .insert_steps(&mut self.seq, self.editor.clipboard.clone());
        } else {
            let action = if command == Duplicate {
                RowAction::Duplicate
            } else {
                RowAction::Delete
            };
            self.editor.row_action(&mut self.seq.steps, action);
        }
        if before != self.seq {
            self.editor.remember(before);
        } else if command == Paste {
            self.msg = "Cannot paste here. Check held inputs and timeline length.".into();
        }
    }
    fn timeline(&mut self, ui: &mut Ui, b: Rect) {
        let o = b.min;
        let can_shortcut = self.can_edit_rows(ui)
            && ui.memory(|m| m.focused().is_none())
            && !Popup::is_any_open(ui.ctx());
        let pressed = can_shortcut
            .then(|| {
                ui.input(|input| {
                    input.events.iter().find_map(|event| match event {
                        Event::Key {
                            key,
                            pressed: true,
                            repeat: false,
                            modifiers,
                            ..
                        } if !modifiers.alt && (!modifiers.ctrl || modifiers.command) => {
                            Some((*key, modifiers.command, modifiers.shift))
                        }
                        _ => None,
                    })
                })
            })
            .flatten();
        let key = |k: Key, command: bool, shift: bool| pressed == Some((k, command, shift));
        let select_all = key(Key::A, true, false);
        let undo = key(Key::Z, true, false);
        let redo = key(Key::Z, true, true) || key(Key::Y, true, false);
        let save_key = key(Key::S, true, false);
        let duplicate = key(Key::D, true, false);
        let delete = key(Key::Delete, false, false);
        let conflict = self.recording_conflict();
        let shortcut = can_shortcut
            && conflict.is_none()
            && ui.input(|i| record_pressed(i, self.editor.record.shortcut));
        let (selected, total) = self.editor.action_counts(&self.seq.steps);
        let mut all = total > 0 && selected == total;
        let was_all = all;
        check(ui, o + vec2(12., 17.), "", &mut all);
        if select_all || all && !was_all {
            self.selection_command(SelectionCommand::SelectAll);
        } else if !all && was_all {
            self.editor.clear_selection();
        }
        let cut = key(Key::X, true, false)
            || can_shortcut && ui.input(|i| i.events.contains(&Event::Cut));
        let copy = key(Key::C, true, false)
            || can_shortcut && ui.input(|i| i.events.contains(&Event::Copy));
        let paste = key(Key::V, true, false)
            || can_shortcut && ui.input(|i| i.events.iter().any(|e| matches!(e, Event::Paste(_))));
        let record_text = if self.editor.game_name.is_some() {
            tr("ARM")
        } else {
            tr("RECORD")
        };
        let record_width = (text_width(ui, record_text, 12.) + 31.).clamp(94., 136.);
        let record_left = 334. - record_width;
        let (n, _) = self.editor.action_counts(&self.seq.steps);
        let mut trash = false;
        if n > 0 {
            fit_label(
                ui,
                rect(o, 47., 8., record_left - 91., 38.),
                Align::LEFT,
                &trf!("{0} selected", n),
                14.,
                INK,
            );
            trash = timeline::trash(ui, o + vec2(record_left - 30., 27.), "delete-checked");
        } else {
            self.artwork.symbol(ui, "delay", o + vec2(62., 27.), 21.);
            let summary = match self.seq.steps.first() {
                Some(Step::Part(MacroPart::Sequence)) => tr("Sequence Macro").to_string(),
                Some(Step::Part(_)) => tr("Phased Macro").to_string(),
                _ => match self.draft_duration() {
                    Some((min, max)) if min == max => format!("{:.3}s", max as f64 / 1000.),
                    Some((min, max)) => {
                        format!("{:.3}s – {:.3}s", min as f64 / 1000., max as f64 / 1000.)
                    }
                    None => tr("Unavailable").to_owned(),
                },
            };
            let top = rect(o, 82., 10., record_left - 90., 34.);
            let mut title = child(ui, top, "duration");
            title.with_layout(Layout::left_to_right(Align::Center), |ui| {
                ui.add(Label::new(RichText::new(&summary).size(14.).color(INK)).truncate())
                    .on_hover_text(&summary);
            });
        }
        if cut {
            self.selection_command(SelectionCommand::Cut);
        } else if copy {
            self.selection_command(SelectionCommand::Copy);
        } else if paste {
            self.selection_command(SelectionCommand::Paste);
        } else if duplicate {
            self.selection_command(SelectionCommand::Duplicate);
        } else if delete && !shortcut || trash {
            self.selection_command(SelectionCommand::Delete);
        }
        let record = rect(o, record_left, 14., record_width, 26.);
        let arrow = rect(o, 334., 14., 28., 26.);
        let res = hit(ui, record, "record");
        let settings = hit(ui, arrow, "record-options");
        for (r, hover) in [(record, res.hovered()), (arrow, settings.hovered())] {
            ui.painter()
                .rect_filled(r, 2, if hover { EDGE } else { Color32::from_gray(111) });
        }
        let c = record.left_center() + vec2(14., 0.);
        ui.painter().circle(
            c,
            5.,
            Color32::from_rgb(205, 50, 62),
            Stroke::new(2., Color32::WHITE),
        );
        fit_label(
            ui,
            record.with_min_x(c.x + 11.).with_max_x(record.right() - 3.),
            Align::Center,
            record_text,
            12.,
            Color32::WHITE,
        );
        let c = arrow.center();
        ui.painter().add(Shape::convex_polygon(
            vec![c + vec2(-5., -3.), c + vec2(5., -3.), c + vec2(0., 3.)],
            BG,
            Stroke::NONE,
        ));
        let res = if let Some(key) = conflict {
            border(ui, arrow, 2, Color32::LIGHT_RED);
            res.on_hover_text(record_conflict_warning(key))
        } else if self.editor.game_name.is_some() {
            res.on_hover_text(tr(
                "Arm a take in the selected game. Use the function key to start or stop.",
            ))
        } else {
            res.on_hover_text(tr(
                "Record in this window. Escape or switching windows stops capture.",
            ))
        };
        if res.clicked() || shortcut {
            self.begin_take(ui);
        }
        let height = (ui.ctx().content_rect().bottom() - arrow.bottom() - 12.).clamp(160., 580.);
        let prior = self.editor.record;
        let enabled = ui.is_enabled();
        let popup = Popup::from_toggle_button_response(&settings)
            .align(RectAlign::BOTTOM_END)
            .align_alternatives(&[])
            .width(268.)
            .frame(Frame::new().fill(PANEL).stroke(Stroke::new(1., EDGE)))
            .close_behavior(PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| {
                // A popup has its own layer, independent of the editor below.
                if !enabled {
                    ui.disable();
                }
                ui.set_width(266.);
                ui.set_height(height);
                ui.spacing_mut().scroll = eframe::egui::style::ScrollStyle::solid();
                ui.spacing_mut().scroll.bar_width = 5.;
                ui.spacing_mut().scroll.bar_inner_margin = 0.;
                ui.visuals_mut().widgets.inactive.bg_fill = GREEN;
                ScrollArea::vertical()
                    .id_salt("recorder")
                    .max_height(height)
                    .auto_shrink([false, false])
                    .show(ui, |ui| self.record_options(ui));
            });
        if prior.timing != self.editor.record.timing
            && let Some(name) = self.editor.saved.as_deref()
        {
            let mut next = self.library.clone();
            next.folders
                .set_delay_mode(name, self.editor.record.timing as u8);
            if let Err(error) = self.commit_library(next) {
                self.editor.record.timing = prior.timing;
                self.info(format!("Could not save recording delay mode. {error:#}"));
            }
        }
        self.editor.store_record |= prior != self.editor.record;
        if popup.is_none() {
            self.editor.listening = false;
            self.editor.shortcut_warning = false;
            self.editor.shortcut_conflict = None;
        }
        for (i, key) in ["undo", "redo"].into_iter().enumerate() {
            let b = rect(o, 391. + 36. * i as f32, 14., 31., 27.);
            let r = hit(ui, b, key);
            let enabled = if i == 0 {
                !self.editor.undo.is_empty()
            } else {
                !self.editor.redo.is_empty()
            };
            if enabled {
                let c = b.center();
                let d = if i == 0 { 1. } else { -1. };
                let points = [
                    (-6., 7.),
                    (3., 7.),
                    (6., 6.),
                    (8., 3.),
                    (8., 0.),
                    (6., -3.),
                    (3., -5.),
                    (-8., -5.),
                    (-3., -10.),
                    (-8., -5.),
                    (-3., 0.),
                ]
                .into_iter()
                .map(|(x, y)| c + vec2(x * d, y))
                .collect();
                ui.painter().add(Shape::line(
                    points,
                    Stroke::new(1.6, if r.hovered() { GREEN } else { INK }),
                ));
                if r.on_hover_text(if i == 0 { tr("Undo") } else { tr("Redo") })
                    .clicked()
                    || if i == 0 { undo } else { redo }
                {
                    self.editor.undo_redo(&mut self.seq, i == 1);
                }
            } else {
                self.artwork.symbol(ui, key, b.center(), 22.);
            }
        }
        let can_save = self.dirty() || self.editor.saved.is_none();
        let save = rect(o, 480., 14., 100., 26.);
        ui.painter()
            .rect_filled(save, 2, if can_save { GREEN } else { SELECTED });
        fit_label(
            ui,
            save.shrink2(vec2(5., 0.)),
            Align::Center,
            tr("SAVE"),
            12.,
            BLACK,
        );
        if (hit(ui, save, "save")
            .on_hover_text(tr("Save to the local library"))
            .clicked()
            || save_key)
            && can_save
            && let Err(e) = self.save_current()
        {
            self.info(format!(
                "Could not save this macro. Your changes are still open. {e:#}"
            ));
        }
        self.event_list(ui, b.with_min_y(o.y + 54.));
    }

    fn bind_details(&mut self, ui: &mut Ui) {
        overline(ui, tr("KEY BINDS"));
        if let Some(name) = &self.editor.saved {
            caption(ui, trf!("Saved profiles using “{0}”", name));
        } else {
            caption(
                ui,
                tr("Save this macro locally to make it available in Customize."),
            );
        }
        if self.online
            && ui
                .add_enabled(
                    self.ready(),
                    Raised(Button::new(tr("Read assignments")), false),
                )
                .clicked()
        {
            self.read_assignments();
        }
        ui.separator();
        let model = route(self.pid).model;
        let saved = self.editor.saved.as_deref();
        let mut local_count = 0;
        for profile in &self.library.profiles {
            for (&key, binding) in &profile.maps {
                if let Some(name) = saved
                    && ((binding.kind.is_macro()
                        && profile.macro_names.get(&key).map(String::as_str) == saved
                        && self.editor.matches_slot(binding.value))
                        || self.desktop_macro_name(binding) == saved)
                {
                    local_count += 1;
                    let target = self.profile_device_name(profile.target);
                    let label = button_label(model, key);
                    ui.label(format!("{}  ·  {target}", profile.name));
                    caption(
                        ui,
                        format!(
                            "{}  ·  {label}  ·  {}",
                            if key >= 256 {
                                "Hypershift"
                            } else {
                                tr("Standard")
                            },
                            self.saved_playback(name, binding, key_binds::SavedInput::Dedicated)
                        ),
                    );
                }
            }
        }
        for (model, profiles) in &self.library.products {
            let Some(p) = self.bind_product(*model) else {
                continue;
            };
            for (profile, layers) in &profiles.entries {
                for (index, layer) in layers.iter().enumerate() {
                    for (key, a) in layer {
                        let Some(name) = saved else { continue };
                        if self.desktop_macro_name(&a.binding) != saved
                            && (!a.binding.kind.is_macro() || a.name.as_deref() != saved)
                        {
                            continue;
                        }
                        local_count += 1;
                        let layer_name = if index == 0 {
                            tr("Standard")
                        } else {
                            "Hypershift"
                        };
                        let input = p.layout().buttons.iter().find(|b| &b.id == key);
                        let label = input.map_or_else(|| key.clone(), |b| input_location(p, b));
                        ui.label(format!("{profile}  ·  {}", profiles::editor_name(p.pid)));
                        caption(
                            ui,
                            format!(
                                "{layer_name}  ·  {label}  ·  {}",
                                self.saved_playback(
                                    name,
                                    &a.binding,
                                    key_binds::SavedInput::Catalog(p, input, index == 1)
                                )
                            ),
                        );
                    }
                }
            }
        }
        if let Some(name) = saved {
            for stand in self.stand_macro_links(name) {
                local_count += 1;
                ui.label(format!(
                    "{}  ·  {}",
                    stand.profile,
                    crate::catalog::PRODUCTS[&stand.pid].name
                ));
                caption(
                    ui,
                    format!(
                        "{}  ·  {}  ·  {}",
                        stand.label,
                        tr("Local playback"),
                        tr("Play once")
                    ),
                );
            }
            if local_count == 0 {
                caption(ui, tr("No saved profile uses this name."));
            }
            let mut links = self.macro_shortcut_labels(name).peekable();
            if links.peek().is_some() {
                ui.separator();
                overline(ui, tr("App shortcuts"));
                for (_, status) in links {
                    caption(ui, status);
                }
                caption(ui, tr("Keep UnSynapsed running to use this shortcut."));
            }
        }
        if !self.online {
            return;
        }
        ui.separator();
        overline(ui, tr("ON MOUSE"));
        let expected = if self.editor.onboard.is_some() {
            self.editor.original.name.as_str()
        } else {
            saved.unwrap_or(&self.seq.name)
        };
        let mut found = false;
        for (&key, bytes) in &self.snap.bindings {
            let Some(kind) = ActionKind::from_report(bytes).filter(|k| k.is_macro()) else {
                continue;
            };
            let id = u16::from_be_bytes([bytes[2], bytes[3]]);
            if id == 0
                || !self.editor.matches_slot(id)
                || self.snap.display_name(id).map(String::as_str) != Some(expected)
            {
                continue;
            }
            if !found && self.editor.onboard.is_none() {
                caption(
                    ui,
                    tr("Name matches only. Open an onboard slot to check its events."),
                );
            }
            found = true;
            if !self.snap.ids.contains(&id) {
                caption(
                    ui,
                    tr(
                        "Previous slot reference. Confirm playback before uninstalling the original Razer software.",
                    ),
                );
            }
            ui.label(button_label(model, key));
            caption(
                ui,
                trf!(
                    "Slot {0} · {1} · {2}",
                    id,
                    if key >= 256 {
                        "HyperShift"
                    } else {
                        tr("Standard")
                    },
                    kind.label()
                ),
            );
        }
        if !found {
            caption(ui, tr("No matching bindings in the last read."));
        }
        ui.separator();
        self.upload_controls(ui);
        if command(ui, tr("Open Customize")).clicked() {
            self.go(Screen::Customize);
        }
    }
    fn upload_controls(&mut self, ui: &mut Ui) {
        caption(
            ui,
            tr("Writing a copy stores the events only. Use Assign to device to bind a button."),
        );
        let valid = self
            .seq
            .resolved(&self.library.macros)
            .and_then(|s| Ok((s.encode()?.len(), s)));
        let on_mouse = self.snap.names.values().any(|name| name == &self.seq.name);
        let upload = primary(ui, tr("Write new to mouse"), self.ready() && valid.is_ok());
        match valid {
            Err(e) => caption(ui, notice(e.to_string())),
            Ok((len, seq)) => {
                if upload {
                    self.confirm_macro_change(Job::Upload(seq.into_owned(), None));
                }
                if on_mouse {
                    caption(
                        ui,
                        tr(
                            "A macro with this name is already on the mouse. Writing creates a separate copy.",
                        ),
                    );
                } else {
                    caption(
                        ui,
                        trf!(
                            "{0} bytes · Save locally to assign by name in Customize.",
                            len
                        ),
                    );
                }
            }
        }
    }
    pub(super) fn finish_recording(&mut self) -> bool {
        let outcome = if let Some(mut recorder) = self.recorder.take() {
            recorder.stop(&mut self.seq.steps);
            recorder.outcome
        } else {
            Default::default()
        };
        self.editor.record_at = None;
        let start = self.editor.record_start.min(self.seq.steps.len());
        if start == self.seq.steps.len() {
            self.msg = recording::status(&outcome, 0);
            if !outcome.complete() {
                self.info(self.msg.clone());
            }
            return false;
        }
        let mut take = self.seq.steps.split_off(start);
        crate::bindings::motion::collect(&mut take, 0, false);
        let timing = self.editor.record.for_take(&self.seq.steps).timing;
        if timing != 0 {
            let settings = DelayEdit::for_recording(
                timing,
                self.editor.record.fixed_ms,
                self.editor.record.random,
            );
            take.retain(|s| !matches!(s, Step::Delay(_)));
            take = settings.transform(&take);
        }
        match self.editor.insert_take(&mut self.seq, take) {
            Ok(n) => {
                self.msg = recording::status(&outcome, n);
                if !outcome.complete() {
                    self.info(self.msg.clone());
                    return false;
                }
                if self.editor.record.bind_after_record && self.editor.pending.is_none() && n > 0 {
                    self.editor.pending = Some(Intent::AssignTake);
                }
                n > 0
            }
            Err(e) => {
                let mut error = notice(e.to_string());
                if !outcome.complete() {
                    error.push('\n');
                    error.push_str(&recording::status(&outcome, 0));
                }
                self.info(error);
                false
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changing_languages_only_renames_an_untouched_empty_editor() {
        let mut app = App::workspace(&Context::default());
        app.first_macro();
        app.translate_empty_macro(Language::Japanese);
        assert_eq!(app.seq.name, Language::Japanese.text("New macro"));
        assert!(!app.dirty());

        for saved in [true, false] {
            app.open_sequence(App::empty_macro(), saved);
            if !saved {
                app.seq.steps.push(Step::Delay(10));
            }
            app.translate_empty_macro(Language::Japanese);
            assert_eq!(app.seq.name, "New macro");
        }
    }

    #[test]
    fn record_settings_keep_choices_but_never_the_game_or_an_active_take() {
        let record = RecordSettings {
            shortcut: Some(crate::hotkeys::Chord { usage: 59, mods: 1 }),
            timing: 2,
            fixed_ms: 125,
            random: [100, 250],
            start: 3,
            tracking: Movement::Foreground,
            bind_after_record: true,
            sort: folders::Sort::Latest,
        };
        assert!(record.valid());
        let saved = serde_json::to_value(record).unwrap();
        assert!(saved.get("game_name").is_none());
        let revived: RecordSettings = serde_json::from_value(saved).unwrap();
        assert!(revived == record);
        let mut invalid = record;
        invalid.random[1] = 5001;
        assert!(!invalid.valid());
    }
    #[test]
    fn recording_shortcut_accepts_modifiers_reserves_edit_keys_and_escape_cancels() {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        let command = if cfg!(target_os = "macos") {
            Modifiers::MAC_CMD | Modifiers::COMMAND
        } else {
            Modifiers::CTRL | Modifiers::COMMAND
        };
        for (key, modifiers, expected) in [
            (Key::F2, Modifiers::CTRL, Some((Key::F2, 1))),
            (Key::S, command, Some((Key::F2, 1))),
            #[cfg(target_os = "macos")]
            (Key::S, Modifiers::CTRL, Some((Key::S, 1))),
            (Key::F3, Modifiers::NONE, Some((Key::F3, 0))),
            (Key::Escape, Modifiers::NONE, Some((Key::F3, 0))),
            (Key::Delete, Modifiers::NONE, None),
        ] {
            app.editor.listening = true;
            crate::ui::offscreen_frame(
                &ctx,
                RawInput {
                    events: [true, false]
                        .map(|pressed| Event::Key {
                            key,
                            physical_key: None,
                            pressed,
                            modifiers,
                            repeat: false,
                        })
                        .into(),
                    ..Default::default()
                },
                |ui| app.record_options(ui),
            );
            assert_eq!(
                app.editor.shortcut_warning,
                key == Key::S && modifiers.command
            );
            assert_eq!(
                app.editor.record.shortcut,
                expected.map(|(k, mods)| crate::hotkeys::Chord {
                    usage: crate::recorder::usage(k).unwrap(),
                    mods
                })
            );
        }
    }
    // Exercise both the editor and the virtualized list in the frame that changes its length.
    #[test]
    fn undo_redo_while_timeline_is_visible() {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        app.seq.steps = vec![Step::Down(4), Step::Up(4)];
        app.editor.remember(app.seq.clone());
        app.seq.steps.insert(1, Step::Delay(100));
        let mut render = |events| {
            crate::ui::offscreen_frame(
                &ctx,
                RawInput {
                    screen_rect: Some(rect(Pos2::ZERO, 0., 0., 600., 400.)),
                    events,
                    ..Default::default()
                },
                |ui| {
                    app.timeline(ui, ui.max_rect());
                },
            );
            app.seq.steps.len()
        };
        assert_eq!(render(vec![]), 3);
        for (x, expected) in [(406., 2), (442., 3)] {
            let pos = pos2(x, 27.);
            for pressed in [true, false] {
                let n = render(vec![
                    Event::PointerMoved(pos),
                    Event::PointerButton {
                        pos,
                        button: PointerButton::Primary,
                        pressed,
                        modifiers: Modifiers::NONE,
                    },
                ]);
                if !pressed {
                    assert_eq!(n, expected);
                }
            }
        }
    }
    #[test]
    fn recording_timing_changes_only_new_events() {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        for mode in 0..=3 {
            app.seq.steps = vec![Step::Delay(75), Step::Down(4), Step::Delay(80), Step::Up(4)];
            app.editor.record_start = 1;
            app.editor.record.timing = mode;
            app.editor.record.random = [200, 500];
            app.editor.record.fixed_ms = 155;
            app.finish_recording();
            let v = &app.seq.steps;
            assert_eq!(v[0], Step::Delay(75));
            match mode {
                0 => assert_eq!(v[2], Step::Delay(80)),
                1 => assert_eq!(v[2], Step::Delay(155)),
                2 => assert_eq!(v[2], Step::RandomDelay(200, 500)),
                _ => assert_eq!(v.len(), 3),
            }
            assert_eq!(app.seq.encode().is_ok(), mode != 2);
        }
    }
}
