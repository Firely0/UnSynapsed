//! Profile-addressed settings. The editor's map can also contain device-wide,
//! live-only and obsolete keys. Only select controls exposed by this USB
//! route with a known nonzero profile selector and matching read-back.
use super::{Control, Link, PRODUCTS, Product, Value, effect_control, onboard, regions, stages};
use crate::product::{Preference, Preferences, Profiles, preference_key};
use anyhow::{Context, Result, bail, ensure};
use std::collections::BTreeMap;

// A rejected aggregate GET does not establish a stored master value.
#[derive(Debug)]
pub(super) struct BasiliskMixedStoredBrightness(pub [u8; 3]);

impl std::fmt::Display for BasiliskMixedStoredBrightness {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Stored wheel, logo and underglow brightness differ: {:?}",
            self.0
        )
    }
}
impl std::error::Error for BasiliskMixedStoredBrightness {}

const ALL_LEVELS: &str = "Lighting brightness";
const ALL_EFFECTS: &str = "Quick effect";

// Trinity's rzDevice25.getBrightness resolves "all regions" through 0F/80
// before 0F/84. Region 0 is the SET destination. Check every LED in Razer's
// DeviceManifest_103_0, since a single level must never mask distinct values.
fn trinity_brightness(l: &mut Link, slot: u8) -> Result<Value> {
    let tx = 0x1f;
    let data = l.request(tx, 15, 0x80, 80, &[])?;
    let mut zones = super::region_records(&data)?
        .chunks_exact(5)
        .filter(|row| *row != [0; 5])
        .map(|row| row[0])
        .collect::<Vec<_>>();
    zones.sort_unstable();
    ensure!(zones == [1, 4, 17], "Unexpected Trinity lighting regions");
    matching_levels(
        l,
        slot,
        [1, 4, 17],
        "Wheel, logo and side brightness differ. Check the individual zones",
    )
}

fn matching_levels(
    l: &mut Link,
    slot: u8,
    [first, second, third]: [u8; 3],
    mismatch: &'static str,
) -> Result<Value> {
    let read = |l: &mut Link, zone| Control::Zone { tx: 0x1f, zone }.read_at(l, slot);
    let level = read(l, first)?;
    for zone in [second, third] {
        ensure!(read(l, zone)? == level, mismatch);
    }
    Ok(level)
}

/// Resolve linked values with the same rounding and link switches for
/// live restoration and an explicit onboard review.
pub(super) fn unified(p: &Product, prefs: &Preferences) -> (Option<u8>, Option<Value>) {
    let get = |group: &str, label: &str| prefs.get(&preference_key("Lighting", group, label));
    let level = match (
        get("Brightness", "Enabled"),
        get("Brightness", "Brightness"),
    ) {
        (Some(Preference::Toggle(false)), _) => Some(0),
        (None | Some(Preference::Toggle(true)), Some(Preference::Number(n @ 0..=100))) => {
            Some(((n * 255 + 50) / 100) as u8)
        }
        _ => None,
    };
    let level = level.filter(|_| super::presets::together(p.model, true, |k| prefs.get(k)));
    let effect = super::presets::from_preferences(|name| get("Effects", name))
        .ok()
        .flatten()
        .filter(|_| super::presets::together(p.model, false, |k| prefs.get(k)));
    (level, effect)
}

// Imported unified lighting lives in preference fields. Preserve the user's
// more specific edits and expand unified requests only after reading the
// actual decorative regions and checking their effect masks.
pub fn project(
    p: &Product,
    profiles: &Profiles,
    mut settings: BTreeMap<String, Value>,
) -> BTreeMap<String, Value> {
    settings.remove(ALL_LEVELS);
    settings.remove(ALL_EFFECTS);
    let Some(prefs) = profiles.preferences.get(&profiles.selected) else {
        return settings;
    };
    let Some(spec) = onboard::spec(p.pid).filter(|s| s.feature("brightness")) else {
        return settings;
    };
    let (level, effect) = unified(p, prefs);
    let chroma = p.controls.iter().any(|c| matches!(c, Control::Chroma(_)));
    if let Some(raw) = level {
        let master = p.controls.iter().find(|c| c.brightness_zone() == Some(0));
        if let Some(master) = master {
            settings
                .entry(master.label().into())
                .or_insert(Value::Brightness(raw));
        } else if chroma {
            settings.insert(ALL_LEVELS.into(), Value::Brightness(raw));
        } else {
            for c in p
                .controls
                .iter()
                .filter(|c| c.stored(spec) && c.brightness_zone().is_some())
            {
                settings
                    .entry(c.label().into())
                    .or_insert(Value::Brightness(raw));
            }
        }
    }
    if chroma && let Some(value) = effect {
        settings.insert(ALL_EFFECTS.into(), value);
    }
    settings
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Entry {
    control: Control,
    before: Value,
    target: Value,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plan {
    pid: u16,
    slot: u8,
    entries: Vec<Entry>,
    pub included: Vec<String>,
    pub skipped: Vec<String>,
}

impl Plan {
    fn include(&mut self, entry: Entry) {
        self.included.push(format!(
            "{} · {}",
            entry.control.label(),
            entry.target.display()
        ));
        self.entries.push(entry);
    }

    pub fn has_lighting(&self) -> bool {
        self.entries.iter().any(|e| e.control.device_lighting())
    }
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Probe only an approved unified effect when a new slot becomes
    /// addressable. An effect that was excluded on the active slot must
    /// stay local even if the new slot happens to support it. Explicit
    /// per-zone requests remain subject to the normal strict readback.
    pub(crate) fn restrict_projection(&self, settings: &mut BTreeMap<String, Value>) {
        if !self.entries.iter().any(|e| {
            matches!(e.control, Control::Effect { zone, .. }
            if !settings.contains_key(&format!("effect-{zone}")))
        }) {
            settings.remove(ALL_EFFECTS);
        }
    }

    // An unallocated slot has no settings to inspect yet. Compare the
    // approved destinations and values, not the display text (which can
    // mention the probe slot). Same-slot confirmation still uses full Eq.
    pub(crate) fn same_scope(&self, other: &Self) -> bool {
        let scope = |e: &Entry| (e.control, e.target);
        self.pid == other.pid
            && self
                .entries
                .iter()
                .map(scope)
                .eq(other.entries.iter().map(scope))
    }
}

/// Cynosa Chroma (022A) and Tartarus V2 (022B) trim unused trailing fields
/// and clear the color-count flag of Breathing and Starlight.
fn trimmed_backlight(b: &mut Vec<u8>) {
    match b[..] {
        [0, 5, 0 | 3 | 8] => b.resize(6, 0),
        [0, 5, 4, _, _] => b.push(0),
        [0, 5, 2, 0, 0, count @ 1..=2, ..] | [0, 5, 7, 0, _, count @ 1..=2, ..]
            if b.len() == 6 + 3 * usize::from(count) =>
        {
            b[3] = count;
        }
        _ => {}
    }
}

// #70: the 00B9 wheel sometimes retains a previous one-color palette
// and speed in the fixed-size Off/Spectrum report. Normalize only the
// observed unused fields. In particular, never repair a selector mismatch.
fn normalize_wheel(b: &mut Vec<u8>) {
    if b.len() == 12 && matches!(b[..], [0, 1, 0 | 3, 1, 40, 1, ..]) {
        b.truncate(6);
        b[3..].fill(0);
    }
}

pub(super) enum ColorRead {
    Stored(Value),
    // An exact live echo can guard a manual save. It is never the previous
    // slot value, and cannot be used to verify, undo or replay a write.
    LiveEcho(Vec<u8>),
}

/// #70: a power cycle with the app closed confirmed the wheel SET, even
/// though this receiver answers the slot 1 GET with a slot 0 report.
/// Keep all other callers (especially full-profile writes) strictly addressed.
pub(super) fn read_static_color(l: &mut Link, control: Control, slot: u8) -> Result<ColorRead> {
    if let Control::Effect {
        tx: 0x1f,
        zone: 1,
        mask,
    } = control
        && (l.pid, slot) == (0x00b9, 1)
        && l.io.paired_receiver().is_none()
    {
        let bytes = effect_report(l, 0x1f, slot, 1)?;
        if matches!(bytes.len(), 6 | 9 | 12) && bytes.starts_with(&[0, 1]) {
            let mut live = bytes.clone();
            normalize_wheel(&mut live);
            let value = super::presets::decode(&live, mask, 0, 1)?;
            ensure!(
                super::presets::supported(mask, value),
                "Unknown lighting options. Select a standard effect before replacing this zone."
            );
            return Ok(ColorRead::LiveEcho(bytes));
        }
        return super::presets::decode(&bytes, mask, slot, 1).map(ColorRead::Stored);
    }
    control.read_at(l, slot).map(ColorRead::Stored)
}

fn effect_report(l: &mut Link, tx: u8, slot: u8, zone: u8) -> Result<Vec<u8>> {
    let mut b = l.request(tx, 15, 0x82, 80, &[slot, zone])?;
    if (l.pid, tx, slot, zone) == (0x00b9, 0x1f, 0, 1) && l.io.paired_receiver().is_none() {
        normalize_wheel(&mut b);
    }
    // BlackWidow V4 Pro (#20) can return one unused RGB triplet on the
    // live keyboard backlight. Synapse's Spectrum decoder ignores that
    // color and its encoder sends none. The RGB bytes were not in the
    // diagnostic. Only accept this exact shape on the reported route.
    if (l.pid, tx, slot, zone) == (0x028d, 0x1f, 0, 5)
        && matches!(b[..], [0, 5, 3, 0, 0, 1, _, _, _])
    {
        b.truncate(6);
        b[5] = 0;
    }
    // The Thunderbolt 5 Dock Chroma reports spectrum cycling at
    // startup with speed 4 and a single red palette entry.
    if (l.pid, tx, slot, zone) == (0xf52, 0x1f, 0, 5) && b == [0, 5, 3, 0, 4, 1, 255, 0, 0] {
        b = vec![0, 5, 3, 0, 0, 0];
    }
    // The 165 Hz stand omits the empty palette for spectrum cycling.
    if (l.pid, tx, slot, zone) == (super::display::FAST, 0x1f, 0, 5) && b == [0, 5, 3] {
        b.resize(6, 0);
    }
    // Lancehead TE (FW 01.03) reads and writes stored slots 1..=5
    // independently, clears byte 0 to zero on 12-byte stored 0F/82 replies,
    // and leaves one unused color on a fresh slot's Spectrum (also echoed
    // on live slot 0 after activating that slot).
    if l.direct_lancehead_te()
        && tx == 0x1f
        && slot <= 5
        && matches!(zone, 1 | 4 | 16 | 17)
        && b.len() == 12
        && b[0] == 0
        && b[1] == zone
    {
        // Custom frames are live-only. Never turn a stream echo into
        // the saved effect or the previous value of a profile write.
        if b[2] == 8 {
            ensure!(
                slot == 0 && b[3..].iter().all(|&v| v == 0),
                "Unknown lighting options. Select a standard effect before replacing this zone."
            );
        }
        b[0] = slot;
        if matches!(b[2..6], [3, 0, 0, 1]) {
            b.truncate(6);
            b[5] = 0;
        }
    }
    if matches!(l.pid, 0x022a | 0x022b | 0x0298)
        && (tx, slot, zone) == (0x1f, 0, 5)
        && l.io.paired_receiver().is_none()
    {
        if matches!(l.pid, 0x022a | 0x022b) {
            trimmed_backlight(&mut b);
        }
        // A streaming echo confirms ownership only with no options or
        // palette. The generic ID 8 decoder otherwise ignores flags/rate.
        ensure!(
            !b.starts_with(&[0, 5, 8]) || b[3..].iter().all(|&x| x == 0),
            "Unknown lighting options. Select a standard effect before replacing this zone."
        );
    }
    Ok(b)
}

impl Control {
    // Ordinary edits use the selected physical profile. Legacy LED, live
    // and device-global selectors have separate meanings and stay untouched.
    pub(super) fn edit_slot(self, l: &mut Link) -> Result<u8> {
        self.checked_edit_slot(l, None)
    }
    pub(super) fn checked_edit_slot(self, l: &mut Link, reviewed: Option<u8>) -> Result<u8> {
        // A second GET after the session guard can already belong to a
        // different bank. Compare only selectors that follow the active slot.
        let checked = |slot| {
            ensure!(
                reviewed.is_none_or(|id| id == slot),
                "The active profile changed. Read controls again."
            );
            Ok(slot)
        };
        if let Self::FastPolling {
            query: super::polling::Query::Profile { slot, receiver },
            ..
        } = self
        {
            ensure!(
                l.io.paired_receiver() == receiver && onboard::active(l)? == slot,
                "Active polling profile changed. Read controls again"
            );
            return checked(slot);
        }
        if matches!(self, Self::FastPolling { .. }) && super::polling::profile_keyboard(l.pid) {
            return checked(onboard::baseline(l)?.unwrap_or(1));
        }
        if matches!(
            self,
            Self::Dpi { .. }
                | Self::Stages { .. }
                | Self::Brightness { extended: true, .. }
                | Self::Scroll(_)
                | Self::FreeSpin
                | Self::Acceleration
                | Self::SmartReel
                | Self::FastPolling {
                    store_tx: Some(_),
                    ..
                }
                | Self::SwitchOptimization
        ) && onboard::spec(l.pid).is_some_and(|s| s.slots > 1)
        {
            return checked(onboard::active(l)?);
        }
        Ok(1)
    }

    fn stored(self, spec: &onboard::Spec) -> bool {
        match self {
            Self::Dpi { .. } | Self::Stages { .. } => spec.feature("dpi"),
            // ProfilePolling and store_tx have exact per-link allowlists,
            // including products overriding the base OBM polling flag.
            Self::ProfilePolling(_) => true,
            Self::FastPolling { store_tx, .. } => {
                store_tx.is_some() || spec.feature("highSpeedPollingRate")
            }
            Self::Brightness { extended: true, .. } | Self::Chroma(_) => spec.feature("brightness"),
            Self::Scroll(_) | Self::FreeSpin | Self::Acceleration | Self::SmartReel => {
                spec.feature("scrollWheel")
            }
            Self::Gamepad(s) => s.profile_supported() && spec.feature("controllerGroup"),
            _ => false,
        }
    }

    /// Which regular control reads actually select a stored profile?
    /// Merely being exportable is insufficient. In particular, the DPI
    /// and per-zone editors query selector zero. A dual polling response
    /// carries the separate stored observation in `saved_polling`.
    pub fn reads_stored_profile(self, pid: u16) -> bool {
        match self {
            Self::FastPolling { .. } | Self::ProfilePolling(_) => !self.reads_live_polling(pid),
            Self::Stages { .. }
            | Self::Brightness { extended: true, .. }
            | Self::Scroll(_)
            | Self::FreeSpin
            | Self::Acceleration
            | Self::SmartReel
            | Self::Gamepad(_) => onboard::spec(pid).is_some_and(|spec| self.stored(spec)),
            _ => false,
        }
    }

    fn brightness_zone(self) -> Option<u8> {
        match self {
            Self::Brightness {
                extended: true,
                zone,
                ..
            }
            | Self::Zone { zone, .. } => Some(zone),
            _ => None,
        }
    }

    // Zero is the explicit live selector for the shared interactive reads.
    // Review and storage require a nonzero slot.
    pub(super) fn read_at(self, l: &mut Link, slot: u8) -> Result<Value> {
        match self {
            Self::Dpi { tx, max } => {
                let [id, a, b, c, d, ..] = l.request(tx, 4, 0x85, 7, &[slot])?[..] else {
                    bail!("Invalid DPI response")
                };
                let x = u16::from_be_bytes([a, b]);
                let y = u16::from_be_bytes([c, d]);
                ensure!(
                    id == slot && (100..=max).contains(&x) && (100..=max).contains(&y),
                    "Unexpected DPI profile or range"
                );
                Ok(Value::Dpi(x, y))
            }
            Self::Stages { tx, max } => {
                stages::decode_slot(&stages::fetch_slot(l, tx, slot)?, max, slot)
            }
            Self::ProfilePolling(p) => p.read_slot(l, slot),
            Self::FastPolling { tx, query, .. } => {
                let len = query.size(l, slot)?;
                // The mouse handles both GETs. On 0091/00C3 only the saved
                // SET uses the distinct FF address in store_tx.
                let reply = l.request(tx, 0, 0xc0, len, &[slot])?;
                let [id, code] = reply[..] else {
                    bail!(
                        "Polling selector {slot} returned {} bytes, expected 2",
                        reply.len()
                    )
                };
                ensure!(
                    id == slot && code.is_power_of_two(),
                    "Invalid polling profile or divisor"
                );
                let hz = 8000 / u16::from(code);
                ensure!(
                    self.rates_for(l.pid).contains(&hz) || super::polling::saved_rate(l.pid, hz),
                    "Unsupported polling rate"
                );
                Ok(Value::Polling(hz))
            }
            Self::Brightness {
                tx: 0x3f,
                extended: true,
                zone: 0,
            } if l.pid == 0x67 => trinity_brightness(l, slot),
            Self::Brightness {
                tx: 0x1f,
                extended: true,
                zone: 0,
            } if matches!(
                (l.pid, l.io.paired_receiver()),
                (0x00cc, None) | (0x00cd, Some((0x00a4, _)))
            ) =>
            {
                match l.request(0x1f, 15, 0x84, 3, &[slot, 0]) {
                    Ok(b) => {
                        ensure!(
                            b.len() == 3 && b[..2] == [slot, 0],
                            "Invalid brightness response"
                        );
                        Ok(Value::Brightness(b[2]))
                    }
                    Err(error)
                        if error
                            .downcast_ref::<crate::link::DeviceStatus>()
                            .and_then(|status| status.code_for(l.pid))
                            == Some(3) =>
                    {
                        // The dock child rejects the same master GET. Read
                        // the requested profile, never live slot zero as a
                        // substitute for an unreadable stored value.
                        let mut levels = [0; 3];
                        for (i, zone) in [1, 4, 10].into_iter().enumerate() {
                            let Value::Brightness(raw) =
                                (Control::Zone { tx: 0x1f, zone }).read_at(l, slot)?
                            else {
                                bail!("Invalid Basilisk brightness response");
                            };
                            levels[i] = raw;
                        }
                        if levels.iter().all(|&v| v == levels[0]) {
                            Ok(Value::Brightness(levels[0]))
                        } else {
                            Err(BasiliskMixedStoredBrightness(levels).into())
                        }
                    }
                    Err(error) => Err(error),
                }
            }
            super::gamepad::STRIP_BRIGHTNESS => super::gamepad::strip_brightness(l, slot),
            Self::Brightness {
                tx,
                extended: true,
                zone,
            }
            | Self::Zone { tx, zone } => {
                let b = l.request(tx, 15, 0x84, 3, &[slot, zone])?;
                ensure!(
                    b.len() == 3 && b[..2] == [slot, zone],
                    "Invalid brightness response"
                );
                Ok(Value::Brightness(b[2]))
            }
            Self::Effect { tx, zone, mask } => {
                let bytes = effect_report(l, tx, slot, zone)?;
                // A global Wave GET is valid without changing the advertised
                // individual-zone write mask or stored-slot capabilities.
                let decode_mask = if slot == 0
                    && bytes.get(2) == Some(&4)
                    && super::quick_lighting::global_wave_readback(l, tx, zone, mask)
                {
                    mask | (1 << 4)
                } else {
                    mask
                };
                super::presets::decode(&bytes, decode_mask, slot, zone)
            }
            Self::Scroll(s) => s.read(l, slot),
            Self::FreeSpin | Self::Acceleration | Self::SmartReel => {
                let (tx, class, op, _, _) = self.toggle(&[slot])?;
                match l.request(tx, class, op | 0x80, 2, &[slot])?[..] {
                    [id, state @ 0..=1] if id == slot => Ok(Value::Toggle(state == 1)),
                    _ => bail!("Invalid wheel profile or state"),
                }
            }
            Self::Gamepad(s) => s.read_slot(l, slot),
            _ => bail!("Unavailable profile control"),
        }
    }

    fn validate_target(self, pid: u16, target: Value) -> Result<()> {
        match (self, target) {
            (Self::Dpi { max, .. }, Value::Dpi(x, y))
                if (100..=max).contains(&x) && (100..=max).contains(&y) =>
            {
                stages::check_pair(pid, [x, y])?
            }
            (Self::Stages { .. }, Value::Stages { .. }) => (), // validated against the original report by encode_slot
            (
                Self::ProfilePolling(_) | Self::FastPolling { .. } | Self::Gamepad(_),
                Value::Polling(hz),
            ) if self.rates_for(pid).contains(&hz) => (),
            (Self::Gamepad(s), Value::Toggle(_))
                if matches!(s.starting_value(), Value::Toggle(_)) && s.profile_supported() => {}
            (Self::Gamepad(s), Value::Socd(mode))
                if matches!(s.starting_value(), Value::Socd(_))
                    && s.profile_supported()
                    && super::gamepad::socd_options(pid).contains(&mode) => {}
            (Self::Gamepad(s), Value::Deadzone(pct))
                if matches!(s.starting_value(), Value::Deadzone(_))
                    && super::gamepad::DEADZONES.contains(&pct) => {}
            (Self::Gamepad(s), Value::Motors(steps))
                if matches!(s.starting_value(), Value::Motors(_))
                    && steps.iter().all(|&v| v <= 6) => {}
            (Self::Gamepad(s), Value::Clutch(pct))
                if matches!(s.starting_value(), Value::Clutch(_))
                    && super::gamepad::CLUTCH.contains(&pct) => {}
            (Self::Gamepad(s), Value::Trigger(t))
                if matches!(s.starting_value(), Value::Trigger(_)) && t.valid() => {}
            (Self::Scroll(s), v) if s.accepts(v) => (),
            (Self::FreeSpin | Self::Acceleration | Self::SmartReel, Value::Toggle(_)) => (),
            (Self::Effect { mask, .. }, v) if super::presets::supported(mask, v) => {}
            (_, Value::Brightness(_)) if self.brightness_zone().is_some() => (),
            _ => bail!("Invalid value for {}", self.label()),
        }
        Ok(())
    }

    pub(super) fn write_at(
        self,
        l: &mut Link,
        slot: u8,
        before: Value,
        target: Value,
    ) -> Result<()> {
        self.write_at_reviewed(l, slot, before, target, None)
    }

    pub(super) fn write_at_reviewed(
        self,
        l: &mut Link,
        slot: u8,
        before: Value,
        target: Value,
        bank: Option<super::backlight::Bank>,
    ) -> Result<()> {
        ensure!(
            slot != 0 || matches!(self, Self::Zone { .. } | Self::Effect { .. }),
            "Missing profile selector"
        );
        self.validate_target(l.pid, target)?;
        match (self, target) {
            (Self::Dpi { tx, .. }, Value::Dpi(x, y)) => {
                let [a, b] = x.to_be_bytes();
                let [c, d] = y.to_be_bytes();
                l.request(tx, 4, 5, 7, &[slot, a, b, c, d, 0, 0])?;
            }
            (Self::Stages { tx, max }, _) => stages::update(l, tx, max, slot, before, target)?,
            (Self::ProfilePolling(p), Value::Polling(hz)) => p.write_slot(l, slot, hz)?,
            (Self::FastPolling { .. }, Value::Polling(hz)) => self.set_fast(l, slot, hz)?,
            (
                Self::Brightness {
                    tx,
                    extended: true,
                    zone,
                }
                | Self::Zone { tx, zone },
                Value::Brightness(raw),
            ) => {
                if matches!(self, Self::Zone { .. }) {
                    ensure!(regions(l, tx)?.contains(&self), "Lighting zone changed");
                } else if self == super::gamepad::STRIP_BRIGHTNESS {
                    ensure!(
                        super::gamepad::strip_brightness(l, slot)? == before,
                        "Lighting zone changed"
                    );
                } else if l.pid == 0x67 && zone == 0 {
                    ensure!(
                        tx == 0x3f && trinity_brightness(l, slot)? == before,
                        "Trinity lighting changed. Read the profile again"
                    );
                }
                if let Some(bank) = bank {
                    bank.check(l)?;
                }
                l.request(tx, 15, 4, 3, &[slot, zone, raw])?;
            }
            (Self::Effect { tx, zone, .. }, value) => {
                ensure!(!self.live_only_for(l.pid), "Unavailable profile control");
                let available = if super::quick_lighting::monochrome(l.pid) {
                    slot == 0
                        && matches!((before, value),
                        (Value::Effect(1 | 2, a), Value::Effect(1 | 2, b)) if a == b)
                } else {
                    regions(l, tx)?.contains(&Self::Zone { tx, zone })
                };
                ensure!(
                    available && effect_control(l, tx, zone)? == self,
                    "Lighting capabilities changed"
                );
                let data = super::presets::data(slot, zone, value)?;
                l.request(tx, 15, 2, data.len() as u8, &data)?;
            }
            (Self::Scroll(s), v) => s.write(l, slot, before, v)?,
            (Self::FreeSpin | Self::Acceleration | Self::SmartReel, Value::Toggle(enabled)) => {
                let (tx, class, op, _, _) = self.toggle(&[slot])?;
                l.request(tx, class, op, 2, &[slot, u8::from(enabled)])?;
            }
            (Self::Gamepad(s), _) => s.write_slot(l, slot, target)?,
            _ => bail!("Unavailable profile control"),
        }
        Ok(())
    }
}

// Read only controls whose protocol includes a stored slot selector. A
// live-only value (including the active lighting preview) is never a backup.
pub(super) fn snapshot(
    l: &mut Link,
    slot: u8,
    peer: Option<super::gamepad::Peer>,
    warnings: &mut Vec<String>,
) -> Result<BTreeMap<String, Value>> {
    let spec = onboard::spec(l.pid).context("Unknown onboard route")?;
    ensure!((1..=spec.slots).contains(&slot), "Invalid slot");
    let mut controls = BTreeMap::new();
    let p = &PRODUCTS[&l.pid];
    for &c in &p.controls {
        let c = super::polling::for_link(l, c);
        if !c.stored(spec) {
            continue;
        }
        if let Control::Chroma(tx) = c {
            let zones = match regions(l, tx) {
                Ok(zones) => zones,
                Err(e) => {
                    warnings.push(format!("Skipped lighting zones · {e}"));
                    continue;
                }
            };
            for region in zones {
                let Control::Zone { zone, .. } = region else {
                    continue;
                };
                if !p
                    .controls
                    .iter()
                    .any(|c| c.stored(spec) && c.brightness_zone() == Some(zone))
                {
                    controls.insert(format!("zone-{zone}"), region);
                }
                match effect_control(l, tx, zone) {
                    Ok(effect) => {
                        controls.insert(format!("effect-{zone}"), effect);
                    }
                    Err(e) => warnings.push(format!("Skipped effect {zone} · {e}")),
                }
            }
        } else {
            let c = match c {
                Control::Gamepad(s) => Control::Gamepad(s.for_profile(peer)),
                other => other,
            };
            ensure!(
                controls.insert(c.label().to_owned(), c).is_none(),
                "Ambiguous control {}",
                c.label()
            );
        }
    }
    let mut values = BTreeMap::new();
    for (name, control) in controls {
        match control.read_at(l, slot).and_then(|v| {
            control.validate_target(l.pid, v)?;
            Ok(v)
        }) {
            Ok(value) => {
                values.insert(name, value);
            }
            Err(e) => warnings.push(format!("Skipped {name} · {e}")),
        }
    }
    Ok(values)
}

fn destinations(
    l: &mut Link,
    settings: &mut BTreeMap<String, Value>,
) -> Result<BTreeMap<String, Control>> {
    let spec = onboard::spec(l.pid).context("Unknown onboard route")?;
    let product = PRODUCTS.get(&l.pid).context("Unknown product")?;
    let mut found = BTreeMap::new();
    // Empty and local-only plans must stay offline. Bind the controller
    // once, only when there is an actual preset setting to review.
    let peer = if spec.controller()
        && product
            .controls
            .iter()
            .any(|c| c.stored(spec) && settings.contains_key(c.label()))
    {
        super::gamepad::peer(l)?
    } else {
        None
    };
    for &c in &product.controls {
        let c = if settings.contains_key(c.label()) {
            super::polling::for_link(l, c)
        } else {
            c
        };
        if !c.stored(spec) {
            continue;
        }
        let c = match c {
            Control::Gamepad(s) => Control::Gamepad(s.for_profile(peer)),
            other => other,
        };
        if let Control::Chroma(tx) = c {
            let level = settings.remove(ALL_LEVELS);
            let effect = settings.remove(ALL_EFFECTS);
            if level.is_some()
                || effect.is_some()
                || settings
                    .keys()
                    .any(|k| k.starts_with("zone-") || k.starts_with("effect-"))
            {
                for region in regions(l, tx)? {
                    let Control::Zone { zone, .. } = region else {
                        continue;
                    };
                    let key = format!("zone-{zone}");
                    if let Some(value) = level
                        && !product.controls.iter().any(|c| {
                            c.brightness_zone() == Some(zone) && settings.contains_key(c.label())
                        })
                    {
                        settings.entry(key.clone()).or_insert(value);
                    }
                    found.insert(key, region);
                    let key = format!("effect-{zone}");
                    if let Some(value) = effect {
                        settings.entry(key.clone()).or_insert(value);
                    }
                    if let Some(&value) = settings.get(&key) {
                        let control = effect_control(l, tx, zone)?;
                        if let Control::Effect { mask, .. } = control
                            && !super::presets::supported(mask, value)
                        {
                            continue;
                        }
                        found.insert(key, control);
                    }
                }
            }
        } else {
            ensure!(
                found.insert(c.label().to_owned(), c).is_none(),
                "Ambiguous profile control {}",
                c.label()
            );
        }
    }
    Ok(found)
}

pub(crate) fn review(l: &mut Link, slot: u8, requested: &BTreeMap<String, Value>) -> Result<Plan> {
    let spec = onboard::spec(l.pid).context("Unsupported profile route")?;
    ensure!((1..=spec.slots).contains(&slot), "Invalid profile slot");
    let mut settings = requested.clone();
    let controls = destinations(l, &mut settings)?;
    let mut plan = Plan {
        pid: l.pid,
        slot,
        entries: vec![],
        included: vec![],
        skipped: vec![],
    };
    let mut lights = BTreeMap::new();
    // Synapse's mouse storage modules save brightness independently of quick
    // effects. Live effect support doesn't prove that a firmware slot holds
    // that effect (Trinity 1.2, #17). Keep a projected effect together or
    // leave it local. An explicit per-zone selection still requires an exact
    // read, and a transport failure always stops review.
    let mut quick = Ok(Vec::new());
    for (key, &target) in &settings {
        if key.starts_with("effect-") && !requested.contains_key(key) {
            let Ok(entries) = &mut quick else { continue };
            let Some(&control @ Control::Effect { tx, zone, mask }) = controls.get(key) else {
                quick = Err(format!("{key} is unavailable"));
                continue;
            };
            control.validate_target(l.pid, target)?;
            let bytes = effect_report(l, tx, slot, zone)
                .with_context(|| format!("Cannot read {key} in slot {slot}"))?;
            ensure!(
                bytes.len() >= 6 && bytes.len() >= 6 + usize::from(bytes[5]) * 3,
                "Incomplete {key} response in slot {slot}"
            );
            match super::presets::decode(&bytes, mask, slot, zone) {
                Ok(before) if super::presets::supported_on(l.pid, mask, target, Some(before)) => {
                    entries.push(Entry {
                        control,
                        before,
                        target,
                    });
                }
                Ok(_) => quick = Err(format!("Zone {zone} does not support the saved effect")),
                Err(e) => quick = Err(e.to_string()),
            }
            continue;
        }
        let Some(&control) = controls.get(key) else {
            plan.skipped.push(key.clone());
            continue;
        };
        if let Some(zone) = control.brightness_zone()
            && let Some(previous) = lights.insert(zone, target)
        {
            ensure!(
                previous == target,
                "Conflicting brightness values for zone {zone}"
            );
            continue;
        }
        if let (Control::FastPolling { .. } | Control::ProfilePolling(_), Value::Polling(rate)) =
            (control, target)
            && (!super::polling::fits_link(l, rate)
                || !control.rates_for(l.pid).contains(&rate)
                    && super::polling::saved_rate(l.pid, rate))
        {
            plan.skipped
                .push(format!("{key} · {rate} Hz unavailable on this receiver"));
            continue;
        }
        control.validate_target(l.pid, target)?;
        let before = if let Control::Stages { tx, max } = control {
            // Validate the entire patch before any profile command is sent.
            let data = stages::fetch_slot(l, tx, slot)?;
            let current = stages::decode_slot(&data, max, slot)?;
            stages::encode_slot(l.pid, tx, max, slot, data, target)?;
            current
        } else {
            control
                .read_at(l, slot)
                .with_context(|| format!("Cannot read {key} in slot {slot}"))?
        };
        if let Control::Effect { mask, .. } = control
            && !super::presets::supported_on(l.pid, mask, target, Some(before))
        {
            plan.skipped.push(key.clone());
            continue;
        }
        plan.include(Entry {
            control,
            before,
            target,
        });
    }
    match quick {
        Ok(entries) => {
            for entry in entries {
                plan.include(entry);
            }
        }
        Err(reason) => plan
            .skipped
            .push(format!("Quick effect · slot {slot} · {reason}")),
    }
    if l.pid == 0x67
        && let Some(master) = lights.get(&0)
    {
        ensure!(
            lights.values().all(|level| level == master),
            "Choose either matching brightness or individual Trinity zone levels"
        );
    }
    // A master brightness command may replace all individual zone values.
    // Set it first and verify all of the requested zones at the end. The
    // same dependency applies to DPI stages and the selected DPI.
    plan.entries.sort_by_key(|e| match e.control {
        Control::Stages { .. } => 0,
        c if c.brightness_zone() == Some(0) => 0,
        _ => 1,
    });
    Ok(plan)
}

#[cfg(test)]
pub(crate) fn store(
    l: &mut Link,
    plan: &Plan,
    check: impl FnMut(&mut Link) -> Result<()>,
) -> Result<()> {
    store_managed(l, plan, None, check)
}

pub(super) fn store_managed(
    l: &mut Link,
    plan: &Plan,
    lighting: Option<&std::sync::Arc<std::sync::atomic::AtomicBool>>,
    mut check: impl FnMut(&mut Link) -> Result<()>,
) -> Result<()> {
    ensure!(
        plan.pid == l.pid,
        "Device changed. Review the profile again"
    );
    let slot = plan.slot;
    // Reject stale reviews before the first write, even if only the last
    // field changed. A transport failure never causes an automatic retry.
    check(l)?;
    for e in &plan.entries {
        ensure!(
            e.control.read_at(l, slot)? == e.before,
            "{} changed. Review the profile again",
            e.control.label()
        );
    }
    let mut stages_changed = false;
    let mut master_changed = false;
    for e in &plan.entries {
        let c = e.control;
        let dependent = (stages_changed && matches!(c, Control::Dpi { .. }))
            || (master_changed && c.brightness_zone().is_some_and(|z| z != 0));
        let current = if dependent {
            c.read_at(l, slot)?
        } else {
            e.before
        };
        if current == e.target {
            continue;
        }
        check(l)?;
        // Some settings perform fresh GETs inside write_at. Keep the
        // permission at the transport until every lighting SET is sent.
        let mut write = || c.write_at(l, slot, current, e.target);
        if let Some(flag) = lighting.filter(|_| c.device_lighting()) {
            super::scenes::with_management(flag, write)
        } else {
            write()
        }
        .with_context(|| format!("Could not store {} in slot {slot}", c.label()))?;
        l.confirm(|l| Ok(c.read_at(l, slot)? == e.target), c.label())?;
        stages_changed |= matches!(c, Control::Stages { .. });
        master_changed |= c.brightness_zone() == Some(0);
    }
    check(l)?;
    for e in &plan.entries {
        ensure!(
            e.control.read_at(l, slot)? == e.target,
            "{} was not retained in slot {slot}",
            e.control.label()
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Reply(&'static [u8], [u8; 90]);
    impl crate::link::Transport for Reply {
        fn send(&mut self, packet: &[u8; 90]) -> Result<()> {
            assert_eq!(&packet[5..8], &[80, 15, 0x82]);
            let mut reply = *packet;
            reply[0] = 2;
            reply[5] = self.0.len() as u8;
            reply[8..8 + self.0.len()].copy_from_slice(self.0);
            reply[88] = reply[2..88].iter().fold(0, |a, b| a ^ b);
            self.1 = reply;
            Ok(())
        }
        fn recv(&mut self) -> Result<[u8; 90]> {
            Ok(self.1)
        }
    }

    fn report(pid: u16, bytes: &'static [u8]) -> Result<Vec<u8>> {
        let mut link = Link {
            pid,
            io: Box::new(Reply(bytes, [0; 90])),
        };
        effect_report(&mut link, 0x1f, 0, 5)
    }

    #[test]
    fn basilisk_x_wheel_normalizes_only_the_observed_live_options() -> Result<()> {
        fn read(pid: u16, tx: u8, zone: u8, slot: u8, bytes: &'static [u8]) -> Result<Value> {
            let mut link = Link {
                pid,
                io: Box::new(Reply(bytes, [0; 90])),
            };
            Control::Effect {
                tx,
                zone,
                mask: 0x10b,
            }
            .read_at(&mut link, slot)
        }
        const CYCLING: &[u8] = &[0, 1, 3, 1, 40, 1, 20, 40, 60, 0, 0, 0];
        assert_eq!(read(0xb9, 0x1f, 1, 0, CYCLING)?, Value::Effect(3, [0; 3]));
        assert_eq!(
            read(0xb9, 0x1f, 1, 0, &[0, 1, 0, 1, 40, 1, 3, 2, 1, 0, 0, 0])?,
            Value::Effect(0, [0; 3])
        );
        for bytes in [
            &CYCLING[..11],
            &[0, 1, 1, 1, 40, 1, 1, 2, 3, 0, 0, 0],
            &[0, 1, 3, 1, 40, 2, 1, 2, 3, 0, 0, 0],
            &[1, 1, 3, 1, 40, 1, 1, 2, 3, 0, 0, 0],
        ] {
            assert!(read(0xb9, 0x1f, 1, 0, bytes).is_err());
        }
        for (pid, tx, slot, zone) in [
            (0xb9, 0x1f, 1, 1),
            (0xba, 0x1f, 0, 1),
            (0xaa, 0x1f, 0, 1),
            (0xb9, 0, 0, 1),
            (0xb9, 0x1f, 0, 4),
        ] {
            assert!(read(pid, tx, zone, slot, CYCLING).is_err());
        }
        Ok(())
    }

    #[test]
    fn basilisk_35k_master_read_is_scoped_to_usb_and_mouse_dock() {
        struct BrightnessReply {
            receiver: Option<(u16, bool)>,
            levels: [u8; 3],
            status: u8,
            response: [u8; 90],
        }
        impl crate::link::Transport for BrightnessReply {
            fn paired_receiver(&self) -> Option<(u16, bool)> {
                self.receiver
            }
            fn send(&mut self, packet: &[u8; 90]) -> Result<()> {
                assert_eq!(&packet[5..9], &[3, 15, 0x84, 1]);
                assert_eq!(packet[1], 0x1f);
                let mut reply = *packet;
                reply[0] = 2;
                match packet[9] {
                    0 => reply[0] = self.status,
                    zone => {
                        let i = [1, 4, 10].iter().position(|&id| id == zone).unwrap();
                        reply[10] = self.levels[i];
                    }
                }
                reply[88] = reply[2..88].iter().fold(0, |a, b| a ^ b);
                self.response = reply;
                Ok(())
            }
            fn recv(&mut self) -> Result<[u8; 90]> {
                Ok(self.response)
            }
        }
        let control = Control::Brightness {
            tx: 0x1f,
            extended: true,
            zone: 0,
        };
        let read = |pid, receiver, levels, status| {
            let mut link = Link {
                pid,
                io: Box::new(BrightnessReply {
                    receiver,
                    levels,
                    status,
                    response: [0; 90],
                }),
            };
            control.read_at(&mut link, 1)
        };
        for (pid, receiver) in [
            (0x00cc, None),
            (0x00cd, Some((0x00a4, false))),
            (0x00cd, Some((0x00a4, true))),
        ] {
            assert_eq!(
                read(pid, receiver, [84; 3], 3).unwrap(),
                Value::Brightness(84)
            );
            let mixed = read(pid, receiver, [84, 85, 84], 3).unwrap_err();
            assert_eq!(
                mixed
                    .downcast_ref::<BasiliskMixedStoredBrightness>()
                    .unwrap()
                    .0,
                [84, 85, 84]
            );
            assert!(read(pid, receiver, [84; 3], 5).is_err());
        }
        assert!(read(0x00cd, None, [84; 3], 3).is_err());
        assert!(read(0x00cd, Some((0x00a5, false)), [84; 3], 3).is_err());
    }

    #[test]
    fn trimmed_backlights_read_back_as_written() -> Result<()> {
        use crate::catalog::presets::{self, Palette, Preset};
        let (a, b) = ([0, 255, 0], [255; 3]);
        let starlight = |duration, palette| Value::Preset(Preset::Starlight { duration, palette });
        let wave = |direction| {
            Value::Preset(Preset::Wave {
                direction,
                rate: 33,
            })
        };
        // Every reply was captured from a Tartarus V2 after writing the value.
        let captured: [(&'static [u8], Value); 12] = [
            (&[0, 5, 0], Value::Effect(0, [0; 3])),
            (&[0, 5, 2, 0, 0, 1, 0, 255, 0], Value::Effect(2, a)),
            (
                &[0, 5, 2, 0, 0, 2, 0, 255, 0, 255, 255, 255],
                Value::Preset(Preset::Breathing(Palette::Pair(a, b))),
            ),
            (
                &[0, 5, 2, 0, 0, 0],
                Value::Preset(Preset::Breathing(Palette::Random)),
            ),
            (&[0, 5, 3], Value::Effect(3, [0; 3])),
            (&[0, 5, 4, 1, 33], wave(1)),
            (&[0, 5, 4, 2, 33], wave(2)),
            (
                &[0, 5, 5, 0, 2, 1, 0, 255, 0],
                Value::Preset(Preset::Reactive {
                    duration: 2,
                    color: a,
                }),
            ),
            (
                &[0, 5, 6, 0, 30, 1, 0, 255, 0],
                Value::Preset(Preset::Ripple(a)),
            ),
            (&[0, 5, 7, 0, 2, 0], starlight(2, Palette::Random)),
            (
                &[0, 5, 7, 0, 2, 1, 0, 255, 0],
                starlight(2, Palette::Single(a)),
            ),
            (
                &[0, 5, 7, 0, 1, 2, 0, 255, 0, 255, 255, 255],
                starlight(1, Palette::Pair(a, b)),
            ),
        ];
        for (bytes, value) in captured {
            for pid in [0x22a, 0x22b] {
                let decoded = presets::decode(&report(pid, bytes)?, 0x1ff, 0, 5)?;
                assert_eq!(decoded, value, "{pid:04X} {bytes:02X?}");
            }
        }
        // The reply after selecting live frames, also captured on both 022A and 022B.
        for pid in [0x22a, 0x22b] {
            assert_eq!(
                presets::decode(&report(pid, &[0, 5, 8])?, 0x1ff, 0, 5)?,
                Value::Effect(8, [0; 3])
            );
            assert_eq!(report(pid, &[0, 5, 1])?, [0, 5, 1]);
        }
        // Other keyboards and keypads stay untouched.
        assert_eq!(report(0x244, &[0, 5, 3])?, [0, 5, 3]);
        Ok(())
    }

    #[test]
    fn lancehead_te_stored_effects_normalize_only_observed_slots_and_zones() -> Result<()> {
        fn read(pid: u16, tx: u8, zone: u8, slot: u8, bytes: &'static [u8]) -> Result<Value> {
            let mut link = Link {
                pid,
                io: Box::new(Reply(bytes, [0; 90])),
            };
            Control::Effect {
                tx,
                zone,
                mask: 0x13f,
            }
            .read_at(&mut link, slot)
        }
        let fresh: &[u8] = &[0, 1, 3, 0, 0, 1, 0, 255, 0, 0, 255, 0];
        let red: &[u8] = &[0, 1, 1, 0, 0, 1, 255, 0, 0, 0, 0, 0];
        let valid: [(_, _, &'static [u8], _); 4] = [
            (1, 4, fresh, Value::Effect(3, [0; 3])),
            (1, 0, fresh, Value::Effect(3, [0; 3])),
            (1, 4, red, Value::Effect(1, [255, 0, 0])),
            (
                16,
                4,
                &[0, 16, 4, 1, 33, 0, 0, 0, 0, 0, 0, 0],
                Value::Preset(super::super::presets::Preset::Wave {
                    direction: 1,
                    rate: 33,
                }),
            ),
        ];
        for (zone, slot, bytes, expected) in valid {
            assert_eq!(read(0x60, 0x1f, zone, slot, bytes)?, expected);
        }
        let invalid: [(u16, u8, u8, u8, &'static [u8]); 10] = [
            (0x60, 0x1f, 1, 2, &[0, 1, 8, 1, 9, 0, 0, 0, 0, 0, 0, 0]),
            (0x60, 0x1f, 1, 2, &[0, 1, 8, 0, 0, 0, 0, 0, 0, 0, 0, 0]),
            (0x60, 0x1f, 1, 2, &[3, 1, 1, 0, 0, 1, 255, 0, 0, 0, 0, 0]),
            (0x60, 0x1f, 4, 2, red),
            (0x60, 0x3f, 1, 2, red),
            (0x60, 0x1f, 1, 0, &[0, 1, 3, 1, 0, 1, 0, 255, 0, 0, 0, 0]),
            (0x60, 0x1f, 1, 6, red),
            (0x60, 0x1f, 5, 1, &[0, 5, 3, 0, 0, 0, 0, 0, 0, 0, 0, 0]),
            (0x60, 0x1f, 1, 2, &red[..9]),
            (0x59, 0x1f, 1, 2, red),
        ];
        for (pid, tx, zone, slot, bytes) in invalid {
            assert!(read(pid, tx, zone, slot, bytes).is_err());
        }
        Ok(())
    }

    #[test]
    fn trimmed_backlight_does_not_repair_wrong_routes_or_incomplete_palettes() -> Result<()> {
        use crate::catalog::presets;
        for pid in [0x0244, 0x02eb, 0x0298] {
            assert_eq!(report(pid, &[0, 5, 8])?, [0, 5, 8]);
        }
        for pid in [0x022a, 0x022b] {
            for (tx, reply) in [
                (0x3f, &[0, 5, 3]),
                (0x1f, &[1, 5, 3]),
                (0x1f, &[0, 4, 3]),
                (0x9f, &[0, 5, 8]),
                (0x1f, &[1, 5, 8]),
                (0x1f, &[0, 4, 8]),
            ] {
                let mut link = Link {
                    pid,
                    io: Box::new(Reply(reply, [0; 90])),
                };
                assert_eq!(effect_report(&mut link, tx, reply[0], reply[1])?, *reply);
            }
            assert!(presets::decode(&report(pid, &[0, 5, 8])?, 0xff, 0, 5).is_err());
            assert!(report(pid, &[0, 5, 8, 0, 1, 0]).is_err());
            for reply in [
                &[0, 5, 8, 0][..],
                &[0, 5, 8, 0, 0],
                &[0, 5, 2, 0, 0, 2, 1, 2, 3][..],
                &[0, 5, 7, 0, 1, 1, 0, 1],
                &[0, 5, 7, 0, 1, 3, 1, 2, 3],
                &[0, 5, 4, 1],
            ] {
                let bytes = report(pid, reply)?;
                assert_eq!(bytes, reply);
                assert!(presets::decode(&bytes, 0x1ff, 0, 5).is_err());
            }
        }
        Ok(())
    }

    fn lighting(group: &str, label: &str) -> String {
        preference_key("Lighting", group, label)
    }

    #[test]
    fn projection_never_synthesizes_defaults_or_unrepresentable_effects() {
        let product = &PRODUCTS[&0xa7];
        let mut profiles = Profiles::default();
        let project_selected = |p: &Profiles| project(product, p, BTreeMap::new());
        assert!(project_selected(&profiles).is_empty());
        profiles.preferences.insert(
            profiles.selected.clone(),
            BTreeMap::from([
                (lighting("Brightness", "Enabled"), Preference::Toggle(true)),
                (
                    lighting("Brightness", "Brightness"),
                    Preference::Number(101),
                ),
                (
                    lighting("Effects", "Quick Effect"),
                    Preference::Choice("Breathing".into()),
                ),
            ]),
        );
        assert!(project_selected(&profiles).is_empty());
        let prefs = profiles.preferences.get_mut(&profiles.selected).unwrap();
        prefs.insert(lighting("Effects", "Color"), Preference::Color([1, 2, 3]));
        prefs.insert(
            lighting("Effects", "Second Color"),
            Preference::Color([4, 5, 6]),
        );
        assert_eq!(
            project_selected(&profiles)[ALL_EFFECTS],
            Value::Preset(crate::catalog::presets::Preset::Breathing(
                crate::catalog::presets::Palette::Pair([1, 2, 3], [4, 5, 6])
            ))
        );
    }

    #[test]
    fn unified_lighting_respects_saved_zone_overrides_and_device_features() {
        let mut profiles = Profiles::default();
        let prefs = BTreeMap::from([
            (lighting("Brightness", "Brightness"), Preference::Number(10)),
            (
                lighting("Effects", "Quick Effect"),
                Preference::Choice("Static".into()),
            ),
            (lighting("Effects", "Color"), Preference::Color([1, 2, 3])),
        ]);
        profiles
            .preferences
            .insert(profiles.selected.clone(), prefs);
        let edits = BTreeMap::from([
            ("Logo brightness".into(), Value::Brightness(42)),
            ("effect-5".into(), Value::Effect(3, [0; 3])),
        ]);
        let selected = project(&PRODUCTS[&0xa7], &profiles, edits.clone());
        assert_eq!(selected[ALL_LEVELS], Value::Brightness(26));
        assert_eq!(selected[ALL_EFFECTS], Value::Effect(1, [1, 2, 3]));
        assert!(edits.iter().all(|(key, value)| selected[key] == *value));
        let prefs = profiles.preferences.get_mut(&profiles.selected).unwrap();
        prefs.insert(lighting("Brightness", "Enabled"), Preference::Toggle(false));
        let disabled = project(&PRODUCTS[&0xa7], &profiles, BTreeMap::new());
        assert_eq!(disabled[ALL_LEVELS], Value::Brightness(0));
        assert!(project(&PRODUCTS[&0xa5], &profiles, BTreeMap::new()).is_empty());
    }

    #[test]
    fn lighting_in_a_mixed_onboard_plan_requires_permission() {
        let mut plan = Plan {
            pid: 0xa7,
            slot: 1,
            entries: vec![Entry {
                control: Control::Dpi { tx: 31, max: 30000 },
                before: Value::Dpi(800, 800),
                target: Value::Dpi(1600, 1600),
            }],
            included: vec![],
            skipped: vec![],
        };
        assert!(!plan.has_lighting());
        plan.entries.push(Entry {
            control: Control::Brightness {
                tx: 31,
                extended: true,
                zone: 5,
            },
            before: Value::Brightness(10),
            target: Value::Brightness(50),
        });
        assert!(plan.has_lighting());
    }

    #[test]
    fn basilisk_35k_rejected_master_read_needs_three_matching_levels_on_the_same_usb_slot() {
        struct Levels {
            paired: bool,
            reply: [u8; 90],
            // Each step accepts only this exact zone, then returns its
            // status and brightness. No other requests or writes are valid.
            expected: std::collections::VecDeque<(u8, u8, u8)>,
        }
        impl crate::link::Transport for Levels {
            fn paired_receiver(&self) -> Option<(u16, bool)> {
                self.paired.then_some((crate::pairing::DOCK_PRO, false))
            }
            fn send(&mut self, packet: &[u8; 90]) -> Result<()> {
                let (zone, status, level) = self.expected.pop_front().expect("unexpected request");
                assert_eq!(packet[1], 0x1f);
                assert_eq!(packet[5..10], [3, 15, 0x84, 2, zone]);
                self.reply = *packet;
                self.reply[0] = status;
                self.reply[10] = level;
                self.reply[88] = self.reply[2..88].iter().fold(0, |a, b| a ^ b);
                Ok(())
            }
            fn recv(&mut self) -> Result<[u8; 90]> {
                Ok(self.reply)
            }
        }
        let read = |pid, paired, steps: &[(u8, u8, u8)]| {
            let mut link = Link {
                pid,
                io: Box::new(Levels {
                    paired,
                    reply: [0; 90],
                    expected: steps.iter().copied().collect(),
                }),
            };
            Control::Brightness {
                tx: 0x1f,
                extended: true,
                zone: 0,
            }
            .read_at(&mut link, 2)
        };
        assert_eq!(
            read(0xcc, false, &[(0, 2, 93)]).unwrap(),
            Value::Brightness(93)
        );
        for value in [0, 77, 255] {
            let mut steps = [(0, 3, 0), (1, 2, value), (4, 2, value), (10, 2, value)];
            assert_eq!(read(0xcc, false, &steps).unwrap(), Value::Brightness(value));
            steps[3].2 ^= 1;
            assert!(
                read(0xcc, false, &steps)
                    .unwrap_err()
                    .to_string()
                    .contains("differ")
            );
            steps[3].1 = 3;
            assert!(read(0xcc, false, &steps).is_err());
        }
        for (pid, paired, status) in [
            (0xcc, false, 5),
            (0xcc, true, 3),
            (0xcd, false, 3),
            (0xaa, false, 3),
            (0xd6, false, 3),
        ] {
            assert!(read(pid, paired, &[(0, status, 0)]).is_err());
        }
    }

    #[test]
    fn every_onboard_route_accepts_empty_settings_without_io() {
        struct NoIo;
        impl crate::link::Transport for NoIo {
            fn send(&mut self, _: &[u8; 90]) -> Result<()> {
                panic!("Unexpected transfer")
            }
            fn recv(&mut self) -> Result<[u8; 90]> {
                panic!("Unexpected transfer")
            }
        }
        for &pid in PRODUCTS.keys().filter(|&&pid| onboard::spec(pid).is_some()) {
            let mut l = Link {
                pid,
                io: Box::new(NoIo),
            };
            let plan =
                review(&mut l, 1, &BTreeMap::new()).unwrap_or_else(|e| panic!("{pid:04X}: {e:#}"));
            assert_eq!(plan.len(), 0);
        }
    }
}
