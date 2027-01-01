//! Resume individual, verified controls on a new connection. An imported
//! profile, a local preview or a read of factory defaults cannot arm a write.
use super::{
    Change, Control, PRODUCTS, Readings, Session, Value, bands,
    buttons::live,
    listening, polling,
    readback::reading,
    saved::{compatible, setting_key},
    scenes::{self, adaptive},
    sound,
    units::{Scope, Unit},
};
use crate::model::Slot;
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

mod scope;
mod speaker;
pub mod wireless;
pub use scope::{
    audio_setting, device_setting, eligible, firmware_profiles, firmware_setting, headset,
    multi_slot, supported,
};

// A successful selector change can include ten untouched registers
// in its readback. Only a confirmed band edit may restore those gains.
#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SpeakerEq {
    Preset(super::speakers::presets::Bank),
    Bands(Value),
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Target {
    Setting(Value),
    // Resolved from Saved.speaker_eq, never serialized inside values.
    #[serde(skip)]
    Speaker(SpeakerEq),
    // The switch and the preset are independent edits in the EQ editor.
    Equalizer {
        enabled: Option<bool>,
        preset: Option<bands::Bank>,
    },
}
impl Target {
    fn resolve(self, pid: u16, control: Control, current: Value) -> Result<Value> {
        match self {
            Self::Setting(value) => Ok(value),
            Self::Speaker(SpeakerEq::Preset(bank)) => speaker::select(pid, control, bank, current),
            Self::Speaker(SpeakerEq::Bands(value)) => {
                ensure!(
                    control == Control::PlaybackEq && speaker::custom(pid, value),
                    "Invalid Custom equalizer bands"
                );
                Ok(value)
            }
            Self::Equalizer { enabled, preset } => {
                let (Control::PlaybackEq, Value::BandEq(live)) = (control, current) else {
                    anyhow::bail!("Unexpected headset equalizer");
                };
                let mut bank = preset.unwrap_or(live);
                // Older 0555 profiles may contain the receiver's status bit.
                // A route with no audible switch must never write that bit.
                bank.enabled = live.enabled.map(|state| enabled.unwrap_or(state));
                Ok(Value::BandEq(bank))
            }
        }
    }
}

#[derive(Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Saved {
    pub paused: bool,
    pub values: BTreeMap<String, Target>,
    // Older releases cannot deserialize new Target tags inside values.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speaker_eq: Option<SpeakerEq>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub buttons: Vec<live::ConfirmedButton>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slot: Option<Slot>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub polling: Option<polling::Rule>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lighting: Option<adaptive::Options>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub dock_battery: bool,
}

impl Saved {
    pub fn follows_static_color(&self) -> bool {
        !self.paused
            && self.values.iter().any(|(k, v)| {
                k.starts_with("effect-") && matches!(v, Target::Setting(Value::Effect(1, _)))
            })
    }

    /// Use the same filter for the review panel and the worker. Older
    /// preferences can contain controls now known to come from firmware.
    /// Dynamic Chroma zones are checked separately against a fresh reading.
    pub fn controls(&self, pid: u16, shared: bool) -> impl Iterator<Item = (Control, Target)> {
        PRODUCTS.get(&pid).into_iter().flat_map(move |p| {
            p.controls.iter().copied().filter_map(move |c| {
                let legacy = !shared && headset(pid) && audio_setting(c);
                if !eligible(pid, c)
                    || (!legacy && device_setting(pid, c) != shared)
                    || matches!(
                        c,
                        Control::Zone { .. } | Control::Effect { .. } | Control::Chroma(_)
                    )
                {
                    return None;
                }
                let target = speaker::checked(pid, c, self)?;
                match (c, target) {
                    // Only the host's automatic latency rule can resume.
                    (
                        Control::Listening(listening::Field::Latency),
                        Target::Setting(Value::AudioMode(listening::Mode::Smart)),
                    ) => {}
                    // Uploading a custom 1,000-byte table always needs review.
                    (Control::Dynamic, Target::Setting(Value::Dynamic(v)))
                        if v.enabled && v.mode == 3 =>
                    {
                        return None;
                    }
                    _ if firmware_setting(p.model, c) => return None,
                    _ => {}
                }
                Some((c, target))
            })
        })
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Device {
    pub pid: u16,
    pub profiles: BTreeMap<String, Saved>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shared: Option<Saved>,
}

pub type Book = BTreeMap<String, Device>;

fn device(book: &mut Book, unit: Unit) -> Option<&mut Device> {
    let d = book.entry(unit.folder()).or_insert_with(|| Device {
        pid: unit.pid,
        profiles: Default::default(),
        shared: None,
    });
    (d.pid == unit.pid).then_some(d)
}

/// A zeroed header compares equal to every replacement with that same
/// erased header. Check eligibility both when capturing and when loading
/// an old receipt. Device-wide settings use a separate path.
pub fn profile_scope(pid: u16, slot: Option<&Slot>) -> bool {
    match slot {
        Some(key) => multi_slot(pid) && super::onboard::can_reselect(pid, key),
        None => !multi_slot(pid),
    }
}

/// One profile name must never transfer approval to a replacement bank.
pub fn entry(
    book: &mut Book,
    unit: Unit,
    profile: String,
    slot: Option<Slot>,
) -> Option<&mut Saved> {
    if !supported(unit.pid) || !profile_scope(unit.pid, slot.as_ref()) {
        return None;
    }
    let saved = device(book, unit)?.profiles.entry(profile).or_default();
    if saved.slot != slot {
        *saved = Saved {
            slot,
            paused: saved.paused,
            ..Saved::default()
        };
    }
    Some(saved)
}

pub struct Edit {
    pub unit: Unit,
    pub profile: String,
    change: Change,
    slot: Option<Slot>,
}
impl Edit {
    pub fn slot(&self) -> Option<&Slot> {
        self.slot.as_ref()
    }
    pub fn shared(&self) -> bool {
        device_setting(self.unit.pid, self.change.control)
    }
    pub fn new(unit: Unit, profile: String, change: Change) -> Option<Self> {
        (unit.pid == change.pid && supported(unit.pid) && eligible(unit.pid, change.control))
            .then_some(Self {
                unit,
                profile,
                change,
                slot: None,
            })
    }

    pub fn pin(mut self, key: Option<Slot>) -> Option<Self> {
        if multi_slot(self.unit.pid) && !device_setting(self.unit.pid, self.change.control) {
            self.slot = Some(key.filter(|key| super::onboard::can_reselect(self.unit.pid, key))?);
        }
        Some(self)
    }

    /// A manual SET can succeed even if the acknowledgement was lost.
    /// Never replay its old desktop rate over that uncertain result.
    pub fn revoke_rate(&self, book: &mut Book) {
        if !self.change.control.polling_control() {
            return;
        }
        let Some(saved) = book
            .get_mut(&self.unit.folder())
            .filter(|d| d.pid == self.unit.pid)
            .and_then(|d| d.profiles.get_mut(&self.profile))
            .filter(|s| s.slot == self.slot)
        else {
            return;
        };
        let key = setting_key(self.change.control);
        if let Some(Target::Setting(Value::Polling(hz))) = saved.values.get(&key)
            && (Value::Polling(*hz) == self.change.previous
                || self
                    .change
                    .control
                    .saved_polling()
                    .is_some_and(|(_, old)| *hz == old))
        {
            saved.values.remove(&key);
        }
    }

    /// A successful manual selection stops the host rule independently
    /// of the subsequent panel read. Never authorize an unverified value.
    pub fn revoke_stopped_rule(&self, book: &mut Book) {
        let c = self.change;
        if !c.previous.app_rule() || c.next.app_rule() {
            return;
        }
        self.revoke(book, |target| target == Target::Setting(c.previous));
    }

    fn revoke(&self, book: &mut Book, matches: impl Fn(Target) -> bool) {
        let Some(d) = book
            .get_mut(&self.unit.folder())
            .filter(|d| d.pid == self.unit.pid)
        else {
            return;
        };
        let key = setting_key(self.change.control);
        let remove = |saved: &mut Saved| {
            if saved.values.get(&key).copied().is_some_and(&matches) {
                saved.values.remove(&key);
            }
        };
        if self.shared() {
            // Include legacy headset approvals kept in individual profiles.
            for saved in d.shared.iter_mut().chain(d.profiles.values_mut()) {
                remove(saved);
            }
        } else if let Some(saved) = d
            .profiles
            .get_mut(&self.profile)
            .filter(|s| s.slot == self.slot)
        {
            remove(saved);
        }
    }

    pub fn confirm(self, rows: &Readings, book: &mut Book) {
        let control = self.change.control;
        if multi_slot(self.unit.pid)
            && !device_setting(self.unit.pid, control)
            && self.slot.is_none()
        {
            return;
        }
        // The older speaker protocol reports Custom gains only after
        // recall. Retire a superseded selection without saving an upload.
        if matches!(
            self.change.next,
            Value::SpeakerEq(super::speakers::Curve::RecallCustom)
        ) && self.change.readback(rows) == super::Readback::Confirmed
        {
            self.revoke(book, |_| true);
            return;
        }
        if !self
            .change
            .refreshed(rows)
            .is_some_and(|(fresh, actual)| self.change.matches_setting(fresh, actual))
        {
            self.revoke_stopped_rule(book);
            return;
        }
        let target = self.change.next;
        let saved = if self.shared() {
            let key = setting_key(control);
            let p = &PRODUCTS[&self.unit.pid];
            if super::power::shared_power(p, &key, target) {
                // The editor already shares this value with compatible
                // connections in this library. An older confirmation from
                // the other transport must not undo it. Never grant that
                // transport a new write, or touch a twin on the same PID.
                for other in book.values_mut().filter(|d| d.pid != p.pid) {
                    if let Some(saved) = &mut other.shared
                        && PRODUCTS.get(&other.pid).is_some_and(|q| {
                            q.model == p.model && super::power::shared_power(q, &key, target)
                        })
                        && saved.values.get(&key) != Some(&Target::Setting(target))
                    {
                        saved.values.remove(&key);
                    }
                }
            }
            let Some(d) = device(book, self.unit) else {
                return;
            };
            // Older headset preferences used profile-specific records for
            // every setting. Keep that narrower scope until a fresh edit
            // replaces it. An old preset must never undo a new device edit.
            for profile in d.profiles.values_mut() {
                profile.values.remove(&key);
            }
            let shared = d.shared.get_or_insert_with(Saved::default);
            // Preset surfaces and Smart Tracking select different modes of
            // the same sensor. Retain only the last verified choice.
            if matches!(
                control,
                Control::Surface | Control::Tracking | Control::SurfaceTracking
            ) {
                for &other in &PRODUCTS[&self.unit.pid].controls {
                    if matches!(
                        other,
                        Control::Surface | Control::Tracking | Control::SurfaceTracking
                    ) {
                        shared.values.remove(&setting_key(other));
                    }
                }
            }
            shared
        } else {
            let Some(saved) = entry(book, self.unit, self.profile, self.slot) else {
                return;
            };
            saved
        };
        if matches!(control, Control::Effect { .. }) {
            saved.dock_battery = false;
        }
        // A confirmed single backlight replaces the old, separate Chroma
        // level. Never route an old zone receipt to a stored setting.
        if matches!(control, Control::Brightness { zone: 5, .. })
            && super::quick_lighting::single_backlight(self.unit.pid, rows.iter().map(|(c, _)| *c))
                == Some(control)
        {
            saved.values.remove("zone-5");
        }
        if matches!(control, Control::Camera(super::camera::Property::Picture)) {
            use super::camera::Property::*;
            for component in [Brightness, Contrast, Saturation, Balance, Sharpness, Gain] {
                saved
                    .values
                    .remove(&setting_key(Control::Camera(component)));
            }
        }
        if let (Value::Polling(hz), Some(rule)) = (target, &mut saved.polling) {
            rule.desktop = hz;
        }
        let key = setting_key(control);
        if firmware_setting(PRODUCTS[&self.unit.pid].model, control)
            && !matches!(target, Value::AudioMode(listening::Mode::Smart))
        {
            // Turning off an automatic latency rule must also disarm the
            // saved copy. The manual mode itself now lives on the headset.
            saved.values.remove(&key);
            return;
        }
        let confirmed =
            if let (Value::BandEq(old), Value::BandEq(bank)) = (self.change.previous, target) {
                let (enabled, preset) = match saved.values.get(&key) {
                    Some(Target::Equalizer { enabled, preset }) => (*enabled, *preset),
                    _ => (None, None),
                };
                let switched = old.enabled != bank.enabled;
                let edited = old.index != bank.index || old.gains != bank.gains;
                Target::Equalizer {
                    enabled: if switched { bank.enabled } else { enabled },
                    preset: if edited || !switched {
                        Some(bank)
                    } else {
                        preset
                    },
                }
            } else if control == Control::PlaybackEq {
                speaker::confirmed(self.unit.pid, self.change.previous, target)
            } else {
                Target::Setting(target)
            };
        if let Target::Speaker(approval) = confirmed {
            saved.values.remove(&key);
            saved.speaker_eq = Some(approval);
        } else {
            saved.values.insert(key, confirmed);
        }
    }
}

#[derive(Default, Clone)]
pub struct Rules {
    pub polling: Option<polling::Rule>,
    // Explicit profile selection (including a profile with switching off).
    pub activate_polling: bool,
    pub desktop_polling: Option<u16>,
    pub lighting: Option<adaptive::Settings>,
    pub game: Option<(Control, Value)>,
    pub slot: Option<Slot>,
}
impl Rules {
    fn any(&self) -> bool {
        self.polling.is_some() || self.lighting.is_some() || self.game.is_some()
    }
}

// Both reconnect and selection use the same receipt. A stale draft or
// a rate that is no longer supported cannot silently arm a policy.
fn confirmed_polling(
    pid: u16,
    saved: &Saved,
    set: &crate::product::Profiles,
) -> Option<polling::Rule> {
    let p = PRODUCTS.get(&pid)?;
    let prefs = set.preferences.get(&set.selected)?;
    saved.polling.filter(|r| {
        !saved.paused
            && p.switching()
            && r.pid == pid
            && r.fullscreen != r.desktop
            && prefs.get(&polling::preference(pid))
                == Some(&crate::product::Preference::Number(i32::from(r.fullscreen)))
            && p.controls.iter().any(|c| {
                c.switchable_polling(pid)
                    && [r.desktop, r.fullscreen]
                        .into_iter()
                        .all(|hz| c.rates_for(pid).contains(&hz) || polling::saved_rate(pid, hz))
            })
            && r.matches_desktop(set)
    })
}

pub struct Request {
    wake_color: bool,
    pub unit: Unit,
    pub rules: Rules,
    fields: Vec<(Control, Target)>,
    buttons: Option<live::Plan>,
    // The zone list and effect masks are discovered, never reconstructed
    // from a profile. Only a fresh matching device row can authorize them.
    zones: BTreeMap<String, Target>,
    slot: Option<Slot>,
}
impl Request {
    /// Inspect the settings allowed by the same profile and approval checks
    /// used at reconnect. The worker still verifies the slot, checks each
    /// current value and skips busy controls before it can perform a write.
    pub fn approved_setting(&self, control: Control) -> Option<Target> {
        let key = setting_key(control);
        if let Some((c, value)) = self.rules.game
            && setting_key(c) == key
        {
            return Some(Target::Setting(value));
        }
        self.fields
            .iter()
            .find_map(|&(c, t)| (setting_key(c) == key).then_some(t))
            .or_else(|| self.zones.get(&key).copied())
    }

    pub fn approved_buttons(&self) -> usize {
        self.buttons.as_ref().map_or(0, live::Plan::key_count)
    }

    /// Automatic restore can contain a native indicator write or resume a
    /// Gaming Mode rule. Both need the same worker exclusion as manual edits.
    pub fn touches_gaming_mode(&self) -> bool {
        let gaming = |c| matches!(c, Control::GameMode { .. } | Control::BladeGame);
        self.fields.iter().any(|(c, _)| gaming(*c))
            || self.rules.game.is_some_and(|(c, _)| gaming(c))
    }

    /// A radio wake is not a new USB arrival. Never let it replay assignments,
    /// rates, stored slots or other settings. Check the approved setting again
    /// against the current profile and the slot pinned at the original edit.
    pub fn wake_color(mut self) -> Option<Self> {
        self.fields.clear();
        self.buttons = None;
        self.rules = Rules::default();
        self.zones.retain(|key, target| {
            key.starts_with("effect-") && matches!(target, Target::Setting(Value::Effect(1, _)))
        });
        self.wake_color = true;
        (wireless::supported(self.unit.pid) && !self.zones.is_empty()).then_some(self)
    }

    /// Polling is already handled by the dedicated profile activation.
    pub fn skip_polling(&mut self) {
        self.fields
            .retain(|(control, _)| !control.polling_control());
        self.rules.polling = None;
        self.rules.desktop_polling = None;
        self.rules.activate_polling = false;
    }

    /// Drop dynamically discovered zones too. An external lighting owner
    /// must not trigger extra reads or suppress non-lighting settings.
    /// Return whether anything was skipped, so a power interruption can
    /// be reported without suppressing unrelated reconnect settings.
    pub fn skip_lighting(&mut self) -> bool {
        let count = self.fields.len();
        self.fields
            .retain(|(control, _)| !control.device_lighting());
        let skipped = self.fields.len() != count || !self.zones.is_empty();
        self.zones.clear();
        self.rules.lighting.take().is_some() || skipped
    }
    pub fn from_device(unit: Unit, saved: &Saved) -> Option<Self> {
        if saved.paused || !supported(unit.pid) {
            return None;
        }
        let fields = saved.controls(unit.pid, true).collect();
        Self::assemble(unit, fields, BTreeMap::new(), None)
    }

    /// A narrow polling-only activation for a genuinely selected profile.
    /// Other settings and imported/local preview drafts remain untouched.
    /// An absent/paused/mismatched approval can stop the previous rule but
    /// cannot authorize new rates.
    pub fn polling_activation(
        unit: Unit,
        slot: Option<Slot>,
        saved: Option<&Saved>,
        profiles: Option<&crate::product::Profiles>,
    ) -> Option<Self> {
        let p = PRODUCTS.get(&unit.pid)?;
        if !p.switching() || !profile_scope(unit.pid, slot.as_ref()) {
            return None;
        }
        let mut rules = Rules {
            activate_polling: true,
            slot: slot.clone(),
            ..Rules::default()
        };
        if let (Some(saved), Some(set)) = (saved, profiles)
            && !saved.paused
            && saved.slot == slot
        {
            let fields = set
                .settings
                .get(&set.selected)
                .and_then(|s| s.get(&unit.pid));
            let mut rates = p.controls.iter().copied().filter_map(|c| {
                if !c.switchable_polling(unit.pid) {
                    return None;
                }
                let key = setting_key(c);
                let Value::Polling(hz) = *fields?.get(&key)? else {
                    return None;
                };
                (saved.values.get(&key) == Some(&Target::Setting(Value::Polling(hz)))
                    && (c.rates_for(unit.pid).contains(&hz) || polling::saved_rate(unit.pid, hz)))
                .then_some(hz)
            });
            if let Some(hz) = rates.next()
                && rates.all(|other| other == hz)
            {
                rules.desktop_polling = Some(hz);
            }
            rules.polling = confirmed_polling(unit.pid, saved, set);
        }
        Some(Self {
            wake_color: false,
            unit,
            rules,
            fields: Vec::new(),
            buttons: None,
            zones: BTreeMap::new(),
            slot,
        })
    }

    pub fn from_profile(
        unit: Unit,
        saved: &Saved,
        profiles: Option<&crate::product::Profiles>,
        macros: &[crate::bindings::Sequence],
        plate: Option<u8>,
    ) -> Option<Self> {
        if saved.paused || !supported(unit.pid) || !profile_scope(unit.pid, saved.slot.as_ref()) {
            return None;
        }
        let Some(set) = profiles else {
            return Self::new(unit, saved, None);
        };
        let mut fields = set
            .settings
            .get(&set.selected)
            .and_then(|s| s.get(&unit.pid))
            .cloned()
            .unwrap_or_default();
        if let Some(prefs) = set.preferences.get(&set.selected) {
            let p = &PRODUCTS[&unit.pid];
            let (level, effect) = super::onboard_settings::unified(p, prefs);
            if let Some(raw) = level
                && p.family == "Keyboard"
                && p.controls.iter().any(|c| matches!(c, Control::Chroma(_)))
                && let Some((control, _)) = saved.controls(unit.pid, false).find(|(c, _)| {
                    matches!(
                        c,
                        Control::Brightness {
                            extended: true,
                            zone: 5,
                            ..
                        }
                    )
                })
            {
                // Only match the same setting on the same connection and
                // slot. Self::new also requires the exact confirmed value.
                fields
                    .entry(setting_key(control))
                    .or_insert(Value::Brightness(raw));
            }
            // Do not grant a newly discovered region permission from an old
            // combined edit. Use the per-zone receipt, with unlinked edits
            // taking precedence over the combined value.
            for key in saved.values.keys() {
                let value = if key.starts_with("zone-") {
                    level.map(Value::Brightness)
                } else if key.starts_with("effect-") {
                    effect
                } else {
                    None
                };
                if let Some(v) = value {
                    fields.entry(key.clone()).or_insert(v);
                }
            }
        }
        let mut result = Self::new(unit, saved, Some(&fields)).unwrap_or_else(|| Self {
            wake_color: false,
            unit,
            buttons: None,
            fields: Vec::new(),
            zones: BTreeMap::new(),
            slot: saved.slot.clone(),
            rules: Rules {
                slot: saved.slot.clone(),
                ..Rules::default()
            },
        });
        result.buttons = live::Plan::confirmed_buttons(
            &PRODUCTS[&unit.pid],
            set,
            macros,
            plate,
            &saved.buttons,
            saved.slot.as_ref(),
        );
        if let Some(prefs) = set.preferences.get(&set.selected) {
            let p = &PRODUCTS[&unit.pid];
            result.rules.polling = confirmed_polling(unit.pid, saved, set);
            if let Some(rule) = result.rules.polling
                && result.fields.iter().any(|(c, value)| {
                    c.switchable_polling(unit.pid)
                        && *value == Target::Setting(Value::Polling(rule.desktop))
                })
            {
                result.rules.desktop_polling = Some(rule.desktop);
            }
            if let Some(options) = saved.lighting.filter(|o| {
                o.enabled() && adaptive::candidate(unit.pid) && !super::system::dual_power(unit.pid)
            }) {
                // A direct edit may have enabled just one part of an imported
                // lighting policy. Never arm the remaining draft switches.
                let current = adaptive::options(p.pid, prefs, true);
                if (!options.display || current.display)
                    && (!options.sleep() || current.sleep())
                    && (options.minutes.is_none() || options.minutes == current.minutes)
                    && (options.moving.is_none() || options.moving == current.moving)
                {
                    result.rules.lighting = Some(adaptive::Settings {
                        profile: set.selected.clone(),
                        slot: saved.slot.clone(),
                        options,
                    });
                }
            }
        }
        (result.rules.any()
            || result.buttons.is_some()
            || !result.fields.is_empty()
            || !result.zones.is_empty())
        .then_some(result)
    }

    fn new(unit: Unit, saved: &Saved, settings: Option<&BTreeMap<String, Value>>) -> Option<Self> {
        if saved.paused || !supported(unit.pid) || !profile_scope(unit.pid, saved.slot.as_ref()) {
            return None;
        }
        let matches = |k: &String, v: &Target| {
            settings
                .and_then(|s| s.get(k))
                .copied()
                .map(Target::Setting)
                .as_ref()
                == Some(v)
        };
        let zones: BTreeMap<_, _> = saved
            .values
            .iter()
            .filter(|(k, v)| (k.starts_with("zone-") || k.starts_with("effect-")) && matches(k, v))
            .map(|(k, v)| (k.clone(), *v))
            .collect();
        let fields = saved
            .controls(unit.pid, false)
            .filter(|&(c, value)| {
                // The equalizer has its own preset editor. Ordinary settings
                // must also still match the local copy for this connection.
                matches!(c, Control::PlaybackEq | Control::MicEq)
                    || matches(&setting_key(c), &value)
            })
            .collect();
        Self::assemble(unit, fields, zones, saved.slot.clone())
    }
    fn assemble(
        unit: Unit,
        mut fields: Vec<(Control, Target)>,
        zones: BTreeMap<String, Target>,
        slot: Option<Slot>,
    ) -> Option<Self> {
        let mut rules = Rules {
            slot: slot.clone(),
            ..Rules::default()
        };
        fields.retain(|&(c, t)| match (c, t) {
            (
                Control::GameMode { .. } | Control::BladeGame,
                Target::Setting(value @ (Value::GameOnly | Value::FullscreenOnly)),
            )
            | (
                Control::Listening(listening::Field::Latency),
                Target::Setting(value @ Value::AudioMode(listening::Mode::Smart)),
            ) => {
                rules.game = Some((c, value));
                false
            }
            _ => true,
        });
        (rules.any() || !fields.is_empty() || !zones.is_empty()).then_some(Self {
            wake_color: false,
            unit,
            buttons: None,
            fields,
            zones,
            slot,
            rules,
        })
    }

    pub fn restore(
        mut self,
        master: Unit,
        routes: &crate::pairing::radio::Routes,
        lighting: Option<&Arc<AtomicBool>>,
        busy: impl Fn(Control) -> bool,
    ) -> Result<usize> {
        let unit = self.unit;
        ensure!(
            master.endpoint(unit.pid) == unit
                && routes.get(&unit.pid).copied().unwrap_or(unit.pid) == master.pid,
            "Device connection changed"
        );
        // Some mice support the live DPI and profile queries without a
        // device mode reply. Only an exact match on the first read, with
        // no other settings or rules, can use the control identity check.
        let passive_dpi = match self.fields.as_slice() {
            &[(c @ Control::Dpi { .. }, Target::Setting(v @ Value::Dpi(..)))]
                if self.buttons.is_none()
                    && self.zones.is_empty()
                    && !self.rules.any()
                    && !self.rules.activate_polling
                    && self.rules.desktop_polling.is_none() =>
            {
                Some((c, v))
            }
            _ => None,
        };
        let lighting_blocked = || {
            !scenes::device_lighting_allowed(master)
                || lighting.is_none_or(|flag| flag.load(Ordering::Acquire))
        };
        if lighting_blocked() {
            self.skip_lighting();
        }
        if master.pid != unit.pid {
            self.fields.retain(|(c, _)| !c.original_receiver_only());
        }
        let unavailable = |c: Control| busy(c) || c.device_lighting() && lighting_blocked();
        let slot = self.slot.clone();
        let buttons = self
            .buttons
            .take()
            .filter(|b| b.button_control().is_some_and(|c| !unavailable(c)));
        Scope::Device(master).run(|| {
            // Never consume another editor's connection or its read baseline.
            let mut session = Session::default();
            let p = &PRODUCTS[&unit.pid];
            let selected = self.fields.iter().map(|&(c, _)| c).collect::<Vec<_>>();
            let mut connection = super::ble::RestoreConnection::default();
            let count = self.run(unavailable, |edit| {
                if let Some(change) = edit {
                    // A mixed restore may include unrelated buttons, audio
                    // or polling settings. Bind only the lighting operation
                    // to the permission that was active when it started.
                    if change.control.device_lighting() {
                        let flag = lighting.context(scenes::MANAGEMENT_DISABLED)?;
                        scenes::with_management(flag, || {
                            scenes::require_management()?;
                            session.apply_checked(change, &mut None, slot.as_ref())
                        })?;
                    } else {
                        session.apply_checked(change, &mut None, slot.as_ref())?;
                    }
                }
                // Avnera needs two feature transactions per field. Do not
                // query unrelated lights or timers on every gain change.
                if matches!(p.controls.first(), Some(Control::Sound(_))) {
                    let (device, rows) = sound::open_selected(p, |c| selected.contains(&c))?;
                    session.1 = Some(super::SpecialSession::Sound(device));
                    return Ok(rows);
                }
                let rows = session.read_via(unit.pid, routes)?;
                if unit.bluetooth {
                    connection.hold(&session, unit)?;
                }
                if let Some(key) = &slot {
                    let observed = if edit.is_none()
                        && passive_dpi.is_some_and(|pair| reading(&rows, pair.0) == Some(pair))
                    {
                        session.observed_control_key()
                    } else {
                        session.observed_key()
                    };
                    ensure!(
                        observed.as_ref() == Some(key),
                        "The active slot no longer matches this profile"
                    );
                }
                Ok(rows)
            })?;
            let Some(buttons) = buttons else {
                return Ok(count);
            };
            if session.0.is_none() {
                session.read_via(unit.pid, routes)?;
            }
            if let Some(key) = &slot {
                ensure!(
                    session.observed_key().as_ref() == Some(key),
                    "Profile changed before restoring buttons"
                );
            }
            Ok(count + buttons.restore_buttons(&mut session)?)
        })
    }

    fn run(
        self,
        busy: impl Fn(Control) -> bool,
        mut exchange: impl FnMut(Option<Change>) -> Result<Readings>,
    ) -> Result<usize> {
        let pid = self.unit.pid;
        let mut fields: Vec<_> = self.fields.into_iter().filter(|(c, _)| !busy(*c)).collect();
        if fields.is_empty() && self.zones.is_empty() {
            return Ok(0);
        }
        let mut rows = exchange(None)?;
        let mut unreadable = Vec::new();
        for (key, value) in self.zones {
            let mut zones = rows.iter().map(|(c, _)| *c).filter(|c| {
                matches!(c, Control::Effect { .. } | Control::Zone { .. }) && setting_key(*c) == key
            });
            match zones.next().filter(|_| zones.next().is_none()) {
                // Dynamic zones can be live-only on a particular connection.
                // Apply the same rule to receipts imported from older profiles.
                Some(c) if eligible(pid, c) && !busy(c) => fields.push((c, value)),
                Some(_) => (),
                None => unreadable.push(key),
            }
        }
        // A stage write can select new live DPI. An effect can reset its
        // brightness. Resolve those dependent values from the new read.
        fields.sort_by_key(|(c, _)| match c {
            Control::Camera(super::camera::Property::Picture) => 0,
            Control::Dpi { .. } | Control::Zone { .. } | Control::Brightness { .. } => 2,
            _ => 1,
        });
        let mut writes = 0;
        for (kind, target) in fields {
            let key = setting_key(kind);
            let mut available = rows
                .iter()
                .map(|(c, _)| *c)
                .filter(|&c| eligible(pid, c) && setting_key(c) == key);
            let Some(control) = available.next().filter(|_| available.next().is_none()) else {
                unreadable.push(key);
                continue;
            };
            if busy(control) || control.profile_polling_slot().is_some() {
                continue;
            }
            // Re-read after each write. Several headsets pack related settings
            // into one report, and a stale flag can undo the previous field.
            let Some((mut control, mut previous)) = reading(&rows, control) else {
                unreadable.push(key);
                continue;
            };
            // A legacy timer can report a value outside the writable grid.
            // Only an explicit edit may replace a timer we cannot put back.
            if matches!(control, Control::Sleep(_) | Control::BluetoothMouseSleep)
                && !compatible(pid, previous, previous, control)
            {
                continue;
            }
            let target = target.resolve(pid, control, previous)?;
            // Repair only the observed firmware reset, never another color,
            // an off state, a custom stream or a newly discovered region.
            if self.wake_color
                && !matches!(
                    previous,
                    Value::Effect(3, _) | Value::Preset(super::presets::Preset::Spectrum(_))
                )
            {
                continue;
            }
            if matches!(previous, Value::Effect(8, _))
                || matches!(
                    target,
                    Value::Effect(8, _)
                        | Value::GameOnly
                        | Value::FullscreenOnly
                        | Value::UsbMode(_)
                )
            {
                continue;
            }
            for _ in 0..2 {
                let Some(next) = difference(pid, control, previous, target)? else {
                    break;
                };
                let change = Change {
                    pid,
                    control,
                    previous,
                    next,
                };
                rows = exchange(Some(change))
                    .with_context(|| format!("Could not restore {}", control.label()))?;
                writes += 1;
                let (fresh, actual) = change
                    .refreshed(&rows)
                    .with_context(|| format!("Cannot verify {}", control.label()))?;
                control = fresh;
                ensure!(
                    difference(pid, control, actual, next)?.is_none(),
                    "{} was not confirmed",
                    control.label()
                );
                previous = actual;
            }
            ensure!(
                difference(pid, control, previous, target)?.is_none(),
                "{} was not restored",
                control.label()
            );
        }
        ensure!(
            unreadable.is_empty(),
            "Could not check {}. Left those settings alone.",
            unreadable.join(", ")
        );
        Ok(writes)
    }
}

// Already displaying the saved percentage is enough to skip a restore.
// It cannot confirm that a newly requested raw byte reached the device.
fn same_threshold(pid: u16, want: u8, have: u8) -> bool {
    use super::power::*;
    writable_threshold(pid, want)
        && readable_threshold(pid, have)
        && threshold_raw(pid, threshold_percent_for(pid, have).into()) == Some(want)
}

fn difference(pid: u16, control: Control, live: Value, target: Value) -> Result<Option<Value>> {
    if live == target {
        if let (Some((_, saved)), Value::Polling(wanted)) = (control.saved_polling(), target)
            && saved != wanted
        {
            return Ok(Some(target));
        }
        return Ok(None);
    }
    match (control, live, target) {
        (
            Control::Timer(super::timers::Field::GlobalDim, _),
            Value::Toggle(_),
            Value::Toggle(_),
        ) if eligible(pid, control) => return Ok(Some(target)),
        (Control::Dynamic, Value::Dynamic(a), Value::Dynamic(b)) if a.matches(b) => {
            return Ok(None);
        }
        (
            Control::Threshold(_) | Control::BluetoothThreshold,
            Value::Threshold(a),
            Value::Threshold(b),
        ) if same_threshold(pid, b, a) => {
            return Ok(None);
        }
        (
            Control::PlaybackEq,
            Value::StoredEq(bank),
            Value::StoreEq(bands::order::Edit::Activate(id)),
        ) => {
            ensure!(
                bank.is_enabled(id),
                "The saved EQ preset is no longer enabled"
            );
            return Ok((id != bank.active).then_some(target));
        }
        (Control::PlaybackEq, Value::BandEq(mut a), Value::BandEq(b)) => {
            if a.enabled != b.enabled {
                ensure!(
                    a.enabled.is_some() && b.enabled.is_some(),
                    "Unexpected EQ switch"
                );
                // Let bands::change validate the entire target before enabling
                // the DSP and restore the switch if the curve cannot be applied.
                if bands::audible_switch(pid) && b.enabled == Some(true) {
                    return Ok(Some(target));
                }
                a.enabled = b.enabled;
                return Ok(Some(Value::BandEq(a)));
            }
            if a.selection() == b {
                return Ok(None);
            }
        }
        (Control::PlaybackEq, Value::HeadphoneEq(a), Value::HeadphoneEq(b))
            if a.selection() == b =>
        {
            return Ok(None);
        }
        (Control::MicEq, Value::MicEq(a), Value::MicEq(b)) if a.selection() == b => {
            return Ok(None);
        }
        _ => {}
    }
    ensure!(
        compatible(pid, target, live, control),
        "Incompatible saved {}",
        control.label()
    );
    Ok(Some(target))
}

#[cfg(test)]
mod tests;
