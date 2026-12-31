//! Plain shortcuts are ordinary firmware actions. Inter-device actions use
//! an explicitly registered desktop shortcut, kept out of imported profiles.
use super::*;
use crate::bindings::keymaps::Action as MapAction;
use crate::catalog::backlight;
use crate::launcher::Launch;
mod apps;
mod assignments;
mod brightness;
mod camera;
mod check;
pub(super) mod combined;
pub(super) mod keymaps;
#[cfg(any(windows, target_os = "linux"))]
mod media_row;
use crate::bindings::combined::Combined;
mod controls;
pub(super) mod dials;
mod launch;
mod local;
pub(super) use local::Initiator;
mod play;
use crate::bindings::playback::Playback;
mod on_the_fly;
mod pad;
mod presets;
mod room;
mod search;
pub(super) mod sensitivity;
mod sound;
pub(super) mod stand;
mod text;
#[cfg(target_os = "linux")]
mod wayland;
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
    HorizontalScroll {
        model: u16,
        right: bool,
    },
    WheelButton(Box<sensitivity::WheelButton>),
    Mic(crate::catalog::levels::MicAction),
    Speakers(crate::catalog::levels::outputs::Action),
    Local(Box<crate::bindings::switch::Local>),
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
    NextPad {
        blade: u16,
    },
    GlobalBrightness(backlight::Action),
    Backlight {
        model: u16,
        action: backlight::Action,
    },
    Hypershift {
        pid: u16,
    },
    LocalKeymap {
        pid: u16,
        action: MapAction,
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
    CameraView(crate::catalog::camera::shortcut::Action),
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
fn keypad_target(pid: u16) -> bool {
    PRODUCTS
        .get(&pid)
        .is_some_and(|p| crate::catalog::onboard::inputs::layer_target(p.model))
        && crate::catalog::onboard::local::supported(pid)
}

fn shift_title(pid: u16) -> String {
    trf!("{0} · Hold Hypershift", games::device_name(pid))
}
fn local_map_title(pid: u16, action: MapAction) -> String {
    format!(
        "{} · {} · {}",
        games::device_name(pid),
        tr("Local playback"),
        notice(action.label())
    )
}

impl Link {
    pub(super) fn targets_local_profile(&self, model: u16, name: &str) -> bool {
        matches!(&self.action, Destination::Local(l) if l.model == model && l.name == name)
    }

    pub(super) fn local_switch_trigger(&self, model: u16, name: &str) -> Option<String> {
        self.targets_local_profile(model, name)
            .then(|| self.chord.label())
    }

    pub(super) fn macro_name(&self) -> Option<&str> {
        match &self.action {
            Destination::Macro { name, .. } => Some(name),
            _ => None,
        }
    }

    pub(super) fn camera_view(&self) -> Option<(Chord, &crate::catalog::camera::shortcut::Action)> {
        match &self.action {
            Destination::CameraView(action) => Some((self.chord, action)),
            _ => None,
        }
    }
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
        if let Destination::Local(local) = &mut self.action
            && let Some(scene) = &mut local.scene
            && scene.name == old
        {
            scene.name = new.into();
        }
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
            || matches!(&self.action, Destination::Local(target) if target.scene.as_ref().is_some_and(|s| s.name == scene))
    }
    pub(super) fn uses_output(&self, o: crate::studio::Output) -> bool {
        self.enabled
            && (matches!(&self.action, Destination::Room(_))
                || matches!(&self.action, Destination::Local(target) if target.scene.as_ref().is_some_and(|s| s.target == o))
                || matches!(&self.action,Destination::Lighting{target,..}|Destination::Profile{scene:Some((target,_)),..} if *target==o))
    }
    pub(super) fn valid(links: &[Self]) -> bool {
        let mut seen = BTreeSet::new();
        links.len() <= 64
            && links.iter().all(|e| {
                e.chord.valid()
                    && seen.insert(e.chord)
                    && match &e.action {
                        Destination::Local(local) => local.validate().is_ok(),
                        Destination::Profile { slot, scene, .. } => {
                            slot.id > 0 && scene.as_ref().is_none_or(|(_, s)| !s.trim().is_empty())
                        }
                        Destination::Hypershift { pid } => e.chord.mods == 0 && keypad_target(*pid),
                        Destination::LocalKeymap { pid, action } => {
                            crate::product::keymaps::isolated(*pid)
                                && MapAction::STEPS.contains(action)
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
                        Destination::CameraView(a) => a.valid() && links.iter().filter(|l| {
                            matches!(&l.action, Destination::CameraView(b) if a.same_slot(b))
                        }).count() == 1,
                        Destination::NextPad { blade } => pad::supported(*blade),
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
                        Destination::HorizontalScroll { model, .. } => {
                            e.chord.mods == 0
                                && (104..=115).contains(&e.chord.usage)
                                && PRODUCTS.get(model).is_some_and(|p| p.model == *model)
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
                        Destination::WheelButton(button) => button.valid(e.chord),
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
pub(super) fn macro_notice(ui: &mut Ui) {
    caption(
        ui,
        tr(
            "Some games ignore software input or prohibit macros. Check the game’s rules before playing.",
        ),
    );
}

pub(super) fn text_route(desktop: bool) -> &'static str {
    if !desktop {
        tr("Onboard macros and local key mappings type text using a US keyboard layout.")
    } else if cfg!(target_os = "linux") {
        tr("Desktop macro shortcuts replace the clipboard and paste text with Ctrl+V.")
    } else {
        tr("Desktop macro shortcuts send literal text without changing the clipboard.")
    }
}

#[derive(Default)]
pub(super) struct State {
    pub registry: Registry,
    tester: Option<crate::hotkeys::Tester>,
    #[cfg(target_os = "linux")]
    source_choice: Option<crate::catalog::units::Unit>,
    #[cfg(any(windows, target_os = "linux"))]
    media_row: media_row::State,
    sensitivity: BTreeMap<Chord, sensitivity::Registration>,
    wheel_readings: sensitivity::WheelReadings,
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    wheel_access: sensitivity::WheelAccess,
    editing: Option<Draft>,
    inline: assignments::Inline,
    scroll: Option<Box<assignments::PendingScroll>>,
    unavailable: BTreeSet<Chord>,
    launching: launch::Running,
    clipboard: Option<arboard::Clipboard>,
    playing: Option<playback::Session>,
    toggle_at: Option<std::time::Instant>,
    last_macro: Option<play::Report>,
    macro_attempt: u64,
    stop_error: Option<String>,
    // Mouse Button 6 has its own down/up lifetime. Macro cancellation,
    // sequencing and queue advancement must never release this button.
    button6: Option<playback::Session>,
    fly: Option<on_the_fly::Gesture>,
    device_step: Option<(RequestId, playback::controls::Request)>,
    arrivals: controls::Arrivals,
    devices: controls::Devices,
    queue: play::Queue,
    waiting: VecDeque<Waiting>,
    levels: brightness::Pending,
    pad: pad::Status,
    camera: BTreeMap<Chord, camera::Registration>,
    room: room::Grants,
    pub(super) speakers:
        Option<Result<std::sync::Arc<crate::catalog::levels::outputs::List>, String>>,
    speaker_watch: sound::Watch,
    stand: stand::State,
    writer: playback::Writer,
    revisions: std::cell::OnceCell<Revisions>,
    sequences: BTreeMap<Chord, ([u8; 32], usize)>,
}
#[derive(Default)]
struct Revisions {
    hashes: BTreeMap<String, [u8; 32]>,
    text: BTreeSet<[u8; 32]>,
    #[cfg(target_os = "linux")]
    access: BTreeMap<[u8; 32], crate::hotkeys::wayland::Kind>,
}
impl State {
    #[cfg(target_os = "linux")]
    fn route(&self, action: &Destination) -> Option<crate::hotkeys::wayland::Kind> {
        // A macro proposal, saved shortcut and queued press must match
        // the same reviewed revision and its exact device permissions.
        if let Destination::Macro { name, revision, .. } = action {
            let review = self.revisions.get()?;
            if review.hashes.get(name) != Some(revision) {
                return None;
            }
            return review.access.get(revision).copied();
        }
        action.portal_kind()
    }
    #[cfg(any(windows, target_os = "macos"))]
    pub(super) fn sensitivity_power_changed(&mut self) {
        self.pad = Default::default();
        self.camera.clear();
        // A resume or lost listener invalidates even a queued press or a
        // live button read completed against the previous power state.
        self.fly = None;
        self.sensitivity.clear();
        self.wheel_readings = Default::default();
        #[cfg(target_os = "macos")]
        self.wheel_access.clear();
        if let Some(pending) = &mut self.scroll {
            pending.revoke();
        }
    }

    pub(super) fn revoke_launches(&mut self) {
        self.launching.revoke();
    }

    fn discard_pending(&mut self) {
        self.tester = None;
        self.waiting.clear();
        self.levels.clear();
        self.registry.discard_pending();
    }

    // Only the active workspace polls these system-wide listeners. Releasing
    // them also discards queued input before another workspace claims a key.
    // This is independent of the window's visibility and local device playback.
    pub(super) fn suspend(&mut self) {
        self.tester = None;
        self.pad = Default::default();
        self.camera.clear();
        self.revoke_launches();
        self.cancel_playback();
        self.cancel_button6();
        self.fly = None;
        self.waiting.clear();
        self.levels.clear();
        self.stand.suspend();
        self.speaker_watch = Default::default();
        self.sensitivity.clear();
        self.wheel_readings.cancel_pending();
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        self.wheel_access.clear();
        if let Some(pending) = &mut self.scroll {
            pending.revoke();
        }
        #[cfg(target_os = "linux")]
        let source = self.registry.wayland_source();
        self.registry = Registry::default();
        #[cfg(target_os = "linux")]
        self.registry.set_wayland_source(source);
    }

    // The foreground may already have suspended its listeners. A second
    // cancellation has no worker to join and cannot erase a failed release.
    pub(super) fn stop_for_exit(&mut self) -> bool {
        self.suspend();
        self.stop_error.is_none()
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
            && !self.inline.waiting_for_button
            && let Some(l) = &self.inline.link
            && l.action.portal_kind().is_some()
            && !self
                .route(&l.action)
                .is_some_and(|kind| self.registry.approved(l.chord, kind))
        {
            return true;
        }
        false
    }
    pub(super) fn blocker(&self) -> Option<&str> {
        if self.inline.waiting_for_button {
            return Some(tr(
                "Read the button on the active mouse before saving this shortcut.",
            ));
        }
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
    query: String,
    lights: room::Edit,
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
        self.shortcuts.last_macro = None;
        self.shortcuts.revisions.take();
        self.editor.playback_summary = None;
        self.shortcuts.sequences.clear();
    }
    fn reviewed_macros(&self) -> &Revisions {
        self.shortcuts.revisions.get_or_init(|| {
            let mut data = Revisions::default();
            for m in &self.library.macros {
                if let Ok(review) = playback::review(&m.name, &self.library.macros) {
                    data.hashes.insert(m.name.clone(), review.hash);
                    if review.contains_text {
                        data.text.insert(review.hash);
                    }
                    #[cfg(target_os = "linux")]
                    data.access.insert(review.hash, review.access);
                }
            }
            data
        })
    }

    fn revisions(&self) -> &BTreeMap<String, [u8; 32]> {
        &self.reviewed_macros().hashes
    }

    pub(super) fn macro_uses_text(&self, name: &str) -> bool {
        let reviewed = self.reviewed_macros();
        reviewed
            .hashes
            .get(name)
            .is_some_and(|id| reviewed.text.contains(id))
    }

    #[cfg(target_os = "linux")]
    fn portal_route(&self, action: &Destination) -> Option<crate::hotkeys::wayland::Kind> {
        if matches!(action, Destination::Macro { .. }) {
            self.reviewed_macros();
        }
        self.shortcuts.route(action)
    }
    pub(super) fn stop_fly(&mut self) {
        if let Some(gesture) = self.shortcuts.fly.take()
            && self.hardware.selected == Some(gesture.pid())
        {
            self.hardware.queue_read(gesture.pid());
        }
    }
    pub(super) fn holding_wheel(&self) -> bool {
        self.shortcuts.fly.is_some()
    }
    pub(super) fn fly_controls_pid(&self, pid: u16) -> bool {
        self.shortcuts
            .fly
            .as_ref()
            .is_some_and(|g| g.pid() == pid && g.same_target(self))
    }
    fn button6_available(&self, model: u16) -> bool {
        playback::Session::supports_button6() && self.shortcut_model_online(model)
    }
    fn shortcut_model_online(&self, model: u16) -> bool {
        if model == WIRED {
            return self.online;
        }
        crate::catalog::Product::catalog_model(model).is_some_and(|id| {
            self.hardware.connected.iter().any(|pid| {
                PRODUCTS
                    .get(pid)
                    .is_some_and(|p| p.model == id && !p.dedicated() && p.variant != "Shared")
            })
        })
    }
    // A registered key can go to the global listener instead of the field
    // or recorder. Keep portal grants, but discard their events.
    fn shortcut_requests(&mut self, ctx: &Context, portal: bool) -> (BTreeSet<Chord>, bool) {
        let capturing = self.refresh_macro_key_entry()
            || self.recorder.is_some()
            || self.product.calibrating_switch()
            || keyboard::listening(ctx);
        let (keys, held) = if !portal && capturing {
            Default::default()
        } else {
            self.active_shortcuts()
        };
        self.shortcuts.sensitivity = held;
        self.refresh_camera_shortcuts(&keys, capturing);
        #[cfg(any(windows, target_os = "linux"))]
        let keys = if !capturing || portal {
            keys.union(&self.shortcuts.media_row.keys)
                .copied()
                .collect()
        } else {
            keys
        };
        (keys, capturing)
    }

    fn available_chords(&self) -> BTreeSet<Chord> {
        self.active_shortcuts().0
    }
    // Never start a shifted-only session for a failed or unapproved shortcut.
    // The registered trigger is independent of the keypad's playback state.
    pub(super) fn shift_shortcuts(&self, pid: u16) -> BTreeSet<Chord> {
        if !keypad_target(pid) {
            return BTreeSet::new();
        }
        self.global_links()
            .iter()
            .filter(|l| {
                l.enabled
                    && matches!(l.action, Destination::Hypershift { pid: target } if target == pid)
                    && self.shortcuts.registry.registered(l.chord)
            })
            .map(|l| l.chord)
            .collect()
    }
    pub(super) fn keypad_arrival(&self, pid: u16) -> Option<crate::catalog::units::Unit> {
        if !crate::product::keymaps::isolated(pid)
            || self.hardware.inventory_failed()
            || self
                .hardware
                .connected
                .iter()
                .filter(|&&id| id == pid)
                .count()
                != 1
            || self.hardware.radios.contains_key(&pid)
        {
            return None;
        }
        let unit = self.hardware.arrival(pid)?;
        (unit.pid == pid
            && !unit.bluetooth
            && match self.devices.current {
                Some((current, _)) => current == unit,
                None => !self.hardware.units.iter().any(|u| u.pid == pid),
            })
        .then_some(unit)
    }
    fn local_maps_available(&self, pid: u16) -> bool {
        use crate::product::keymaps;
        self.keypad_arrival(pid).is_some()
            && self.library.products.get(&pid).is_some_and(|set| {
                let mut seen = BTreeSet::new();
                set.entries
                    .keys()
                    .filter_map(|n| keymaps::member(set, n))
                    .any(|m| {
                        !seen.insert(&m.bank)
                            && keymaps::members(set, &m.bank).is_ok_and(|v| v.len() > 1)
                    })
            })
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
                        Destination::Keymap { pid, .. } | Destination::Hypershift { pid } => {
                            self.hardware.connected.contains(pid)
                        }
                        Destination::LocalKeymap { pid, .. } => {
                            self.keypad_arrival(*pid).is_some_and(|unit| {
                                self.playback.get(pid).is_some_and(|s| s.can_step(unit))
                            })
                        }
                        Destination::MouseButton6 { model } => self.button6_available(*model),
                        Destination::Local(local) => self.shortcut_model_online(local.model),
                        Destination::HorizontalScroll { model, .. } => {
                            self.shortcut_model_online(*model)
                        }
                        Destination::Mixer(id) => {
                            self.mixer_available() && self.mixer_presets().presets.contains_key(id)
                        }
                        Destination::AudioEq(a) => self.hardware.connected.contains(&a.target.pid),
                        Destination::NextPad { blade } => self.pad_enabled(*blade),
                        Destination::CameraView(a) => self.camera_target(a).is_some(),
                        Destination::Sensitivity { .. } | Destination::WheelButton(_) => {
                            let Some(scope) = self.registration_scope(l) else {
                                return false;
                            };
                            let action = l.action.sensitivity().unwrap().1;
                            let previous = self.shortcuts.sensitivity.get(&l.chord);
                            held.insert(
                                l.chord,
                                sensitivity::Registration::bind(scope, action, previous),
                            );
                            true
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
            .chain(self.shortcuts.scroll.as_ref().and_then(|s| s.reserved()))
            .collect();
        (keys, held)
    }
    pub(super) fn shortcut_using(&self, blocked: impl Fn(u8) -> bool) -> Option<String> {
        self.global_links()
            .iter()
            .find(|l| l.enabled && l.chord.physical_usages().any(&blocked))
            .map(|l| l.chord.label())
    }
    pub(super) fn enabled_shortcut_keys(&self) -> BTreeSet<u8> {
        self.global_links()
            .iter()
            .filter(|link| link.enabled)
            .flat_map(|link| link.chord.physical_usages())
            .collect()
    }
    pub(super) fn assigned_shortcut(&self, k: Chord) -> bool {
        self.global_links()
            .iter()
            .any(|l| l.enabled && l.conflicts(k, false))
    }
    // Older settings can contain both shortcuts. Leave the global action
    // and the stored recording preference intact until the user edits one.
    pub(super) fn recording_conflict(&self) -> Option<Chord> {
        self.editor
            .record
            .shortcut
            .filter(|&key| self.assigned_shortcut(key))
    }
    fn recording_reservation(key: Chord) -> String {
        format!(
            "{} · {} · {}",
            tr("RECORD"),
            key.label(),
            tr("That shortcut is already in use.")
        )
    }
    pub(super) fn check_recording_reservation(&mut self, links: &[Link]) -> bool {
        // Allow an unrelated edit or a repair in a pre-existing file. Never
        // reserve a new colliding trigger with the OS, even temporarily.
        for key in self.record_reservations().into_iter().flatten() {
            if links.iter().any(|l| {
                l.enabled
                    && l.conflicts(key, false)
                    && !self
                        .global_links()
                        .iter()
                        .any(|old| old.enabled && old.chord == l.chord && old.conflicts(key, false))
            }) {
                self.info(Self::recording_reservation(key));
                return false;
            }
        }
        true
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
                    format!("{name} · {}", s.stored_label()),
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
        if !self.brightness_targets().is_empty() || self.has_live_light() {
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
            for action in sensitivity::choices(s, true, true) {
                items.push((
                    Sensitivity {
                        model: s.model,
                        action,
                    },
                    sensitivity::label(s.model, action),
                ));
            }
        }
        for pid in self
            .hardware
            .connected
            .iter()
            .copied()
            .collect::<BTreeSet<_>>()
        {
            if keypad_target(pid) {
                items.push((Hypershift { pid }, shift_title(pid)));
            }
            if self.local_maps_available(pid) {
                for action in MapAction::STEPS {
                    items.push((LocalKeymap { pid, action }, local_map_title(pid, action)));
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
    // Polling consumes a hotkey. A launch or local desktop action does not
    // need the hardware worker. Keep its original press and focus checks.
    fn dispatch_ready(action: &Destination, pending: bool, dimming: bool) -> bool {
        !pending
            || matches!(
                action,
                Destination::Launch(_)
                    | Destination::Local(_)
                    | Destination::Hypershift { .. }
                    | Destination::LocalKeymap { .. }
                    | Destination::Macro { .. }
                    | Destination::Combined(_)
                    | Destination::Text(_)
                    | Destination::Mixer(_)
                    | Destination::MouseButton6 { .. }
                    | Destination::HorizontalScroll { .. }
            )
            || (dimming && matches!(action, Destination::GlobalBrightness(_)))
    }
    fn run_shortcut(
        &mut self,
        ctx: &Context,
        key: Chord,
        action: Destination,
        at: std::time::Instant,
        expected: Option<&playback::Target>,
    ) {
        use Destination::*;
        if self.hardware.lighting_disabled && action.lighting_only() {
            return;
        }
        let selected = match action {
            Local(local) => {
                if let Err(e) = self
                    .local_origin(key)
                    .and_then(|source| self.run_local_shortcut(*local, source, at, expected))
                {
                    self.info(format!("{e:#}"));
                }
                return;
            }
            Profile { model, slot, scene } => {
                let mut matched = self
                    .stored_choices()
                    .into_iter()
                    .filter(|s| s.model == model && slot.matches(&s.slot));
                let mut found = matched.next().filter(|_| matched.next().is_none());
                if let Some((target, title)) = scene
                    && !self.output_paused(target)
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
            CameraView(action) => {
                self.run_camera_shortcut(key, action, at);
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
            NextPad { blade } => {
                self.run_pad_shortcut(key, blade, at);
                return;
            }
            GlobalBrightness(action) => {
                self.queue_brightness(key, action, at);
                return;
            }
            Backlight { model, action } => {
                if let Some(pid) = self.backlight_pid(model) {
                    let expected = self.active_catalog_slot(pid);
                    self.send(Job::Backlight(backlight::Request {
                        pid,
                        action,
                        expected,
                        identity: self
                            .switching
                            .identities
                            .get(&pid)
                            .filter(|key| Some(key.id) == expected)
                            .and_then(Slot::stable_identity),
                    }));
                }
                return;
            }
            Sensitivity { .. } | WheelButton(_) => {
                self.run_sensitivity_press(key, action, at);
                return;
            }
            Cycle { model, backward } => {
                self.cycle_profiles(model, backward);
                return;
            }
            Hypershift { pid } => {
                if let Some(session) = self.playback.get(&pid) {
                    session.hold_shift(&self.shortcuts.registry, key, at);
                }
                return;
            }
            LocalKeymap { pid, action } => {
                if let Some(unit) = self.keypad_arrival(pid)
                    && let Some(session) = self.playback.get(&pid)
                {
                    session.step_keymap(&self.library, unit, at, action);
                }
                return;
            }
            Keymap { pid, slot, action } => {
                if action.valid(key.mods) && self.hardware.connected.contains(&pid) {
                    self.send(Job::SelectMap(pid, slot, action, key.usage));
                }
                return;
            }
            Room(choice) => {
                self.choose_scene(key, choice, at);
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
                if self.shortcuts.playing.is_some() || !block.allowed(key, self.global_links()) {
                    return;
                }
                #[cfg(target_os = "linux")]
                if let Some(t @ playback::Target::Portal(_)) = expected {
                    match playback::Session::portal_text(key, t, &block.body, &self.wake) {
                        Ok(s) => self.shortcuts.playing = Some(s),
                        Err(e) => self.shortcuts.playback_failed(format!("{e:#}")),
                    }
                    return;
                }
                if let Err(e) = block.paste(&mut self.shortcuts.clipboard, expected) {
                    self.shortcuts.playback_failed(format!("{e:#}"));
                }
                return;
            }
            Combined(c) => {
                self.start_combination(key, c, expected);
                return;
            }
            HorizontalScroll { model, right } => {
                if self.shortcut_model_online(model)
                    && at.elapsed() <= Duration::from_millis(250)
                    && let Err(e) =
                        playback::horizontal_scroll(right, key, &self.shortcuts.registry, expected)
                {
                    self.info(e.to_string());
                }
                return;
            }
            MouseButton6 { model } => {
                if self.button6_available(model) && self.shortcuts.button6.is_none() {
                    match playback::Session::button6(key, &self.wake, expected) {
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
                self.play_link(
                    play::Request {
                        key,
                        devices: self.macro_devices(&name, at),
                        name,
                        revision,
                        method,
                    },
                    expected,
                );
                if method == Playback::Toggle && self.shortcuts.playing.is_some() {
                    self.shortcuts.toggle_at = Some(at);
                }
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
        self.retire_pad_shortcut();
        if self.closing || self.stopped {
            self.shortcuts.stop_test();
            self.shortcuts.fly = None;
            return;
        }
        if self.exit_after_io {
            self.shortcuts.suspend();
            return;
        }
        if self.recorder.is_some() || self.editor.game_take.is_some() {
            self.shortcuts.stop_test();
            self.shortcuts.cancel_playback();
            self.shortcuts.cancel_button6();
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
        // This guard also works on desktops without a native focus feed.
        let own_window = portal && ctx.input(|i| i.focused);
        if own_window {
            self.shortcuts.cancel_button6();
            self.shortcuts.cancel_playback();
        }
        if self.halt_on_failure() {
            return;
        }
        if let Some(take) = &mut self.editor.game_take {
            self.shortcuts.fly = None;
            self.shortcuts.revoke_launches();
            self.shortcuts.waiting.clear();
            #[cfg(target_os = "linux")]
            if portal {
                self.shortcuts.registry.prepare_portal(
                    &self.wake,
                    BTreeSet::from([(take.key, crate::hotkeys::wayland::Kind::Record)]),
                );
            }
            self.shortcuts
                .registry
                .set(&self.wake, BTreeSet::from([take.key]));
            if let Some(event) = self.shortcuts.registry.poll_or_stop(take.stop_trigger()) {
                // A stale start is ignored. An active recorder must still
                // stop if the original window closed or input overflowed.
                match event {
                    crate::hotkeys::Dispatch::Press(press) if press.key == take.key => {
                        // A stop never needs a slow foreground lookup.
                        if take.active() {
                            take.trigger(None);
                        } else {
                            take.trigger(press.target().map(|target| (target, press.at)));
                        }
                    }
                    crate::hotkeys::Dispatch::Stop => take.trigger(None),
                    _ => return,
                }
                ctx.request_repaint();
            }
            return;
        }
        self.refresh_wheel_readings();
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        self.refresh_wheel_access();
        #[cfg(any(windows, target_os = "linux"))]
        self.refresh_media_row();
        let (keys, capturing) = self.shortcut_requests(ctx, portal);
        #[cfg(target_os = "linux")]
        let keys = if portal {
            // The desktop must approve a proposed trigger before Save can
            // write it. Only a saved, enabled link can dispatch that trigger.
            let mut keys = keys;
            let mut routes: BTreeSet<_> = self
                .global_links()
                .iter()
                .filter(|l| l.enabled && keys.contains(&l.chord))
                .filter_map(|l| Some((l.chord, self.portal_route(&l.action)?)))
                .collect();
            routes.extend(self.shortcuts.media_row.routes());
            for l in self
                .shortcuts
                .inline
                .link
                .iter()
                .filter(|_| !self.shortcuts.inline.waiting_for_button)
                .chain(self.shortcuts.scroll.iter().map(|s| &s.link))
            {
                let Some(kind) = self.portal_route(&l.action) else {
                    continue;
                };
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
        // A listener rebuild can lose a previously registered key. Check
        // the new registrations before advancing a queue or device step.
        self.poll_button6(ctx);
        let blocked = capturing
            || self.shortcuts.registry.overflowed()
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
            || (self.page == Screen::Shortcuts && self.shortcuts.editing.is_some());
        if self.shortcuts.tester.is_some() {
            // No dispatch, playback, queued device action or target lookup
            // can consume a press used to check the listener.
            self.poll_speakers(ctx, true);
            self.poll_stand(ctx, true);
            self.shortcuts
                .poll_test(!blocked && self.page == Screen::Shortcuts && ctx.input(|i| i.focused));
            return;
        }
        if blocked {
            // We discard presses while an editor or confirmation is open.
            // A toggle must not outlive its user's ability to stop it.
            self.shortcuts.revoke_launches();
            self.shortcuts.cancel_playback();
        } else if self.shortcuts.stop_error.is_none() {
            self.poll_shortcut_playback(ctx);
        }
        if self.halt_on_failure() {
            return;
        }
        self.poll_speakers(ctx, blocked || own_window);
        self.poll_stand(ctx, blocked || own_window);
        if self.halt_on_failure() {
            return;
        }
        if blocked {
            self.stop_fly();
            self.shortcuts.discard_pending();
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
            self.run_shortcut(
                ctx,
                waiting.link.chord,
                waiting.link.action,
                waiting.at,
                None,
            );
            device_dispatched = true;
            ctx.request_repaint();
            break;
        }
        // Drain a small burst of wheel detents per frame without holding
        // up rendering. Other commands still run at most once per frame.
        let mut wheel_budget = 8;
        let toggle = self
            .shortcuts
            .playing
            .as_ref()
            .filter(|s| s.method == Playback::Toggle)
            .and_then(|s| s.trigger.zip(self.shortcuts.toggle_at));
        while self.shortcuts.stop_error.is_none()
            && let Some(event) = self.shortcuts.registry.poll_or_stop(toggle)
        {
            let crate::hotkeys::Dispatch::Press(press) = event else {
                self.shortcuts.cancel_playback();
                ctx.request_repaint();
                break;
            };
            let (key, at) = (press.key, press.at);
            #[cfg(any(windows, target_os = "linux"))]
            if self.shortcuts.media_row.keys.contains(&key) {
                self.run_media_shortcut(ctx, key, at);
                continue;
            }
            if let Some(link) = self
                .global_links()
                .iter()
                .find(|l| l.enabled && l.conflicts(key, false))
            {
                if (link.action.sensitivity().is_some()
                    || matches!(
                        link.action,
                        Destination::NextPad { .. } | Destination::CameraView(_)
                    ))
                    && !self.shortcuts.registry.registered(key)
                {
                    continue;
                }
                if own_window
                    && matches!(
                        link.action,
                        Destination::Local(_)
                            | Destination::Macro { .. }
                            | Destination::HorizontalScroll { .. }
                            | Destination::Combined(_)
                            | Destination::Text(_)
                            | Destination::MouseButton6 { .. }
                    )
                {
                    continue;
                }
                #[cfg(target_os = "linux")]
                if portal
                    && !self
                        .portal_route(&link.action)
                        .is_some_and(|kind| self.shortcuts.registry.approved(key, kind))
                {
                    continue;
                }
                let is_dial = matches!(link.action, Destination::GlobalBrightness(_));
                let is_wheel = matches!(link.action, Destination::HorizontalScroll { .. });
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
                            #[cfg(any(windows, target_os = "linux"))]
                            media_owner: None,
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
                    // A registered key can arrive while the UI is busy. Pin
                    // the original window through startup and queue playback.
                    let needs_window = matches!(
                        link.action,
                        Destination::Local(_)
                            | Destination::Macro { .. }
                            | Destination::HorizontalScroll { .. }
                            | Destination::Combined(_)
                            | Destination::Text(_)
                            | Destination::MouseButton6 { .. }
                    );
                    let target = if !portal && needs_window {
                        let target = press.target().map(playback::Target::Window);
                        #[cfg(target_os = "macos")]
                        let target = target.or_else(|| {
                            if link.mouse6() {
                                press.mouse_app().map(playback::Target::MouseApp)
                            } else {
                                None
                            }
                        });
                        let Some(target) = target else {
                            if let Destination::Macro {
                                revision, method, ..
                            } = &link.action
                            {
                                self.shortcuts.stop_for_press(key, *revision, *method);
                            }
                            #[cfg(target_os = "macos")]
                            if self.shortcuts.stop_error.is_none()
                                && !unsynapsed_engine::TEST_SUPPORT
                                && !crate::foreground::macos::trusted()
                            {
                                self.info("To send local shortcuts, request Accessibility in Settings → Devices.");
                                ctx.request_repaint();
                            }
                            continue;
                        };
                        Some(target)
                    } else {
                        None
                    };
                    #[cfg(target_os = "linux")]
                    let target = if portal && needs_window {
                        let Some(access) = self.shortcuts.registry.portal(key) else {
                            continue;
                        };
                        Some(playback::Target::Portal(access.for_press(press)))
                    } else {
                        target
                    };
                    self.run_shortcut(ctx, key, link.action.clone(), at, target.as_ref());
                    ctx.request_repaint();
                }
                if is_wheel {
                    wheel_budget -= 1;
                    if wheel_budget == 0 {
                        ctx.request_repaint();
                        break;
                    }
                } else if !is_dial {
                    break;
                }
            }
        }
        if self.halt_on_failure() {
            return;
        }
        if !self.shortcuts.waiting.is_empty() {
            ctx.request_repaint_after(Duration::from_millis(15));
        }
        self.flush_brightness();
        self.poll_fly(ctx);
    }
    pub(super) fn global_shortcuts(&mut self, ui: &mut Ui) {
        let mut next = self.global_links().to_vec();
        let record = self.editor.record.shortcut;
        let reserved = self.record_reservations();
        #[cfg(target_os = "linux")]
        let portal = crate::hotkeys::wayland::session();
        #[cfg(not(target_os = "linux"))]
        let portal = false;
        let choices = || {
            let mut actions = self.destinations();
            let active_pad = self.pad_destination(&mut actions);
            self.camera_destinations(&mut actions);
            #[cfg(target_os = "linux")]
            if portal {
                actions.retain(|(a, _)| a.portal_kind().is_some());
            }
            (actions, active_pad)
        };
        let (actions, active_pad) = choices();
        let aliases =
            if Language::current() != Language::English && self.shortcuts.editing.is_some() {
                Language::English.labels(choices).0
            } else {
                Vec::new()
            };
        let mixer = self.mixer_presets().clone();
        let local_programs = self
            .game_links()
            .iter()
            .filter_map(|(id, game)| Some((game.shortcut_id()?, game.title(id).to_owned())))
            .collect::<BTreeMap<_, _>>();
        let available = |a: &Destination| {
            actions
                .iter()
                .find(|(d, _)| d == a)
                .map(|(_, n)| n.clone())
                .unwrap_or_else(|| match a {
                    Destination::Local(local) => local::title(local, local_programs.get(&local.program).map(String::as_str)),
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
                    Destination::WheelButton(button) => button.label(),
                    Destination::Mic(action) => tr(action.name()).into(),
                    Destination::Mixer(id) => mixer.presets.get(id).map_or_else(
                        || tr("Mixer preset unavailable").into(),
                        |p| trf!("Stream Mixer · {0} · Unavailable", p.name),
                    ),
                    Destination::AudioEq(a) => notice(a.choice.label()),
                    Destination::CameraView(a) => trf!("{0} · Unavailable", camera::title(a)),
                    Destination::NextPad { blade } if active_pad == Some(*blade) => pad::title(*blade),
                    Destination::NextPad { blade } => trf!("{0} · Unavailable", pad::title(*blade)),
                    Destination::Speakers(action) => tr(action.label()).to_owned(),
                    Destination::Combined(c) => combined::title(c),
                    Destination::HorizontalScroll {model,right} => format!("{} · {}", games::device_name(*model),assignment::scroll_label(*right)),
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
                    Destination::Hypershift { pid } => trf!("{0} · Unavailable", shift_title(*pid)),
                    Destination::LocalKeymap {pid, action} => trf!("{0} · Unavailable", local_map_title(*pid, *action)),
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
        let mut save_lights = None;
        compact_card(ui, |ui| {
            heading(ui, tr("Global shortcuts"));
            self.pad_shortcut_card(ui);
            #[cfg(target_os = "linux")]
            if portal {
                self.wayland_sources(ui);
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
            if self.shortcuts.show_test(ui, &next) {
                return;
            }
            if next
                .iter()
                .any(|l| matches!(l.action, Destination::Macro { .. }))
            {
                macro_notice(ui);
            }
            #[cfg(windows)]
            if next.iter().any(|l| {
                l.enabled
                    && l.chord.mods == 0
                    && matches!(
                        l.action,
                        Destination::Macro { .. } | Destination::HorizontalScroll { .. }
                    )
            }) {
                caption(
                    ui,
                    tr(
                        "Shortcuts without modifiers may not work while you hold Shift, Ctrl, Alt or Win.",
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
                        if !matches!(
                            l.action,
                            Destination::MouseButton6 { .. }
                                | Destination::HorizontalScroll { .. }
                                | Destination::WheelButton(_)
                        ) && small(ui, tr("Edit")).clicked()
                        {
                            self.shortcuts.editing = Some(Draft {
                                old: Some(l.chord),
                                key: l.chord,
                                action: Some(l.action.clone()),
                                picker: None,
                                query: String::new(),
                                lights: Default::default(),
                            });
                        }
                        if small(ui, tr("Remove")).clicked() {
                            remove = Some(i);
                        }
                    });
                    #[cfg(any(target_os = "macos", target_os = "linux"))]
                    self.wheel_access_option(ui, l);
                    self.shortcut_lights_status(ui,l);
                    if let Some(report) = &self.shortcuts.last_macro
                        && let Some(message) = report.message(l)
                    {
                        caption(ui, format!("#{} · {message}", self.shortcuts.macro_attempt));
                    }
                    if l.mouse6() && !playback::Session::supports_button6() {
                        caption(ui, tr("Mouse Button 6 needs a free extended function key on Linux or macOS."));
                    }
                    if let Some(key) = record.filter(|&key| l.enabled && l.conflicts(key, false)) {
                        ui.colored_label(Color32::LIGHT_RED, macros::record_conflict_warning(key));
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
            if self.shortcuts.editing.is_some()
                && let Some(local) = self.local_profile_picker(
                    ui,
                    self.shortcuts
                        .editing
                        .as_ref()
                        .and_then(|d| match &d.action {
                            Some(Destination::Local(target)) => Some(target.as_ref()),
                            _ => None,
                        }),
                    None,
                )
                && let Some(d) = &mut self.shortcuts.editing
            {
                d.action = Some(Destination::Local(local));
                d.picker = None;
            }
            let local_ok = self.shortcuts.editing.as_ref().is_none_or(|d| {
                if let Some(Destination::Local(target)) = &d.action
                    && let Err(err) = self.check_local_profile(target, Some(d.key))
                {
                    caption(ui, notice(format!("{err:#}")));
                    return false;
                }
                true
            });
            if let Some(mut draft) = self.shortcuts.editing.take() {
                let d = &mut draft;
                ui.separator();
                let mut close = false;
                if let Some((usage, mods)) =
                    keyboard::global_field(ui, &d.key.label(), |usage, mods| {
                        Chord { usage, mods }.valid()
                            && crate::catalog::onboard::local::supports_key(usage)
                    })
                {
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
                        .width(ui.available_width().clamp(1., 330.))
                        .truncate()
                        .close_behavior(PopupCloseBehavior::CloseOnClickOutside)
                        .selected_text(
                            d.action
                                .as_ref()
                                .map_or_else(|| tr("Choose a device action").into(), &available),
                        )
                        .show_ui(ui, |ui| search::choose(ui, d, &actions, &aliases));
                });
                if let Some(Destination::Profile { scene, .. }) = &mut d.action {
                    assignments::with_lighting(ui, scene, &actions);
                }
                if let Some(action) = launch::choose(ui, &mut d.picker) {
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
                let recording = reserved.contains(&Some(d.key));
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
                let approved = if let Some(action @ Destination::CameraView(view)) = &d.action {
                    caption(ui, tr(camera::RECALL));
                    let duplicate = next.iter().any(|l| {
                        Some(l.chord) != d.old
                            && matches!(&l.action, Destination::CameraView(v) if view.same_slot(v))
                    });
                    if duplicate {
                        caption(ui, tr("Edit the existing shortcut for this view."));
                    }
                    !duplicate && actions.iter().any(|(a, _)| a == action)
                } else if let Some(action @ Destination::NextPad { .. }) = &d.action {
                    actions.iter().any(|(a, _)| a == action)
                } else if let Some(Destination::Keymap { action, .. }) = &d.action {
                    if matches!(action, MapAction::Hold(_)) {
                        caption(
                            ui,
                            tr(
                                "Choose a function key without modifiers. Release it to switch back.",
                            ),
                        );
                    }
                    action.valid(d.key.mods)
                } else if matches!(d.action, Some(Destination::Hypershift { .. })) {
                    caption(
                        ui,
                        tr("Choose a function key without modifiers. Release it to switch back."),
                    );
                    caption(
                        ui,
                        tr(
                            "Save Hypershift assignments on this device. This shortcut holds that layer during local playback.",
                        ),
                    );
                    d.key.mods == 0
                } else if combined {
                    d.key.mods == 0
                } else {
                    !macro_action || (d.key.mods == 0 && macro_approved)
                };
                if macro_action {
                    if let Some(Destination::Macro { revision, .. }) = &d.action
                        && self
                            .shortcuts
                            .revisions
                            .get()
                            .is_some_and(|r| r.text.contains(revision))
                    {
                        caption(ui, text_route(true));
                    }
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
                if recording {
                    ui.colored_label(Color32::LIGHT_RED, Self::recording_reservation(d.key));
                }
                if !d.key.valid() {
                    ui.label(tr("Use Ctrl, Alt or Super with letters and numbers."));
                }
                #[cfg(target_os = "macos")]
                let approved = if crate::catalog::onboard::local::supports_key(d.key.usage) {
                    approved
                } else {
                    // A saved shortcut from another desktop can still be
                    // reviewed and reassigned to a local key.
                    ui.label(tr("This key has no macOS equivalent."));
                    false
                };
                #[cfg(target_os = "linux")]
                let approved = if self.shortcuts.registry.wayland_source().is_some()
                    && !crate::hotkeys::wayland::usb_trigger(d.key)
                {
                    caption(ui, tr(crate::hotkeys::wayland::FUNCTION_ONLY));
                    false
                } else {
                    approved
                };
                #[cfg(target_os = "linux")]
                if portal && d.key.mods != 0 && matches!(d.action, Some(Destination::Local(_))) {
                    caption(ui, tr("Choose a function key without modifiers."));
                }
                #[cfg(target_os = "linux")]
                let approved = approved
                    && (!portal
                        || d.action
                            .as_ref()
                            .and_then(Destination::portal_kind)
                            .is_some_and(|kind| kind.accepts(d.key)));
                let scope = d.lights.draw(self, ui, d.key, d.action.as_ref());
                ui.horizontal_wrapped(|ui| {
                    close = command(ui, tr("Cancel")).clicked();
                    if ui
                        .push_id(scope, |ui| {
                            primary(
                                ui,
                                tr("Save"),
                                d.picker.is_none()
                                    && local_ok
                                    && valid_clutch
                                    && text_ok
                                    && approved
                                    && d.key.valid()
                                    && !used
                                    && !recording
                                    && d.action.is_some(),
                            )
                        })
                        .inner
                        && let Some(a) = &d.action
                    {
                        let l = Link {
                            chord: d.key,
                            enabled: true,
                            action: a.clone(),
                        };
                        save_lights = Some((l.clone(), std::mem::take(&mut d.lights)));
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
                if !close {
                    self.shortcuts.editing = Some(draft);
                }
            } else if next.len() < 64
                && ui
                    .add(Raised(
                        Button::new(tr("Add shortcut")).min_size(vec2(ui.available_width(), 28.)),
                        false,
                    ))
                    .clicked()
            {
                let key = (0..8)
                    .flat_map(|mods| (104..=115).map(move |usage| Chord { mods, usage }))
                    .find(|k| {
                        crate::catalog::onboard::local::supports_key(k.usage)
                            && !reserved.contains(&Some(*k))
                            && !next.iter().any(|l| l.conflicts(*k, false))
                    })
                    .unwrap_or(Chord { usage: 58, mods: 7 });
                self.shortcuts.editing = Some(Draft {
                    old: None,
                    key,
                    action: None,
                    picker: None,
                    query: String::new(),
                    lights: Default::default(),
                });
            }
        });
        if next != self.global_links() {
            if !Link::valid(&next) || !self.save_global_links(next) {
                return;
            }
            self.shortcuts.sequences.clear();
        }
        if let Some((link, lights)) = save_lights
            && self.global_links().contains(&link)
        {
            self.shortcuts.levels.clear();
            self.shortcuts.room.commit(link, lights);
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
            // Provisional only, for validating the proposed chord.
            // State::route supplies the reviewed kind before registration.
            Self::Macro { .. } => Some(Kind::Macro),
            Self::HorizontalScroll { .. } => Some(Kind::Scroll),
            Self::Combined(_) => Some(Kind::Combined),
            Self::MouseButton6 { .. } => Some(Kind::Mouse),
            Self::Launch(_) => Some(Kind::Launch),
            Self::Text(_) => Some(Kind::Text),
            Self::Local(_) => Some(Kind::Commands),
            Self::Profile { .. } | Self::Cycle { .. } => Some(Kind::Profile),
            Self::Room(_)
            | Self::Lighting { .. }
            | Self::Backlight { .. }
            | Self::GlobalBrightness(_) => Some(Kind::Lighting),
            Self::WheelButton(_)
            | Self::Sensitivity { .. }
            | Self::Mixer(_)
            | Self::Mic(_)
            | Self::Speakers(_)
            | Self::AudioEq(_)
            | Self::CameraView(_)
            | Self::NextPad { .. }
            | Self::Hypershift { .. }
            | Self::LocalKeymap { .. }
            | Self::Keymap { .. } => Some(Kind::Device),
        }
    }
}

struct Waiting {
    at: std::time::Instant,
    link: Link,
    targets: Targets,
    #[cfg(any(windows, target_os = "linux"))]
    media_owner: Option<(crate::catalog::units::Unit, String)>,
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
    fn still_assigned(&self, app: &App) -> bool {
        #[cfg(any(windows, target_os = "linux"))]
        if let Some(owner) = &self.media_owner {
            return app.current_media_backlight(owner, &self.link);
        }
        app.global_links().contains(&self.link)
    }

    fn current(&self, app: &App) -> bool {
        #[cfg(target_os = "linux")]
        if crate::hotkeys::wayland::session()
            && !app
                .portal_route(&self.link.action)
                .is_some_and(|kind| app.shortcuts.registry.approved(self.link.chord, kind))
        {
            return false;
        }
        self.at.elapsed() < crate::hotkeys::TRIGGER_LIFETIME
            && app.shortcuts.registry.registered(self.link.chord)
            && self.still_assigned(app)
            && self.targets == Targets::capture(app)
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_disclosures_follow_nested_rows_and_the_selected_language() {
        let mut app = App::workspace(&Context::default());
        app.library.macros = vec![
            Sequence {
                name: "Save".into(),
                steps: vec![Step::Macro("child".into())],
            },
            Sequence {
                name: "child".into(),
                steps: vec![Step::Text("zy@".into())],
            },
        ];
        assert!(app.macro_uses_text("Save"));
        let host = text_route(true);
        let physical = text_route(false);
        assert_eq!(host.contains("Ctrl+V"), cfg!(target_os = "linux"));
        assert!(physical.contains("US keyboard"));
        for lang in Language::ALL {
            lang.activate();
            if Language::current() != Language::English {
                assert_ne!(host, text_route(true));
                assert_ne!(physical, text_route(false));
            }
            assert!(app.macro_uses_text("Save"));
        }
        Language::English.activate();
        app.library.macros[1].steps = vec![Step::Down(4), Step::Up(4)];
        app.macro_library_changed();
        assert!(!app.macro_uses_text("Save"));
    }
    #[test]
    fn host_blockers_and_linked_profiles_reserve_both_sides_of_hotkey_modifiers() {
        use crate::game_input::blocking::Keys;
        let dir = tempfile::tempdir().unwrap();
        let mut app = App::workspace(&Context::default());
        app.test_desktop(&dir);
        // F13 alone does not use Meta. An Alt+Tab blocker does not
        // intercept an unrelated Alt chord either.
        for (mods, enabled) in [(8, true), (0, true), (8, false), (4, true), (15, true)] {
            let chord = Chord { usage: 104, mods };
            assert!(app.save_global_links(vec![Link {
                chord,
                action: Destination::Cycle {
                    model: WIRED,
                    backward: false
                },
                enabled
            }]));
            let reserved = app.enabled_shortcut_keys();
            for key in 0xe0..=0xe7 {
                let blocked = enabled && mods & (1 << (key & 3)) != 0;
                assert_eq!(reserved.contains(&key), blocked);
                assert_eq!(
                    app.shortcut_using(|u| u == key),
                    blocked.then(|| chord.label())
                );
            }
            assert_eq!(reserved.contains(&104), enabled);
            for meta in [true, false] {
                let keys = Keys {
                    meta,
                    tab: true,
                    close: true,
                    ..Default::default()
                };
                assert_eq!(
                    app.shortcut_using(|u| keys.sources().any(|key| key == u)),
                    (enabled && meta && mods & 8 != 0).then(|| chord.label())
                );
            }
        }
    }

    #[test]
    fn an_enabled_shortcut_cannot_take_the_record_key_after_a_restart() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = Context::default();
        let key = Chord {
            usage: 104,
            mods: 0,
        };
        let link = Link {
            chord: key,
            action: Destination::Cycle {
                model: WIRED,
                backward: false,
            },
            enabled: true,
        };
        let mut first = App::workspace(&ctx);
        first.test_desktop(&dir);
        first.editor.record.shortcut = Some(key);
        first.store_record_settings();
        let mut app = App::workspace(&ctx);
        app.test_desktop(&dir);
        assert_eq!(app.editor.record.shortcut, Some(key));
        let path = dir.path().join("desktop.json");
        let before = std::fs::read(&path).unwrap();
        assert!(!app.save_global_links(vec![link.clone()]));
        assert!(
            app.desk
                .message
                .as_ref()
                .is_some_and(|m| m.contains(&key.label()))
        );
        assert_eq!(std::fs::read(&path).unwrap(), before);
        assert!(app.global_links().is_empty());
        let mut disabled = link.clone();
        disabled.enabled = false;
        assert!(app.save_global_links(vec![disabled.clone()]));
        assert!(!app.save_global_links(vec![link.clone()]));
        assert_eq!(app.global_links(), &[disabled]);
        for method in [Playback::Held, Playback::Queue] {
            assert!(!app.save_global_links(vec![Link {
                action: Destination::Macro {
                    name: "Example".into(),
                    revision: [7; 32],
                    method
                },
                ..link.clone()
            }]));
        }
        // A distinct modified chord remains available, except for the
        // Mouse Button 6 action that registers all modifier combinations.
        let modified = Chord { mods: 1, ..key };
        assert!(app.save_global_links(vec![Link {
            chord: modified,
            ..link.clone()
        }]));
        assert!(app.save_global_links(vec![]));
        app.editor.record.shortcut = Some(modified);
        assert!(!app.save_global_links(vec![link.clone()]));
        app.store_record_settings();
        assert!(!app.save_global_links(vec![Link {
            action: Destination::MouseButton6 { model: WIRED },
            ..link.clone()
        }]));
        assert!(app.save_global_links(vec![link]));
        assert!(app.assigned_shortcut(key));
        assert!(app.recording_conflict().is_none());
        assert_eq!(
            app.shortcut_requests(&ctx, false),
            (BTreeSet::from([key]), false)
        );
        assert_eq!(
            app.shortcut_requests(&ctx, true),
            (BTreeSet::from([key]), false)
        );
    }

    #[test]
    fn editor_recording_releases_global_shortcuts_without_losing_saved_links() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        app.test_desktop(&dir);
        let chord = Chord {
            usage: 104,
            mods: 0,
        };
        assert!(app.save_global_links(vec![Link {
            chord,
            action: Destination::Cycle {
                model: WIRED,
                backward: false,
            },
            enabled: true,
        }]));
        // Inspect the registration plan only. Never register a real OS key.
        let keys = BTreeSet::from([chord]);
        assert_eq!(app.shortcut_requests(&ctx, false), (keys.clone(), false));
        app.recorder = Some(Recorder::new(0));
        assert_eq!(app.shortcut_requests(&ctx, false), (BTreeSet::new(), true));
        assert_eq!(app.shortcut_requests(&ctx, true), (keys.clone(), true));
        app.recorder = None;
        assert_eq!(app.shortcut_requests(&ctx, false), (keys, false));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn wayland_device_shortcuts_keep_device_actions_separate_from_output_and_launch() {
        use crate::hotkeys::wayland::Kind;
        let cycle = Destination::Cycle {
            model: 0xcc,
            backward: false,
        };
        let brightness = Destination::GlobalBrightness(backlight::Action::Down);
        assert_eq!(cycle.portal_kind(), Some(Kind::Profile));
        assert_eq!(brightness.portal_kind(), Some(Kind::Lighting));
        for (action, kind) in [
            (
                Destination::Launch(Launch::Program {
                    file: "viewer".into(),
                    revision: [1; 32],
                }),
                Kind::Launch,
            ),
            (Destination::Text(Default::default()), Kind::Text),
            (Destination::MouseButton6 { model: 0xcc }, Kind::Mouse),
            (Destination::Hypershift { pid: 0x22b }, Kind::Device),
            (Destination::Mixer(1), Kind::Device),
        ] {
            assert_eq!(action.portal_kind(), Some(kind));
        }
    }
    #[test]
    fn local_keymap_steps_are_separate_from_slots_and_need_one_current_keypad() {
        use crate::{
            catalog::units::Unit,
            product::keymaps::{self, Member},
        };
        let mut app = App::workspace(&Context::default());
        for pid in [0x22b, 0x244, 0x2eb] {
            let unit = Unit::new(pid, b"keypad", 1);
            app.hardware.connected = vec![pid];
            app.hardware.arrivals.insert(pid, unit);
            assert!(!app.local_maps_available(pid));
            let set = app.library.products.entry(pid).or_default();
            for (id, name) in [(3, "Default"), (6, "Other")] {
                set.entries.entry(name.into()).or_default();
                keymaps::attach(
                    set,
                    name,
                    Some(Member {
                        id,
                        bank: "Test".into(),
                    }),
                )
                .unwrap();
            }
            assert!(set.stored_slots.is_empty());
            assert!(app.local_maps_available(pid));
            let dests = app.destinations();
            for action in MapAction::STEPS {
                let entry = Destination::LocalKeymap { pid, action };
                assert!(dests.iter().any(|(d, _)| d == &entry));
                assert!(App::dispatch_ready(&entry, true, false));
            }
            assert!(
                !dests
                    .iter()
                    .any(|(d, _)| matches!(d, Destination::Keymap { .. }))
            );
            for action in [
                MapAction::Next,
                MapAction::CycleDown,
                MapAction::Select(6),
                MapAction::Hold(3),
            ] {
                let link = Link {
                    chord: Chord {
                        usage: 104,
                        mods: 0,
                    },
                    action: Destination::LocalKeymap { pid, action },
                    enabled: true,
                };
                let saved = serde_json::to_vec(&link).unwrap();
                assert_eq!(
                    Link::valid(&[serde_json::from_slice(&saved).unwrap()]),
                    MapAction::STEPS.contains(&action)
                );
            }
            app.hardware.units = vec![unit, Unit::new(pid, b"other", 2)];
            assert!(!app.local_maps_available(pid));
            app.hardware.units.clear();
            app.hardware.connected.clear();
            assert!(!app.local_maps_available(pid));
        }
    }

    #[test]
    fn linked_shift_needs_a_held_key_and_a_connected_keypad() {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        let key = Chord {
            usage: 104,
            mods: 0,
        };
        for pid in [0x22b, 0x244, 0x50, 0x53, 0x2eb, 0xe7] {
            let action = Destination::Hypershift { pid };
            let mut link = Link {
                chord: key,
                enabled: true,
                action: action.clone(),
            };
            let supported = matches!(pid, 0x22b | 0x244 | 0x50 | 0x53 | 0x2eb);
            assert_eq!(Link::valid(std::slice::from_ref(&link)), supported);
            link.chord.mods = 1;
            assert!(!Link::valid(&[link]));
            assert!(!app.destinations().iter().any(|(item, _)| item == &action));
            app.hardware.connected.push(pid);
            assert_eq!(
                app.destinations().iter().any(|(item, _)| item == &action),
                supported
            );
            assert!(App::dispatch_ready(&action, true, false));
            assert!(!action.device_shortcut());
            assert!(app.shift_shortcuts(pid).is_empty());
        }
    }

    #[test]
    fn desktop_shortcuts_survive_an_unrelated_device_request() {
        let launch = Destination::Launch(Launch::Program {
            file: std::path::PathBuf::from("viewer.exe"),
            revision: [1; 32],
        });
        let cycle = Destination::Cycle {
            model: 0xcc,
            backward: false,
        };
        let combo = Combined {
            keyboard: Chord { usage: 4, mods: 1 }.binding(),
            mouse: Binding {
                value: 1,
                ..Binding::new(ActionKind::Mouse)
            },
        };
        let block: text::Block = serde_json::from_value(serde_json::json!({
            "name": "Greeting", "body": "Hello"
        }))
        .unwrap();
        assert!(combo.valid() && block.valid());
        assert!(App::dispatch_ready(&launch, true, false));
        assert!(!launch.device_shortcut());
        assert!(cycle.device_shortcut());
        for independent in [
            launch,
            Destination::Combined(combo),
            Destination::Text(block),
            Destination::Mixer(1),
            Destination::MouseButton6 { model: 0xcc },
            Destination::HorizontalScroll {
                model: 0xcc,
                right: false,
            },
            Destination::Macro {
                name: "Tap".into(),
                revision: [1; 32],
                method: Playback::Once,
            },
        ] {
            assert!(!independent.must_wait(true, false, false));
            assert!(App::dispatch_ready(&independent, true, false));
            assert!(App::dispatch_ready(&independent, true, true));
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
