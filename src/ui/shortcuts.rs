//! Plain shortcuts are ordinary firmware actions. Inter-device actions use
//! an explicitly registered desktop shortcut, kept out of imported profiles.
use super::*;
use crate::bindings::keymaps::Action as MapAction;
use crate::catalog::backlight;
use crate::launcher::Launch;
mod apps;
mod assignments;
mod brightness;
pub(super) mod combined;
pub(super) mod keymaps;
use crate::bindings::combined::Combined;
mod controls;
pub(super) mod dials;
mod launch;
mod play;
use crate::bindings::playback::Playback;
#[cfg(any(windows, target_os = "macos"))]
mod on_the_fly;
mod presets;
pub(super) mod sensitivity;
mod sound;
pub(super) mod stand;
mod text;
use crate::catalog::onboard::local::desktop as playback;
use crate::catalog::sensitivity::{Action as Adjustment, Sensor};
use crate::{
    catalog::PRODUCTS,
    hotkeys::{Chord, Registry},
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) enum Destination {
    Combined(Combined),
    MouseButton6 {
        model: u16,
    },
    Mic(crate::catalog::levels::MicAction),
    Speakers(crate::catalog::levels::outputs::Action),
    Profile {
        model: u16,
        slot: Slot,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        scene: Option<(crate::studio::Output, String)>,
    },
    Cycle {
        model: u16,
        backward: bool,
    },
    Sensitivity {
        model: u16,
        action: Adjustment,
    },
    GlobalBrightness(backlight::Action),
    Backlight {
        model: u16,
        action: backlight::Action,
    },
    Keymap {
        pid: u16,
        slot: Slot,
        #[serde(rename = "id")]
        action: MapAction,
    },
    Room(studio::Choose),
    Mixer(u32),
    AudioEq(crate::catalog::speakers::presets::Action),
    Lighting {
        target: crate::studio::Output,
        name: String,
    },
    Macro {
        name: String,
        revision: [u8; 32],
        #[serde(default)]
        method: Playback,
    },
    Launch(crate::launcher::Launch),
    Text(text::Block),
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Link {
    chord: Chord,
    action: Destination,
    enabled: bool,
}
impl Link {
    fn mouse6(&self) -> bool {
        matches!(self.action, Destination::MouseButton6 { .. })
    }
    fn conflicts(&self, key: Chord, reserve_all: bool) -> bool {
        self.chord == key || ((reserve_all || self.mouse6()) && self.chord.usage == key.usage)
    }
    fn mouse_triggers(links: &[Self]) -> BTreeSet<Chord> {
        links
            .iter()
            .filter(|l| l.enabled && l.mouse6())
            .map(|l| l.chord)
            .collect()
    }
    pub(super) fn rename_scene(&mut self, old: &str, new: &str) {
        if let Destination::Lighting { name, .. }
        | Destination::Room(studio::Choose::Specific(name))
        | Destination::Profile {
            scene: Some((_, name)),
            ..
        } = &mut self.action
            && name == old
        {
            *name = new.into();
        }
    }
    pub(super) fn uses_scene(&self, scene: &str) -> bool {
        matches!(&self.action,Destination::Room(studio::Choose::Specific(name))|Destination::Lighting{name,..}|Destination::Profile{scene:Some((_,name)),..} if name==scene)
    }
    pub(super) fn uses_output(&self, o: crate::studio::Output) -> bool {
        self.enabled
            && (matches!(&self.action, Destination::Room(_))
                || matches!(&self.action,Destination::Lighting{target,..}|Destination::Profile{scene:Some((target,_)),..} if *target==o))
    }
    pub(super) fn valid(links: &[Self]) -> bool {
        let mut seen = BTreeSet::new();
        links.len() <= 64
            && links.iter().all(|e| {
                e.chord.valid()
                    && seen.insert(e.chord)
                    && match &e.action {
                        Destination::Profile { slot, scene, .. } => {
                            slot.id > 0 && scene.as_ref().is_none_or(|(_, s)| !s.trim().is_empty())
                        }
                        Destination::Keymap { pid, slot, action } => {
                            *pid == crate::catalog::onboard::joystick::PID
                                && slot.id > 0
                                && action.valid(e.chord.mods)
                        }
                        Destination::Room(studio::Choose::Specific(name))
                        | Destination::Lighting { name, .. } => !name.trim().is_empty(),
                        Destination::Room(_) => true,
                        Destination::Mixer(id) => *id != 0,
                        Destination::AudioEq(a) => a.valid(),
                        Destination::Speakers(action) => {
                            !matches!(action, crate::catalog::levels::outputs::Action::Speaker(_))
                                && action.valid()
                        }
                        Destination::Cycle { .. }
                        | Destination::Mic(_)
                        | Destination::GlobalBrightness(_) => true,
                        Destination::Combined(c) => {
                            c.valid()
                                && e.chord.mods == 0
                                && (!e.enabled
                                    || !links.iter().any(|l| {
                                        l.enabled && l.chord.usage as u16 == c.keyboard.value
                                    }))
                        }
                        Destination::MouseButton6 { model } => {
                            e.chord.mods == 0
                                && (104..=115).contains(&e.chord.usage)
                                && PRODUCTS.get(model).is_some_and(|p| p.model == *model)
                                && links
                                    .iter()
                                    .filter(|l| l.chord.usage == e.chord.usage)
                                    .count()
                                    == 1
                        }
                        Destination::Backlight { model, .. } => backlight::models().contains(model),
                        Destination::Sensitivity { model, action } => {
                            sensitivity::valid(*model, *action, e.chord)
                        }
                        Destination::Launch(action) => action.valid(),
                        Destination::Text(b) => {
                            b.valid()
                                && e.chord.mods == 0
                                && (!e.enabled || b.allowed(e.chord, links))
                        }
                        Destination::Macro {
                            name,
                            revision,
                            method,
                        } => {
                            method.valid()
                                && !name.is_empty()
                                && name.len() <= 99
                                && e.chord.mods == 0
                                && *revision != [0; 32]
                        }
                    }
            })
    }
}
#[derive(Default)]
pub(super) struct State {
    pub registry: Registry,
    held_sensitivity: BTreeMap<Chord, sensitivity::Registration>,
    editing: Option<Draft>,
    inline: assignments::Inline,
    unavailable: BTreeSet<Chord>,
    launching: launch::Running,
    clipboard: Option<arboard::Clipboard>,
    playing: Option<playback::Session>,
    // Mouse Button 6 has its own down/up lifetime. Macro cancellation,
    // sequencing and queue advancement must never release this button.
    button6: Option<playback::Session>,
    #[cfg(any(windows, target_os = "macos"))]
    fly: Option<on_the_fly::Gesture>,
    device_step: Option<(RequestId, playback::controls::Request)>,
    queue: play::Queue,
    waiting: VecDeque<Waiting>,
    levels: brightness::Pending,
    pub(super) speakers:
        Option<Result<std::sync::Arc<crate::catalog::levels::outputs::List>, String>>,
    speaker_watch: sound::Watch,
    stand: stand::State,
    writer: playback::Writer,
    revisions: std::cell::OnceCell<BTreeMap<String, [u8; 32]>>,
    sequences: BTreeMap<Chord, ([u8; 32], usize)>,
}
impl State {
    pub(super) fn revoke_launches(&mut self) {
        self.launching.revoke();
    }

    // Only the active workspace polls these system-wide listeners. Releasing
    // them also discards queued input before another workspace claims a key.
    // This is independent of the window's visibility and local device playback.
    pub(super) fn suspend(&mut self) {
        self.revoke_launches();
        self.cancel_playback();
        self.button6 = None;
        #[cfg(any(windows, target_os = "macos"))]
        {
            self.fly = None;
        }
        self.waiting.clear();
        self.levels.clear();
        self.stand.suspend();
        self.speaker_watch = Default::default();
        self.held_sensitivity.clear();
        self.registry = Registry::default();
    }

    pub(super) fn pending_content(&self) -> bool {
        self.inline.pending_content()
    }
    pub(super) fn proposed(&self) -> bool {
        self.inline.proposed()
    }
    pub(super) fn panel(&self) -> Option<assignment::Extra> {
        self.inline.panel
    }
    pub(super) fn unfinished(&self) -> bool {
        self.awaiting_approval() || self.inline.unfinished()
    }
    fn awaiting_approval(&self) -> bool {
        #[cfg(target_os = "linux")]
        if crate::hotkeys::wayland::session()
            && let Some(l) = &self.inline.link
            && let Some(kind) = l.action.portal_kind()
            && !self.registry.approved(l.chord, kind)
        {
            return true;
        }
        false
    }
    pub(super) fn blocker(&self) -> Option<&str> {
        if self.awaiting_approval() {
            return self
                .inline
                .link
                .as_ref()
                .and_then(|link| self.registry.errors.get(&link.chord))
                .map(String::as_str)
                .or(Some("Approve the shortcut in the Wayland prompt."));
        }
        self.inline.error.as_deref().or_else(|| {
            self.inline
                .unfinished()
                .then_some("Finish choosing the shortcut first.")
        })
    }
}
struct Draft {
    old: Option<Chord>,
    key: Chord,
    action: Option<Destination>,
    picker: Option<launch::Picker>,
}
#[derive(Clone)]
pub(super) struct OptionRow {
    pub label: String,
    pub binding: Binding,
}
fn preset(name: &str, mods: u8, usage: u16) -> OptionRow {
    OptionRow {
        label: tr(name).into(),
        binding: Binding {
            value: usage,
            mods,
            kind: ActionKind::Shortcut,
            ..Default::default()
        },
    }
}
fn media(name: &str, usage: u16) -> OptionRow {
    OptionRow {
        label: tr(name).into(),
        binding: Binding {
            value: usage,
            kind: ActionKind::Media,
            ..Default::default()
        },
    }
}
pub(super) fn windows_choices(local: bool) -> impl Iterator<Item = OptionRow> {
    windows_shortcuts().into_iter().filter(move |row| {
        let b = &row.binding;
        !local
            || match b.kind {
                ActionKind::Media => crate::catalog::onboard::local::supports_media(b.value),
                _ => crate::catalog::onboard::local::supports_key(b.value as u8),
            }
    })
}
pub(super) fn program_choices(model: u16) -> impl Iterator<Item = OptionRow> {
    apps::choices(PRODUCTS.get(&model).is_some_and(|p| p.family == "Keyboard"))
}
fn windows_shortcuts() -> Vec<OptionRow> {
    // Encoded using HID usage IDs. Users on another OS can configure a
    // Windows profile without creating any dependency on a launcher.
    vec![
        media("Launch Calculator", 0x192),
        preset("Snipping Tool", 10, 22),
        preset("Task Manager", 3, 41),
        preset("Power User menu", 8, 27),
        preset("Show desktop", 8, 7),
        preset("Cycle apps", 4, 41),
        preset("Switch apps", 4, 43),
        preset("Close app", 4, 61),
        preset("Cut", 1, 27),
        preset("Copy", 1, 6),
        preset("Paste", 1, 25),
        media("Mail", 0x18a),
        preset("Refresh", 0, 62),
        media("Display brightness up", 0x6f),
        media("Display brightness down", 0x70),
        preset("File Explorer", 8, 8),
        preset("Lock computer", 8, 15),
        preset("Magnifier zoom in", 8, 46),
        preset("Magnifier zoom out", 8, 45),
        preset("Zoom in", 1, 46),
        preset("Zoom out", 1, 45),
        preset("Task view", 8, 43),
        preset("Settings", 8, 12),
        preset("Clipboard history", 8, 25),
        preset("Search", 8, 22),
        preset("Previous desktop", 9, 80),
        preset("Next desktop", 9, 79),
    ]
}

impl App {
    pub(super) fn macro_library_changed(&mut self) {
        self.shortcuts.cancel_playback();
        self.shortcuts.revisions.take();
        self.editor.playback_summary = None;
        self.shortcuts.sequences.clear();
    }
    fn revisions(&self) -> &BTreeMap<String, [u8; 32]> {
        self.shortcuts.revisions.get_or_init(|| {
            self.library
                .macros
                .iter()
                .filter_map(|m| {
                    Some((
                        m.name.clone(),
                        playback::revision(&m.name, &self.library.macros).ok()?,
                    ))
                })
                .collect()
        })
    }
    #[cfg(any(windows, target_os = "macos"))]
    pub(super) fn stop_fly(&mut self) {
        if let Some(gesture) = self.shortcuts.fly.take()
            && self.hardware.selected == Some(gesture.pid())
        {
            self.hardware.queue_read(gesture.pid());
        }
    }
    pub(super) fn fly_controls_pid(&self, pid: u16) -> bool {
        #[cfg(any(windows, target_os = "macos"))]
        {
            self.shortcuts
                .fly
                .as_ref()
                .is_some_and(|g| g.pid() == pid && g.same_target(self))
        }
        #[cfg(not(any(windows, target_os = "macos")))]
        {
            let _ = pid;
            false
        }
    }
    fn button6_available(&self, model: u16) -> bool {
        playback::Session::supports_button6()
            && ((model == WIRED && self.online)
                || self.hardware.connected.iter().any(|pid| {
                    PRODUCTS
                        .get(pid)
                        .is_some_and(|p| p.model == model && !p.dedicated())
                }))
    }
    fn available_chords(&self) -> BTreeSet<Chord> {
        self.active_shortcuts().0
    }
    fn active_shortcuts(&self) -> (BTreeSet<Chord>, BTreeMap<Chord, sensitivity::Registration>) {
        let mut held = BTreeMap::new();
        let keys = self
            .global_links()
            .iter()
            .filter(|l| {
                l.enabled
                    && !(self.hardware.lighting_disabled && l.action.lighting_only())
                    && match &l.action {
                        Destination::Keymap { pid, .. } => self.hardware.connected.contains(pid),
                        Destination::MouseButton6 { model } => self.button6_available(*model),
                        Destination::Mixer(id) => {
                            self.mixer_available() && self.mixer_presets().presets.contains_key(id)
                        }
                        Destination::AudioEq(a) => self.hardware.connected.contains(&a.target.pid),
                        Destination::Sensitivity { model, action } => {
                            self.shortcut_sensor(*model).is_some_and(|s| {
                                if !s.accepts(*action)
                                    || (*action == Adjustment::OnTheFly
                                        && (!cfg!(any(windows, target_os = "macos"))
                                            || !sensitivity::fly_enabled(self, *model)))
                                {
                                    return false;
                                }
                                if matches!(action, Adjustment::Clutch(_) | Adjustment::OnTheFly) {
                                    let Some(scope) = self.sensitivity_scope(s) else {
                                        return false;
                                    };
                                    let previous = self.shortcuts.held_sensitivity.get(&l.chord);
                                    held.insert(
                                        l.chord,
                                        sensitivity::Registration::bind(scope, *action, previous),
                                    );
                                }
                                true
                            })
                        }
                        Destination::Backlight { model, .. } => {
                            self.backlight_pid(*model).is_some()
                        }
                        Destination::Macro { name, revision, .. } => {
                            self.revisions().get(name) == Some(revision)
                        }
                        _ => true,
                    }
            })
            .map(|l| l.chord)
            .collect();
        (keys, held)
    }
    pub(super) fn shortcut_using(&self, blocked: impl Fn(u8) -> bool) -> Option<String> {
        self.global_links()
            .iter()
            .find(|l| l.enabled && blocked(l.chord.usage))
            .map(|l| l.chord.label())
    }
    pub(super) fn assigned_shortcut(&self, k: Chord) -> bool {
        self.global_links()
            .iter()
            .any(|l| l.enabled && l.conflicts(k, false))
    }
    pub(super) fn macro_trigger(&self, name: &str) -> Option<String> {
        self.global_links().iter().find_map(|l| {
            matches!(&l.action,Destination::Macro{name:n,..} if n==name).then(|| l.chord.label())
        })
    }
    pub(super) fn follow_macro_name(&mut self, old: &str, new: &str) {
        if old == new {
            return;
        }
        self.rename_stand_macro(old, new);
        let mut links = self.global_links().to_vec();
        let mut changed = false;
        for link in &mut links {
            if let Destination::Macro { name, .. } = &mut link.action
                && name == old
            {
                // Retain the reviewed revision. A simultaneous edit therefore
                // requires approval even if the user also renamed this macro.
                new.clone_into(name);
                changed = true;
            }
        }
        if changed {
            self.save_global_links(links);
        }
    }
    fn backlight_pid(&self, model: u16) -> Option<u16> {
        let mut matches = self.hardware.connected.iter().copied().filter(|&pid| {
            PRODUCTS.get(&pid).is_some_and(|p| p.model == model) && backlight::supported(pid)
        });
        let pid = matches.next()?;
        matches.next().is_none().then_some(pid)
    }
    fn destinations(&self) -> Vec<(Destination, String)> {
        use Destination::*;
        let choices = self.stored_choices();
        let mut items = vec![];
        for model in choices.iter().map(|s| s.model).collect::<BTreeSet<_>>() {
            let name = games::device_name(model);
            for s in choices.iter().filter(|s| s.model == model) {
                items.push((
                    Profile {
                        model,
                        slot: s.slot.clone(),
                        scene: None,
                    },
                    format!("{name} · {}", s.name),
                ));
            }
            if choices.iter().filter(|s| s.model == model).count() > 1 {
                for backward in [false, true] {
                    items.push((
                        Cycle { model, backward },
                        format!(
                            "{name} · {}",
                            if backward {
                                tr("Cycle down")
                            } else {
                                tr("Cycle up")
                            }
                        ),
                    ));
                }
            }
        }
        for action in sound::CYCLE {
            items.push((Speakers(action), tr(action.label()).to_owned()));
        }
        for action in crate::catalog::levels::MicAction::ALL {
            items.push((Mic(action), tr(action.name()).into()));
        }
        if !self.brightness_targets().is_empty() {
            for action in backlight::Action::ALL {
                items.push((
                    GlobalBrightness(action),
                    tr(brightness::label(action)).into(),
                ));
            }
        }
        for &model in backlight::models() {
            if self.backlight_pid(model).is_some() {
                for action in backlight::Action::ALL {
                    items.push((
                        Backlight { model, action },
                        format!("{} · {}", games::device_name(model), tr(action.name())),
                    ));
                }
            }
        }
        for s in self.sensors() {
            use Adjustment::*;
            for action in [
                Next,
                Previous,
                CycleUp,
                CycleDown,
                Increase,
                Decrease,
                Clutch([800; 2]),
                OnTheFly,
            ] {
                if s.accepts(action)
                    && (cfg!(any(windows, target_os = "macos")) || action != OnTheFly)
                {
                    items.push((
                        Sensitivity {
                            model: s.model,
                            action,
                        },
                        sensitivity::label(s.model, action),
                    ));
                }
            }
        }
        let pid = crate::catalog::onboard::joystick::PID;
        if self.hardware.connected.contains(&pid)
            && let Some(p) = PRODUCTS.get(&pid)
            && let Some(set) = self.library.products.get(&p.model)
        {
            for (&slot, maps) in &set.keymaps {
                if let Some(key) = set.stored_slots.get(&slot) {
                    let mut add = |action: MapAction, label: String| {
                        items.push((
                            Keymap {
                                pid,
                                slot: key.clone(),
                                action,
                            },
                            trf!("{0} · Slot {1} · {2}", p.name, slot, label),
                        ));
                    };
                    for action in MapAction::STEPS {
                        add(action, notice(action.label()));
                    }
                    for (&id, name) in maps {
                        for action in [MapAction::Select(id), MapAction::Hold(id)] {
                            add(action, format!("{} · {name}", notice(action.label())));
                        }
                    }
                }
            }
        }
        let scenes = self.room_scenes();
        if !scenes.is_empty() {
            for choice in [studio::Choose::Up, studio::Choose::Down] {
                let label = choice.label();
                items.push((Room(choice), label));
            }
        }
        for (name, p) in scenes {
            let all = studio::Choose::Specific(name.clone());
            let label = all.label();
            items.push((Room(all), label));
            for target in self.scene_outputs() {
                if self.can_play_target(target) && self.scene_supported(&p, target) {
                    let text = studio::output_name(target);
                    items.push((
                        Lighting {
                            target,
                            name: name.clone(),
                        },
                        trf!("{0} lighting · {1}", text, name),
                    ));
                }
            }
        }
        for m in &self.library.macros {
            if let Some(&revision) = self.revisions().get(&m.name) {
                items.push((
                    Macro {
                        name: m.name.clone(),
                        revision,
                        method: Playback::Once,
                    },
                    trf!("Macro · {0}", m.name),
                ));
            }
        }
        if self.mixer_available() {
            for (&id, p) in &self.mixer_presets().presets {
                items.push((Mixer(id), trf!("Stream Mixer · {0}", p.name)));
            }
        }
        items
    }
    // Polling consumes a hotkey. Launches run on their own thread and do
    // not need the hardware worker's pending request to finish.
    fn dispatch_ready(action: &Destination, pending: bool, dimming: bool) -> bool {
        !pending
            || matches!(
                action,
                Destination::Launch(_)
                    | Destination::Macro { .. }
                    | Destination::MouseButton6 { .. }
            )
            || (dimming && matches!(action, Destination::GlobalBrightness(_)))
    }
    fn run_shortcut(
        &mut self,
        ctx: &Context,
        key: Chord,
        action: Destination,
        at: std::time::Instant,
    ) {
        use Destination::*;
        if self.hardware.lighting_disabled && action.lighting_only() {
            return;
        }
        let options = self.stored_choices();
        let selected = match action {
            Profile { model, slot, scene } => {
                let mut matched = options
                    .into_iter()
                    .filter(|s| s.model == model && slot.matches(&s.slot));
                let mut found = matched.next().filter(|_| matched.next().is_none());
                if let Some((target, title)) = scene
                    && !self.hardware.lighting_disabled
                    && let Some(selected) = &mut found
                {
                    selected.origin = switching::Origin::Shortcut(target, title);
                }
                found
            }
            Mixer(id) => {
                self.choose_mixer_preset(id);
                return;
            }
            AudioEq(action) => {
                self.send(Job::SpeakerPreset(action));
                return;
            }
            Speakers(action) => {
                self.send(Job::Speakers(Some(action)));
                return;
            }
            Mic(action) => {
                self.send(Job::Mic(action));
                return;
            }
            GlobalBrightness(action) => {
                self.queue_brightness(key, action);
                return;
            }
            Backlight { model, action } => {
                if let Some(pid) = self.backlight_pid(model) {
                    let expected = self.active_catalog_slot(pid);
                    self.send(Job::Backlight(backlight::Request {
                        pid,
                        action,
                        expected,
                    }));
                }
                return;
            }
            Sensitivity { model, action } => {
                if action == Adjustment::OnTheFly {
                    #[cfg(any(windows, target_os = "macos"))]
                    self.start_fly(key, model);
                    return;
                }
                if let Some(sensor) = self.shortcut_sensor(model) {
                    let (expected, expected_key) = if matches!(action, Adjustment::Clutch(_)) {
                        let Some(scope) = self.sensitivity_scope(sensor) else {
                            return;
                        };
                        (Some(scope.slot), scope.key)
                    } else if model == WIRED {
                        (Some(self.snap.slot), self.snap.active_key())
                    } else {
                        (
                            self.active_catalog_slot(sensor.pid),
                            self.switching.identities.get(&sensor.pid).cloned(),
                        )
                    };
                    self.send(Job::Sensitivity(crate::catalog::sensitivity::Request {
                        sensor,
                        action,
                        trigger: crate::catalog::sensitivity::Trigger::Key(key.usage),
                        expected,
                        expected_key,
                    }));
                }
                return;
            }
            Cycle { model, backward } => {
                self.cycle_profiles(model, backward);
                return;
            }
            Keymap { pid, slot, action } => {
                if action.valid(key.mods) && self.hardware.connected.contains(&pid) {
                    self.send(Job::SelectMap(pid, slot, action, key.usage));
                }
                return;
            }
            Room(choice) => {
                self.choose_scene(choice);
                return;
            }
            Lighting { target, name } => {
                self.toggle_shortcut_scene(target, name);
                return;
            }
            Launch(action) => {
                if let Err(e) = self.shortcuts.launching.start(ctx, at, action, None) {
                    self.info(format!("Could not launch shortcut. {e:#}"));
                }
                return;
            }
            Text(block) => {
                if self.shortcuts.playing.is_none()
                    && block.allowed(key, self.global_links())
                    && let Err(e) = block.paste(&mut self.shortcuts.clipboard)
                {
                    self.info(format!("{e:#}"));
                }
                return;
            }
            Combined(c) => {
                self.start_combination(key, c);
                return;
            }
            MouseButton6 { model } => {
                if self.button6_available(model) && self.shortcuts.button6.is_none() {
                    match playback::Session::button6(key, &self.wake) {
                        Ok(s) => self.shortcuts.button6 = Some(s),
                        Err(e) => self.info(e.to_string()),
                    }
                }
                return;
            }
            Macro {
                name,
                revision,
                method,
            } => {
                self.play_link(play::Request {
                    key,
                    name,
                    revision,
                    method,
                });
                return;
            }
        };
        if let Some(s) = selected {
            self.request_switch(s);
        } else {
            self.msg = "Shortcut unavailable. Refresh the device and its saved slots.".into();
        }
    }
    pub(super) fn poll_shortcuts(&mut self, ctx: &Context) {
        if self.closing || self.stopped {
            #[cfg(any(windows, target_os = "macos"))]
            {
                self.shortcuts.fly = None;
            }
            return;
        }
        if self.exit_after_io {
            self.shortcuts.suspend();
            return;
        }
        if self.recorder.is_some() {
            self.shortcuts.cancel_playback();
            self.shortcuts.button6 = None;
        }
        if let Some(error) = self.shortcuts.launching.error() {
            self.info(error);
        }
        if !self.desk.assignment && (self.page != Screen::Product || !self.product.assigning()) {
            self.reset_assignment_link();
        }
        #[cfg(target_os = "linux")]
        let portal = crate::hotkeys::wayland::session();
        #[cfg(not(target_os = "linux"))]
        let portal = false;
        // The portal cannot identify another app's window, but we can
        // always stop playback before it types into our own editor.
        let own_window = portal && ctx.input(|i| i.focused);
        if own_window {
            self.shortcuts.cancel_playback();
        }
        self.poll_button6(ctx);
        self.poll_shortcut_playback(ctx);
        if let Some(take) = &mut self.editor.game_take {
            #[cfg(any(windows, target_os = "macos"))]
            {
                self.shortcuts.fly = None;
            }
            self.shortcuts.revoke_launches();
            self.shortcuts.waiting.clear();
            self.shortcuts
                .registry
                .set(&self.wake, BTreeSet::from([take.key]));
            if self.shortcuts.registry.poll() == Some(take.key) {
                take.trigger(crate::foreground::target());
                ctx.request_repaint();
            }
            return;
        }
        // Keep portal grants across temporary pauses. The blocked branch
        // below drains notifications without dispatching them.
        let (keys, held) =
            if !portal && (keyboard::listening(ctx) || self.product.calibrating_switch()) {
                Default::default()
            } else {
                self.active_shortcuts()
            };
        self.shortcuts.held_sensitivity = held;
        #[cfg(target_os = "linux")]
        let keys = if portal {
            // The desktop must approve a proposed trigger before Save can
            // write it. Only a saved, enabled link can dispatch that trigger.
            let mut keys = keys;
            let mut routes: BTreeSet<_> = self
                .global_links()
                .iter()
                .filter(|l| l.enabled && keys.contains(&l.chord))
                .filter_map(|l| Some((l.chord, l.action.portal_kind()?)))
                .collect();
            if let Some(l) = &self.shortcuts.inline.link
                && let Some(kind) = l.action.portal_kind()
            {
                keys.insert(l.chord);
                routes.retain(|(key, _)| *key != l.chord);
                routes.insert((l.chord, kind));
            }
            self.shortcuts.registry.prepare_portal(&self.wake, routes);
            keys
        } else {
            keys
        };
        let mouse = Link::mouse_triggers(self.global_links());
        self.shortcuts
            .registry
            .set_with_mouse(&self.wake, keys, mouse);
        let blocked = self.recorder.is_some()
            || self.product.calibrating_switch()
            || self.macro_update_open()
            || self.welcome.is_some()
            || self.import_modal()
            || self.confirmation.is_some()
            || self.profile_menu.busy()
            || self.profile_name.is_some()
            || self.profile_removal.is_some()
            || self.onboard.is_some()
            || self.pair.busy()
            || self.desk.assignment
            || (self.page == Screen::Product && self.product.assigning())
            || (self.page == Screen::Shortcuts && self.shortcuts.editing.is_some())
            || keyboard::listening(ctx);
        if blocked {
            self.shortcuts.revoke_launches();
        }
        self.poll_speakers(ctx, blocked || own_window);
        self.poll_stand(ctx, blocked || own_window);
        if blocked {
            #[cfg(any(windows, target_os = "macos"))]
            self.stop_fly();
            self.shortcuts.waiting.clear();
            self.shortcuts.levels.clear();
            while self.shortcuts.registry.poll().is_some() {}
            return;
        }
        // Only device commands wait for the hardware worker. A macro or
        // mouse action must not sit behind a device read and then run in
        // a different foreground app.
        let mut device_dispatched = false;
        while let Some(waiting) = self.shortcuts.waiting.pop_front() {
            if !waiting.current(self) {
                continue;
            }
            if !self.scene_ready() {
                self.shortcuts.waiting.push_front(waiting);
                break;
            }
            self.run_shortcut(ctx, waiting.link.chord, waiting.link.action, waiting.at);
            device_dispatched = true;
            ctx.request_repaint();
            break;
        }
        // Coalesce consecutive detents while a prior adjustment is in
        // flight. Other commands still run at most once per frame.
        while let Some((key, at)) = self.shortcuts.registry.poll_timed() {
            if self
                .shortcuts
                .held_sensitivity
                .get(&key)
                .is_some_and(|binding| at < binding.since)
            {
                continue;
            }
            if let Some(link) = self
                .global_links()
                .iter()
                .find(|l| l.enabled && l.conflicts(key, false))
            {
                if own_window && matches!(link.action, Destination::Macro { .. }) {
                    continue;
                }
                #[cfg(target_os = "linux")]
                if portal
                    && !link
                        .action
                        .portal_kind()
                        .is_some_and(|kind| self.shortcuts.registry.approved(key, kind))
                {
                    continue;
                }
                let is_dial = matches!(link.action, Destination::GlobalBrightness(_));
                if link.action.must_wait(
                    device_dispatched || !self.shortcuts.waiting.is_empty(),
                    self.scene_ready(),
                    self.shortcuts.levels.running,
                ) {
                    if self.shortcuts.waiting.len() < 16 {
                        let waiting = Waiting {
                            at,
                            link: link.clone(),
                            targets: Targets::capture(self),
                        };
                        self.shortcuts.waiting.push_back(waiting);
                    }
                    continue;
                }
                if Self::dispatch_ready(
                    &link.action,
                    self.pending.is_some(),
                    self.shortcuts.levels.running,
                ) {
                    self.run_shortcut(ctx, key, link.action.clone(), at);
                    ctx.request_repaint();
                }
                if !is_dial {
                    break;
                }
            }
        }
        if !self.shortcuts.waiting.is_empty() {
            ctx.request_repaint_after(Duration::from_millis(15));
        }
        self.flush_brightness();
        #[cfg(any(windows, target_os = "macos"))]
        self.poll_fly(ctx);
    }
    pub(super) fn global_shortcuts(&mut self, ui: &mut Ui) {
        let mut next = self.global_links().to_vec();
        let actions = self.destinations();
        #[cfg(target_os = "linux")]
        let portal = crate::hotkeys::wayland::session();
        #[cfg(not(target_os = "linux"))]
        let portal = false;
        #[cfg(target_os = "linux")]
        let actions = if portal {
            actions
                .into_iter()
                .filter(|(a, _)| a.portal_kind().is_some())
                .collect()
        } else {
            actions
        };
        let mixer = self.mixer_presets().clone();
        let available = |a: &Destination| {
            actions
                .iter()
                .find(|(d, _)| d == a)
                .map(|(_, n)| n.clone())
                .unwrap_or_else(|| match a {
                    Destination::Profile {
                        model,
                        slot,
                        scene: Some((target, name)),
                    } => {
                        let label = actions
                            .iter()
                            .find_map(|(action, title)| {
                                matches!(
                                    action,
                                    Destination::Profile { model: m, slot: s, .. }
                                        if m == model && slot.matches(s)
                                )
                                    .then_some(title.as_str())
                            })
                            .unwrap_or(tr("Profile unavailable"));
                        format!("{label} + {} · {name}", studio::output_name(*target))
                    }
                    Destination::Profile { model, slot, .. } => {
                        trf!("{0} · Slot {1} · Unavailable", games::device_name(*model), slot.id)
                    }
                    Destination::Sensitivity { model, action } => sensitivity::label(*model, *action),
                    Destination::Mic(action) => tr(action.name()).into(),
                    Destination::Mixer(id) => mixer.presets.get(id).map_or_else(
                        || tr("Mixer preset unavailable").into(),
                        |p| trf!("Stream Mixer · {0} · Unavailable", p.name),
                    ),
                    Destination::AudioEq(a) => notice(a.choice.label()),
                    Destination::Speakers(action) => tr(action.label()).to_owned(),
                    Destination::Combined(c) => combined::title(c),
                    Destination::MouseButton6 { model } => trf!("{0} · Mouse Button 6 · All modifiers", games::device_name(*model)),
                    Destination::GlobalBrightness(action) => tr(brightness::label(*action)).into(),
                    Destination::Backlight { model, action } => {
                        trf!("{0} · {1} · Unavailable", games::device_name(*model), tr(action.name()))
                    }
                    Destination::Cycle { model, .. } => {
                        trf!("{0} · Cycle · Unavailable", games::device_name(*model))
                    }
                    Destination::Room(choice) => choice.label(),
                    Destination::Lighting { name, .. } => {
                        trf!("Lighting · {0} · Unavailable", name)
                    }
                    Destination::Keymap { action, .. } => trf!("{0} · Unavailable", notice(action.label())),
                    Destination::Macro { name, revision, method } => {
                        if actions
                            .iter()
                            .any(|(a, _)| matches!(a,Destination::Macro{name:n,revision:r,..} if name==n && revision==r))
                        {
                            trf!("Macro · {0} · {1}", name, notice(method.detail()))
                        } else {
                            trf!("Macro · {0} · Review required", name)
                        }
                    }
                    Destination::Launch(a) => a.label(),
                    Destination::Text(block) => block.label(),
                })
        };
        let mut remove = None;
        card(ui, |ui| {
            heading(ui, tr("Global shortcuts"));
            #[cfg(target_os = "linux")]
            if portal {
                caption(ui, tr(crate::hotkeys::wayland::NOTICE));
                if self
                    .shortcuts
                    .registry
                    .errors
                    .values()
                    .any(|e| e != crate::hotkeys::wayland::PENDING)
                    && small(ui, tr("Retry Wayland access")).clicked()
                {
                    self.shortcuts
                        .registry
                        .prepare_portal(&self.wake, BTreeSet::new());
                }
            }
            if !portal {
                caption(
                    ui,
                    tr(
                        "Use a keyboard shortcut or the same Hotkey on a Stream Deck. Keep UnSynapsed running, even in the tray.",
                    ),
                );
            }
            for (i, l) in next.iter_mut().enumerate() {
                ui.push_id(i, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.checkbox(&mut l.enabled, l.chord.label());
                        let label = ui.label(available(&l.action));
                        if let Destination::Launch(a) = &l.action {
                            label.on_hover_text(a.display());
                        }
                        if !l.mouse6() && small(ui, tr("Edit")).clicked() {
                            self.shortcuts.editing = Some(Draft {
                                old: Some(l.chord),
                                key: l.chord,
                                action: Some(l.action.clone()),
                                picker: None,
                            });
                        }
                        if small(ui, tr("Remove")).clicked() {
                            remove = Some(i);
                        }
                    });
                    if l.mouse6() && !playback::Session::supports_button6() {
                        caption(ui, tr("Mouse Button 6 needs macOS or a local X11 session."));
                    }
                    if let Some(e) = self.shortcuts.registry.errors.get(&l.chord) {
                        #[cfg(target_os = "linux")]
                        if e == crate::hotkeys::wayland::PENDING {
                            caption(ui, notice(e));
                            return;
                        }
                        ui.colored_label(Color32::LIGHT_RED, notice(e));
                    }
                });
            }
            if let Some(i) = remove {
                next.remove(i);
                self.shortcuts.editing = None;
            }
            if let Some(d) = &mut self.shortcuts.editing {
                ui.separator();
                let mut close = false;
                if let Some((usage, mods)) = keyboard::field(ui, &d.key.label(), |usage, mods| {
                    Chord { usage, mods }.valid()
                        && crate::catalog::onboard::local::supports_key(usage)
                }) {
                    d.key = Chord { usage, mods };
                }
                ui.horizontal_wrapped(|ui| {
                    for (i, &modifier) in MODS.iter().enumerate().take(4) {
                        if ui
                            .selectable_label(d.key.mods & (1 << i) != 0, modifier)
                            .clicked()
                        {
                            d.key.mods ^= 1 << i;
                        }
                    }
                    ComboBox::from_id_salt("global-key")
                        .selected_text(key_name(d.key.usage))
                        .width(98.)
                        .show_ui(ui, |ui| {
                            for usage in (58..=68).chain(104..=115).chain(4..=39) {
                                if crate::catalog::onboard::local::supports_key(usage) {
                                    ui.selectable_value(&mut d.key.usage, usage, key_name(usage));
                                }
                            }
                        });
                    ComboBox::from_id_salt("global-action")
                        .width(330.)
                        .truncate()
                        .selected_text(
                            d.action
                                .as_ref()
                                .map_or_else(|| tr("Choose a device action").into(), &available),
                        )
                        .show_ui(ui, |ui| {
                            if !portal && ui.button(tr("Text Function")).clicked() {
                                d.action = Some(Destination::Text(Default::default()));
                                d.picker = None;
                                ui.close();
                            }
                            for (a, n) in &actions {
                                ui.selectable_value(&mut d.action, Some(a.clone()), n);
                            }
                        });
                });
                if let Some(Destination::Profile { scene, .. }) = &mut d.action {
                    assignments::with_lighting(ui, scene, &actions);
                }
                if !portal && let Some(action) = launch::choose(ui, &mut d.picker) {
                    d.action = Some(Destination::Launch(action));
                }
                if let Some(Destination::Launch(action)) = &d.action {
                    ui.add(Label::new(action.display()).wrap());
                }
                let text_ok = if let Some(Destination::Text(block)) = &mut d.action {
                    block.editor(ui);
                    if d.key.mods != 0 {
                        caption(ui, tr("Choose a function key without modifiers."));
                    }
                    if next.iter().any(|l| l.enabled && l.chord == playback::PASTE) {
                        caption(ui, tr("Remove the shortcut assigned to Paste first."));
                    }
                    block.allowed(d.key, &next)
                } else {
                    d.key != playback::PASTE
                        || !next
                            .iter()
                            .any(|l| l.enabled && matches!(l.action, Destination::Text(_)))
                };
                let valid_clutch = d
                    .action
                    .as_mut()
                    .is_none_or(|a| sensitivity::editor(ui, a, d.key));
                let used = next
                    .iter()
                    .any(|l| Some(l.chord) != d.old && l.conflicts(d.key, false));
                let macro_approved = if let Some(Destination::Macro {
                    name,
                    revision,
                    method,
                }) = &mut d.action
                {
                    let structured = self
                        .library
                        .macros
                        .iter()
                        .find(|m| &m.name == name)
                        .is_some_and(|m| matches!(m.steps.first(), Some(Step::Part(_))));
                    if !structured {
                        // Keep device-only options editable on links already made
                        // in Customize. Global shortcuts do not offer these.
                        let existing = d
                            .old
                            .and_then(|chord| next.iter().find(|l| l.chord == chord))
                            .and_then(|l| {
                                if let Destination::Macro { method, .. } = l.action {
                                    Some(method)
                                } else {
                                    None
                                }
                            });
                        playback_editor(
                            ui,
                            method,
                            existing == Some(Playback::Held),
                            true,
                            existing == Some(Playback::Queue),
                        );
                    }
                    let current = actions
                        .iter()
                        .any(|(a, _)| matches!(a,Destination::Macro{name:n,revision:r,..} if n==name && r==revision));
                    let mut triggers = next
                        .iter()
                        .filter(|l| l.enabled && Some(l.chord) != d.old)
                        .map(|l| l.chord)
                        .collect::<Vec<_>>();
                    triggers.push(d.key);
                    let check = playback::check(name, &self.library.macros, *revision, &triggers);
                    if let Err(e) = &check {
                        caption(ui, notice(e.to_string()));
                    }
                    current && check.is_ok() && (!structured || *method == Playback::Once)
                } else {
                    true
                };
                let macro_action = matches!(d.action, Some(Destination::Macro { .. }));
                let combined = matches!(d.action, Some(Destination::Combined(_)));
                if combined {
                    caption(
                        ui,
                        tr(
                            "Choose a function key on its own. Edit the key and mouse commands in Customize.",
                        ),
                    );
                }
                let approved = if let Some(Destination::Keymap { action, .. }) = &d.action {
                    if matches!(action, MapAction::Hold(_)) {
                        caption(
                            ui,
                            tr(
                                "Choose a function key without modifiers. Release it to switch back.",
                            ),
                        );
                    }
                    action.valid(d.key.mods)
                } else if combined {
                    d.key.mods == 0
                } else {
                    !macro_action || (d.key.mods == 0 && macro_approved)
                };
                if macro_action {
                    #[cfg(target_os = "linux")]
                    caption(
                        ui,
                        tr("Unicode text rows replace the clipboard and paste with Ctrl+V."),
                    );
                    caption(
                        ui,
                        tr(
                            "Use a function key on its own. Changing the active app stops playback and clears the queue. After an edit, reselect the macro to approve its new actions.",
                        ),
                    );
                }
                if used {
                    ui.label(tr("This key combination already has an action."));
                }
                if !d.key.valid() {
                    ui.label(tr("Use Ctrl, Alt or Super with letters and numbers."));
                }
                #[cfg(target_os = "linux")]
                let approved = approved
                    && (!portal
                        || d.action
                            .as_ref()
                            .and_then(Destination::portal_kind)
                            .is_some_and(|kind| kind.accepts(d.key)));
                ui.horizontal_wrapped(|ui| {
                    close = command(ui, tr("Cancel")).clicked();
                    if primary(
                        ui,
                        tr("Save"),
                        d.picker.is_none()
                            && valid_clutch
                            && text_ok
                            && approved
                            && d.key.valid()
                            && !used
                            && d.action.is_some(),
                    ) && let Some(a) = &d.action
                    {
                        let l = Link {
                            chord: d.key,
                            enabled: true,
                            action: a.clone(),
                        };
                        if let Some(i) = next
                            .iter()
                            .position(|existing| Some(existing.chord) == d.old)
                        {
                            next[i] = l;
                        } else {
                            next.push(l);
                        }
                        close = true;
                    }
                });
                if close {
                    self.shortcuts.editing = None;
                }
            } else if next.len() < 64 && command(ui, tr("Add shortcut")).clicked() {
                let key = (0..8)
                    .flat_map(|mods| (104..=115).map(move |usage| Chord { mods, usage }))
                    .find(|k| {
                        crate::catalog::onboard::local::supports_key(k.usage)
                            && !next.iter().any(|l| l.conflicts(*k, false))
                    })
                    .unwrap_or(Chord { usage: 58, mods: 7 });
                self.shortcuts.editing = Some(Draft {
                    old: None,
                    key,
                    action: None,
                    picker: None,
                });
            }
        });
        if next != self.global_links() && Link::valid(&next) {
            self.shortcuts.sequences.clear();
            self.save_global_links(next);
        }
    }
}
impl Destination {
    fn lighting_only(&self) -> bool {
        matches!(
            self,
            Self::Room(_)
                | Self::Lighting { .. }
                | Self::Backlight { .. }
                | Self::GlobalBrightness(_)
        )
    }

    fn must_wait(&self, queued: bool, ready: bool, dimming: bool) -> bool {
        self.device_shortcut()
            && (queued || !(ready || (dimming && matches!(self, Self::GlobalBrightness(_)))))
    }

    fn device_shortcut(&self) -> bool {
        self.lighting_only() || matches!(self, Self::Profile { .. } | Self::Cycle { .. })
    }

    #[cfg(target_os = "linux")]
    fn portal_kind(&self) -> Option<crate::hotkeys::wayland::Kind> {
        use crate::hotkeys::wayland::Kind;
        match self {
            Self::Macro { .. } => Some(Kind::Macro),
            Self::Profile { .. } | Self::Cycle { .. } => Some(Kind::Profile),
            _ if self.lighting_only() => Some(Kind::Lighting),
            _ => None,
        }
    }
}

struct Waiting {
    at: std::time::Instant,
    link: Link,
    targets: Targets,
}

#[derive(PartialEq, Eq)]
struct Targets {
    units: Vec<crate::catalog::units::Unit>,
    current: Option<crate::catalog::units::Unit>,
    // A single device or receiver can reconnect without changing the list
    // of numbered workspaces. A second paired device can change dock limits.
    arrivals: BTreeMap<u16, crate::catalog::units::Unit>,
    radios: crate::pairing::radio::Routes,
    shared_dock: bool,
    slots: BTreeMap<u16, Option<u8>>,
    identities: BTreeMap<u16, Slot>,
    mouse: Option<(u16, u8, Option<Slot>)>,
}
impl Targets {
    fn capture(app: &App) -> Self {
        Self {
            units: app.hardware.units.clone(),
            current: app.devices.current.map(|(id, _)| id),
            arrivals: app.hardware.arrivals.clone(),
            radios: app.hardware.radios.clone(),
            shared_dock: app.hardware.shared_dock,
            slots: app
                .hardware
                .connected
                .iter()
                .map(|&pid| (pid, app.active_catalog_slot(pid)))
                .collect(),
            identities: app.switching.identities.clone(),
            mouse: app
                .online
                .then(|| (app.pid, app.snap.slot, app.current_mouse_slot())),
        }
    }
}
impl Waiting {
    fn current(&self, app: &App) -> bool {
        #[cfg(target_os = "linux")]
        if crate::hotkeys::wayland::session()
            && !self
                .link
                .action
                .portal_kind()
                .is_some_and(|kind| app.shortcuts.registry.approved(self.link.chord, kind))
        {
            return false;
        }
        self.at.elapsed() < crate::hotkeys::TRIGGER_LIFETIME
            && app.shortcuts.registry.registered(self.link.chord)
            && app.global_links().contains(&self.link)
            && self.targets == Targets::capture(app)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(target_os = "linux")]
    #[test]
    fn wayland_device_shortcuts_exclude_launch_text_mouse_and_other_controls() {
        use crate::hotkeys::wayland::Kind;
        let cycle = Destination::Cycle {
            model: 0xcc,
            backward: false,
        };
        let brightness = Destination::GlobalBrightness(backlight::Action::Down);
        assert_eq!(cycle.portal_kind(), Some(Kind::Profile));
        assert_eq!(brightness.portal_kind(), Some(Kind::Lighting));
        for action in [
            Destination::Launch(Launch::Program {
                file: "viewer".into(),
                revision: [1; 32],
            }),
            Destination::Text(Default::default()),
            Destination::MouseButton6 { model: 0xcc },
            Destination::Mixer(1),
        ] {
            assert_eq!(action.portal_kind(), None);
        }
    }
    #[test]
    fn launch_hotkeys_survive_an_unrelated_device_request() {
        let launch = Destination::Launch(Launch::Program {
            file: std::path::PathBuf::from("viewer.exe"),
            revision: [1; 32],
        });
        let cycle = Destination::Cycle {
            model: 0xcc,
            backward: false,
        };
        assert!(App::dispatch_ready(&launch, true, false));
        assert!(!launch.device_shortcut());
        assert!(cycle.device_shortcut());
        for independent in [
            launch,
            Destination::MouseButton6 { model: 0xcc },
            Destination::Macro {
                name: "Tap".into(),
                revision: [1; 32],
                method: Playback::Once,
            },
        ] {
            assert!(!independent.must_wait(true, false, false));
            assert!(App::dispatch_ready(&independent, true, false));
        }
        assert!(cycle.must_wait(true, true, false));
        assert!(cycle.must_wait(false, false, false));
        assert!(!cycle.must_wait(false, true, false));
        assert!(!App::dispatch_ready(&cycle, true, false));
        assert!(App::dispatch_ready(&cycle, false, false));
    }
    #[test]
    fn deferred_device_keys_do_not_follow_a_reconnect_or_changed_slot() {
        use crate::catalog::units::Unit;
        let mut app = App::workspace(&Context::default());
        let pid = 0x0205;
        app.hardware.connected = vec![pid];
        app.hardware.units = vec![Unit::new(pid, b"unit", 1)];
        app.switching.observed.insert(pid, 1);
        let before = Targets::capture(&app);
        assert!(before == Targets::capture(&app));
        app.hardware.units[0] = Unit::new(pid, b"unit", 2);
        assert!(before != Targets::capture(&app));
        app.hardware.units[0] = Unit::new(pid, b"unit", 1);
        app.switching.observed.insert(pid, 2);
        assert!(before != Targets::capture(&app));
    }
    #[test]
    fn deferred_device_keys_expire_when_a_single_usb_device_is_replaced() {
        use crate::catalog::units::Unit;
        let mut app = App::workspace(&Context::default());
        let pid = 0x028d;
        app.hardware.connected = vec![pid];
        app.hardware
            .arrivals
            .insert(pid, Unit::new(pid, b"board", 1));
        let before = Targets::capture(&app);
        assert!(before == Targets::capture(&app));
        for (name, arrival) in [(b"board", 2), (b"other", 1)] {
            app.hardware
                .arrivals
                .insert(pid, Unit::new(pid, name, arrival));
            assert!(before != Targets::capture(&app));
        }
    }

    #[test]
    fn deferred_device_keys_expire_on_receiver_replug_or_changed_sharing() {
        use crate::catalog::units::Unit;
        let mut app = App::workspace(&Context::default());
        let child = 0x02d5;
        app.hardware.connected = vec![DOCK, child];
        app.hardware.radios.insert(child, DOCK);
        app.hardware
            .arrivals
            .insert(DOCK, Unit::new(DOCK, b"dock", 1));
        let before = Targets::capture(&app);
        app.hardware.shared_dock = true;
        assert!(before != Targets::capture(&app));
        app.hardware.shared_dock = false;
        assert!(before == Targets::capture(&app));
        app.hardware
            .arrivals
            .insert(DOCK, Unit::new(DOCK, b"dock", 2));
        assert!(before != Targets::capture(&app));
    }

    #[test]
    fn lighting_opt_out_preserves_profile_shortcuts_and_skips_their_scenes() {
        let mut app = App::workspace(&Context::default());
        app.online = true;
        app.snap.slot = 1;
        let target = crate::studio::Output::Mouse;
        assert!(app.can_play_target(target));
        app.set_lighting_management(false);
        assert!(!app.can_play_target(target));
        assert!(app.brightness_targets().is_empty());
        assert!(Destination::GlobalBrightness(backlight::Action::Toggle).lighting_only());
        let profile = Destination::Profile {
            model: WIRED,
            slot: Slot::named(1, "Example"),
            scene: Some((target, "Stars".into())),
        };
        assert!(!profile.lighting_only());
        app.set_lighting_management(true);
        assert!(app.can_play_target(target));
    }
    #[test]
    fn lighting_shortcuts_follow_only_the_selected_scene() {
        let mut link = Link {
            chord: Chord {
                usage: 104,
                mods: 7,
            },
            action: Destination::Lighting {
                target: crate::studio::Output::Dock,
                name: "Stars".into(),
            },
            enabled: true,
        };
        link.rename_scene("Other", "Blank");
        assert!(link.uses_scene("Stars"));
        link.rename_scene("Stars", "Sky");
        assert!(link.uses_scene("Sky"));
        assert!(link.uses_output(crate::studio::Output::Dock));
    }
    #[test]
    fn named_shortcuts_are_hardware_bindings() {
        for item in windows_shortcuts() {
            let data = item.binding.encode().unwrap();
            assert!(matches!(data[0], 2 | 10));
        }
    }
    #[test]
    fn repeated_chords_fail_validation() {
        let l = Link {
            chord: Chord {
                usage: 104,
                mods: 0,
            },
            enabled: true,
            action: Destination::Cycle {
                model: WIRED,
                backward: false,
            },
        };
        assert!(Link::valid(std::slice::from_ref(&l)));
        assert!(!Link::valid(&[l.clone(), l]));
    }
}
