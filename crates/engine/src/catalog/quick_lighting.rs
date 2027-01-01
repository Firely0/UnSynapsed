//! Quick edits target live decorative zones, or the keyboard's own
//! brightness control when the only zone is its backlight.
//! Saving a static color to a slot needs its own review and
//! confirmation. A temporary keyboard frame is never saved or replayed.
//! A linked 2023 Blade 16 can also include its separately verified lid zone.
use super::onboard_settings::{ColorRead, read_static_color};
use super::{
    Change, Control, Link, PRODUCTS, Session, Value, WriteEvidence, effect_control, onboard,
    presets, regions, scenes, system::static_frame, units,
};
use crate::link::{EditWrite, track_edit};
use anyhow::{Context, Result, bail, ensure};

pub mod matrix;
#[cfg(test)]
mod recovery;

/// A different value was observed before an edit. Recovery also needs
/// independent proof that no earlier zone in the plan was written.
#[derive(Debug)]
pub struct StaleLighting;
impl std::fmt::Display for StaleLighting {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Lighting changed since the last read")
    }
}
impl std::error::Error for StaleLighting {}

/// 00CD through Mouse Dock Pro: 0F/02 `[00,00,04,01,28,00]`
/// acknowledged; all three 0F/82 reports independently echoed Wave.
/// The per-region 0F/81 catalogue remains 012F. OpenRazer documents
/// selector zero, transaction 1F and Wave on the direct USB/own-receiver
/// routes of these Basilisk variants (razermouse_driver.c blob
/// 1e3586b3f71e7fae84a2d4c5d581484564542647, matrix_effect_wave).
/// Use volatile storage only, as in the capture, and require exact live
/// region discovery and individual readback. Other paired routes are not proven.
pub fn global_wave_route(pid: u16, receiver: Option<u16>) -> bool {
    matches!(
        (pid, receiver),
        (
            0x0099 | 0x00aa | 0x00ab | 0x00cb | 0x00cc | 0x00cd | 0x00d6 | 0x00d7,
            None
        ) | (0x00cd, Some(0x00a4))
    )
}

pub(super) fn global_wave_readback(l: &Link, tx: u8, zone: u8, mask: u16) -> bool {
    global_wave_route(l.pid, l.io.paired_receiver().map(|r| r.0))
        && tx == 0x1f
        && matches!(zone, 1 | 4 | 10)
        && mask == 0x12f
}

pub fn global_wave_available(pid: u16, receiver: Option<u16>, actual: &[(Control, Value)]) -> bool {
    if !global_wave_route(pid, receiver) {
        return false;
    }
    Zone::read(pid, actual).is_ok_and(|zones| {
        zones.len() == 3
            && zones.iter().all(|z| {
                z.tx == 0x1f
                    && matches!(z.id, 1 | 4 | 10)
                    && matches!(z.effect, Some((Control::Effect { mask: 0x12f, .. }, v))
                    if presets::supported(0x12f, v) || presets::supported(1 << 4, v))
            })
    })
}

pub(super) fn global_wave_set(
    l: &mut Link,
    value: Value,
    expected: &[(Control, Value)],
    guard: impl FnOnce(&mut Link) -> Result<()>,
) -> Result<()> {
    ensure!(
        global_wave_route(l.pid, l.io.paired_receiver().map(|r| r.0))
            && presets::supported(1 << 4, value),
        "Unverified global Wave route"
    );
    let raw = l.request(0x1f, 15, 0x80, 80, &[])?;
    let records = super::region_records(&raw)?;
    ensure!(
        records.len() == 15
            && [1, 4, 10]
                .iter()
                .all(|&zone| records.chunks_exact(5).any(|r| r[0] == zone && r[2] == 3)),
        "Global Wave regions changed"
    );
    ensure!(expected.len() == 3, "Read all live effects first");
    for zone in [1, 4, 10] {
        let control = Control::Effect {
            tx: 0x1f,
            zone,
            mask: 0x12f,
        };
        ensure!(
            effect_control(l, 0x1f, zone)? == control,
            "Global Wave capabilities changed"
        );
        let mut values = expected.iter().filter(|(c, _)| *c == control);
        let (_, old) = values.next().context("Read all live effects first")?;
        ensure!(
            values.next().is_none() && control.read_at(l, 0)? == *old,
            StaleLighting
        );
    }
    let data = presets::data(0, 0, value)?;
    guard(l)?;
    let mut possible = false;
    let ack = l.set_tracked(0x1f, (15, 2), &data, || possible = true);
    // A matching GET can settle a lost acknowledgement, but it cannot
    // turn another controller's Wave into a successful SET of our own.
    if !possible {
        return ack;
    }
    for zone in [1, 4, 10] {
        let c = effect_control(l, 0x1f, zone)?;
        if c.read_at(l, 0)? != value {
            ack?;
            bail!("Global Wave was not confirmed on every zone");
        }
    }
    Ok(())
}

enum WriteOnly {
    Static(static_frame::Frame),
    Standard(matrix::Command),
    Picture(Box<matrix::still::Still>),
}

// Synapse marks these mice isNonChromaDevice. They still implement
// 0F/02 on the fixed logo (and on the wheel on the original editions).
// Keep the catalog's explicit LED list and the edition's reported color.
// Neither the RGB zone discovery path nor the Studio frame protocol applies.
pub fn monochrome(pid: u16) -> bool {
    matches!(pid, 0x6e | 0x71 | 0x98)
}

pub(super) fn fixed_effect(pid: u16, c: Control) -> Option<Control> {
    if monochrome(pid)
        && let Control::Brightness {
            tx: 0x3f,
            extended: true,
            zone,
        } = c
        && (zone == 4 || (zone == 1 && pid != 0x98))
    {
        Some(Control::Effect {
            tx: 0x3f,
            zone,
            mask: 0b110,
        })
    } else {
        None
    }
}

/// A keyboard can report a live Chroma level for its whole backlight
/// yet ignore changes to selector zero (BlackWidow Elite, 0228). Use
/// the catalog's existing 0F/84 + 0F/04 backlight route, which knows
/// the connection's transaction ID and the active profile. Do not infer
/// an all-regions write, or reinterpret live scene and idle commands.
pub fn single_backlight(pid: u16, controls: impl IntoIterator<Item = Control>) -> Option<Control> {
    let p = PRODUCTS.get(&pid)?;
    if p.family != "Keyboard" {
        return None;
    }
    let mut zones = controls
        .into_iter()
        .filter(|c| matches!(c, Control::Zone { .. }));
    let Control::Zone { tx, zone: 5 } = zones.next()? else {
        return None;
    };
    if zones.next().is_some() || !p.controls.contains(&Control::Chroma(tx)) {
        return None;
    }
    p.controls.iter().copied().find(|c| {
        matches!(
            c,
            Control::Brightness {
                extended: true,
                zone: 5,
                ..
            }
        )
    })
}

impl Control {
    pub(super) fn lighting_channel(self) -> bool {
        matches!(
            self,
            Self::Zone { .. } | Self::Effect { .. } | Self::Brightness { .. }
        )
    }

    pub fn keyboard_backlight(self, pid: u16) -> bool {
        matches!(
            self,
            Self::Brightness {
                extended: true,
                zone: 5,
                ..
            }
        ) && PRODUCTS
            .get(&pid)
            .is_some_and(|p| p.family == "Keyboard" && p.controls.contains(&self))
    }

    /// A profile backlight SET can take effect before the keyboard can
    /// answer either GET (active slot or level). Only retry the reads on
    /// this handle. Any observed bank switch or competing edit is final.
    pub(super) fn backlight_after_write(self, l: &mut Link, slot: u8, old: Value) -> Result<Value> {
        let pid = l.pid;
        let mut delays = [15, 100, 320, 700].into_iter();
        let mut read = || -> Result<Option<Value>> {
            if self.edit_slot(l)? != slot {
                return Ok(None);
            }
            let value = self.read_at(l, slot)?;
            Ok((self.edit_slot(l)? == slot).then_some(value))
        };
        loop {
            super::scenes::require_management()?;
            let result = read();
            let retry = match &result {
                Ok(value) => *value == Some(old),
                Err(e) => e
                    .downcast_ref::<crate::link::DeviceStatus>()
                    .is_none_or(|s| s.code_for(pid) == Some(4)),
            };
            let Some(delay) = delays.next().filter(|_| retry) else {
                return result?.context("The active profile changed. Read controls again.");
            };
            if !crate::TEST_SUPPORT {
                std::thread::sleep(std::time::Duration::from_millis(delay));
            }
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Zone {
    pub tx: u8,
    pub id: u8,
    pub level: u8,
    pub effect: Option<(Control, Value)>,
}
impl Zone {
    pub fn control(self) -> Control {
        Control::Zone {
            tx: self.tx,
            zone: self.id,
        }
    }
    /// Blades expose the lid independently in System Lighting. If that
    /// zone's Chroma effect is unreadable, the normal individual keyboard
    /// editor can still use its own mask. Never drop a zone from a linked plan.
    pub fn separate_keyboard_effect(pid: u16, actual: &[(Control, Value)]) -> Option<Control> {
        if !super::system::dual_power(pid) || !super::system::has_logo(pid) {
            return None;
        }
        let zones = Self::read(pid, actual).ok()?;
        if zones.len() != 2
            || !zones.iter().all(|z| z.tx == 0x1f)
            || !zones.iter().any(|z| z.id == 4 && z.effect.is_none())
            || actual
                .iter()
                .filter(|(c, _)| matches!(c, Control::Effect { .. }))
                .count()
                != 1
        {
            return None;
        }
        let (c @ Control::Effect { mask, .. }, value) = zones.iter().find(|z| z.id == 5)?.effect?
        else {
            return None;
        };
        (mask & !(1 << 8) != 0
            && (presets::supported(mask, value)
                || (value == Value::Effect(8, [0; 3]) && mask & (1 << 8) != 0)))
            .then_some(c)
    }
    /// Use the same reading for the slider, the review and the write.
    /// A failed backlight read must not silently switch destinations.
    pub fn levels(
        pid: u16,
        actual: &[(Control, Value)],
        zones: &[Self],
    ) -> Result<Vec<(Control, u8)>> {
        if let Some(control) = single_backlight(pid, zones.iter().copied().map(Self::control)) {
            let mut rows = actual.iter().filter(|(c, _)| *c == control);
            let Some(&(_, Value::Brightness(level))) = rows.next() else {
                bail!("Read the live brightness levels first")
            };
            ensure!(rows.next().is_none(), "Ambiguous lighting zone");
            return Ok(vec![(control, level)]);
        }
        Ok(zones.iter().map(|z| (z.control(), z.level)).collect())
    }
    pub fn read(pid: u16, actual: &[(Control, Value)]) -> Result<Vec<Self>> {
        ensure!(
            scenes::candidate(pid),
            "No live lighting endpoint on this connection"
        );
        let mut zones = Vec::new();
        for &(c, v) in actual {
            let Control::Zone { tx, zone } = c else {
                continue;
            };
            let Value::Brightness(level) = v else {
                bail!("Invalid lighting region")
            };
            ensure!(
                PRODUCTS[&pid].controls.contains(&Control::Chroma(tx)),
                "Unknown lighting interface"
            );
            ensure!(
                !zones.iter().any(|z: &Self| z.id == zone),
                "Ambiguous lighting zone"
            );
            let mut effects = actual.iter().copied().filter(|(c, _)| {
                matches!(
                    c,
                    Control::Effect { tx: t, zone: z, .. } if *t == tx && *z == zone
                )
            });
            let effect = effects.next();
            ensure!(effects.next().is_none(), "Duplicate effect response");
            zones.push(Self {
                tx,
                id: zone,
                level,
                effect,
            });
        }
        ensure!(!zones.is_empty(), "Read the live brightness levels first");
        if PRODUCTS[&pid].model == 0xa7 {
            ensure!(
                [4, 5]
                    .into_iter()
                    .all(|id| zones.iter().any(|z| z.id == id)),
                "Read both logo and backlight levels first."
            );
        }
        Ok(zones)
    }
}
/// A request to inspect a slot. An onboard brightness capability only
/// permits the probe. It does not by itself establish write support.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StaticColor {
    pub pid: u16,
    pub slot: crate::model::Slot,
    pub profile: String,
    pub color: [u8; 3],
}
impl StaticColor {
    pub fn capacity(pid: u16) -> Option<u8> {
        // The 02EA definition establishes only volatile Chroma frames.
        // Its profile brightness feature does not establish stored colors.
        if pid == 0x02ea {
            return None;
        }
        let spec = onboard::spec(pid)?;
        (matches!(spec.protocol, "rz25" | "oled")
            && spec.feature("brightness")
            && scenes::candidate(pid))
        .then_some(spec.slots)
    }
    pub fn accepts_live(color: [u8; 3], live: Value) -> bool {
        live == Value::Effect(1, color)
            || matches!(
                live,
                Value::Effect(3, _) | Value::Preset(presets::Preset::Spectrum(_))
            )
    }
}

struct Stored {
    request: StaticColor,
    unit: Option<units::Unit>,
    mode: onboard::LightingMode,
    live: Value,
    echo: Option<(Control, Vec<u8>)>,
    approved: bool,
}

pub struct Plan {
    edits: Vec<Change>,
    write_only: Option<WriteOnly>,
    stored: Option<Box<Stored>>,
    pub pid: u16,
    zones: Vec<Control>,
    global_wave: bool,
    shared_argb: Option<(super::strips::Ports, u16, Value)>,
}
/// Independent fixed LED channels already registered on this exact
/// connection. Global and docked brightness have different scopes and must
/// not be combined with per-zone values. Ambiguous profile keys are rejected.
pub fn fixed_brightness_controls(pid: u16) -> Vec<Control> {
    let Some(p) = PRODUCTS.get(&pid) else {
        return Vec::new();
    };
    let controls: Vec<_> = p
        .controls
        .iter()
        .copied()
        .filter(|c| matches!(c, Control::Brightness { .. }))
        .collect();
    if controls.len() < 2
        || controls.iter().any(|c| {
            matches!(c, Control::Brightness { zone: 0 | 15, .. })
                || c.label() == "Brightness"
                || controls
                    .iter()
                    .filter(|other| other.label() == c.label())
                    .count()
                    != 1
        })
    {
        return Vec::new();
    }
    controls
}

impl Plan {
    /// Batch existing catalog controls, never invent a global USB selector.
    /// The ordinary session preflight, readback and rollback still apply.
    pub fn fixed_brightness(pid: u16, actual: &[(Control, Value)], raw: u8) -> Result<Self> {
        let controls = fixed_brightness_controls(pid);
        ensure!(
            !controls.is_empty() && super::strips::spec(pid).is_none(),
            "No live lighting endpoint on this connection"
        );
        let mut edits = Vec::new();
        for control in controls {
            let mut rows = actual.iter().filter(|(c, _)| *c == control);
            let Some(&(_, previous @ Value::Brightness(_))) = rows.next() else {
                bail!("Read the live brightness levels first");
            };
            ensure!(rows.next().is_none(), "Ambiguous lighting zone");
            edits.push(Change {
                pid,
                control,
                previous,
                next: Value::Brightness(raw),
            });
        }
        ensure!(
            edits.iter().any(|c| c.previous != c.next),
            "All live zones already match"
        );
        Ok(Self {
            pid,
            edits,
            zones: Vec::new(),
            global_wave: false,
            shared_argb: None,
            stored: None,
            write_only: None,
        })
    }

    pub fn fixed_brightness_only(&self) -> bool {
        if !self.zones.is_empty()
            || self.edits.is_empty()
            || super::strips::spec(self.pid).is_some()
        {
            return false;
        }
        let controls = fixed_brightness_controls(self.pid);
        controls.len() == self.edits.len()
            && controls.iter().zip(&self.edits).all(|(control, edit)| {
                *control == edit.control
                    && edit.pid == self.pid
                    && matches!(edit.next, Value::Brightness(_))
            })
    }
    pub(super) fn argb_native(ports: super::strips::Ports, mask: u16, effect: Value) -> Self {
        Self {
            pid: super::strips::USB,
            edits: Vec::new(),
            write_only: None,
            stored: None,
            zones: Vec::new(),
            global_wave: false,
            shared_argb: Some((ports, mask, effect)),
        }
    }

    pub fn shared_argb_native(&self) -> bool {
        self.shared_argb.is_some()
    }

    /// Direct zone and keyboard edits can resume in their original scope.
    /// A reviewed static color and a streamed frame have different lifetimes.
    pub fn live_edits(&self) -> &[Change] {
        if self.stored.is_none() && self.write_only.is_none() && !self.global_wave {
            &self.edits
        } else {
            &[]
        }
    }

    /// Readback feedback may compare every member of a global command,
    /// but reconnect must never replay it as independent zone writes.
    pub fn observed_edits(&self) -> &[Change] {
        if self.global_wave {
            &self.edits
        } else {
            self.live_edits()
        }
    }

    pub fn fixed(pid: u16, actual: &[(Control, Value)], name: &str) -> Result<Self> {
        let id = match name {
            "Static" => 1,
            "Breathing" => 2,
            _ => bail!("No supported quick effects"),
        };
        ensure!(monochrome(pid), "No supported quick effects");
        let mut edits = Vec::new();
        for control in PRODUCTS[&pid]
            .controls
            .iter()
            .filter_map(|&c| fixed_effect(pid, c))
        {
            let mut rows = actual.iter().filter(|(c, _)| *c == control);
            let Some(&(_, previous @ Value::Effect(1 | 2, color))) = rows.next() else {
                bail!("Unknown previous lighting effect")
            };
            ensure!(rows.next().is_none(), "Duplicate effect response");
            edits.push(Change {
                pid,
                control,
                previous,
                next: Value::Effect(id, color),
            });
        }
        ensure!(!edits.is_empty(), "No supported quick effects");
        Ok(Self {
            pid,
            edits,
            zones: vec![],
            global_wave: false,
            shared_argb: None,
            stored: None,
            write_only: None,
        })
    }

    fn temporary(pid: u16, action: WriteOnly) -> Self {
        Self {
            pid,
            edits: Vec::new(),
            zones: Vec::new(),
            global_wave: false,
            shared_argb: None,
            stored: None,
            write_only: Some(action),
        }
    }

    /// A one-shot keyboard gesture. Even when the regular controls are
    /// linked, this button never changes the lid or a profile.
    pub fn edition_orange(
        pid: u16,
        actual: &[(Control, Value)],
        panel: &scenes::Panel,
    ) -> Option<Self> {
        if pid != panel.pid || !panel.edition_orange() {
            return None;
        }
        let frame = static_frame::Frame::orange(pid, actual)?;
        Some(Self::temporary(pid, WriteOnly::Static(frame)))
    }

    /// Review the keyboard zone alone. Even when the lid was read with
    /// the keyboard, an unlinked gesture never grants access to the lid.
    pub fn keyboard_color(change: Change, actual: &[(Control, Value)]) -> Result<Self> {
        let Change {
            pid,
            control,
            previous,
            next,
        } = change;
        let Value::Effect(1, color) = next else {
            bail!("Unknown lighting zone");
        };
        ensure!(
            static_frame::keyboard_static(pid, control, next)
                && actual.contains(&(control, previous)),
            "Keyboard lighting changed. Read controls again."
        );
        let frame = static_frame::Frame::prepare(pid, actual, color)?;
        Ok(Self::temporary(pid, WriteOnly::Static(frame)))
    }

    pub fn build(
        pid: u16,
        actual: &[(Control, Value)],
        level: Option<u8>,
        effect: Option<Value>,
    ) -> Result<Self> {
        Self::build_with_receiver(pid, None, actual, level, effect)
    }

    pub fn build_with_receiver(
        pid: u16,
        receiver: Option<u16>,
        actual: &[(Control, Value)],
        level: Option<u8>,
        effect: Option<Value>,
    ) -> Result<Self> {
        let global = global_wave_available(pid, receiver, actual);
        let global_wave = global
            && effect.is_some_and(|v| presets::supported(1 << 4, v))
            && Zone::read(pid, actual)?.iter().any(|z| {
                matches!(z.effect,
                Some((Control::Effect { mask, .. }, _)) if mask & (1 << 4) == 0)
            });
        ensure!(
            !global_wave || level.is_none(),
            "Set brightness separately."
        );
        let write_only = match effect {
            Some(Value::Effect(1, color)) if static_frame::supported(pid) => Some(
                WriteOnly::Static(static_frame::Frame::prepare(pid, actual, color)?),
            ),
            Some(v) if matrix::mask(pid, actual).is_some() => Some(WriteOnly::Standard(
                matrix::Command::prepare(pid, actual, v)?,
            )),
            _ => None,
        };
        let linked_lid = pid == static_frame::PID_2023
            && matches!(write_only, Some(WriteOnly::Static(_)))
            && actual.iter().any(|(c, _)| {
                matches!(
                    c,
                    Control::Zone { zone: 4, .. } | Control::Effect { zone: 4, .. }
                )
            });
        if write_only.is_some() {
            ensure!(level.is_none(), "Set brightness separately.");
        }
        if !linked_lid && let Some(action) = write_only {
            return Ok(Self::temporary(pid, action));
        }
        let zones = Zone::read(pid, actual)?;
        if linked_lid {
            ensure!(
                zones.len() == 2 && zones.iter().all(|z| z.tx == 31 && matches!(z.id, 4 | 5)),
                "Read both logo and backlight levels first."
            );
        }
        let mut edits = Vec::new();
        if let Some(next) = effect {
            for zone in &zones {
                if linked_lid && zone.id == 5 {
                    // The matrix command handles only this zone.
                    continue;
                }
                let (control, previous) = zone.effect.with_context(|| {
                    format!("Read the current effect for zone {} first", zone.id)
                })?;
                let Control::Effect { mask, .. } = control else {
                    bail!("Unknown lighting zone")
                };
                ensure!(
                    global_wave || presets::supported_on(pid, mask, next, Some(previous)),
                    "{} does not support this preset. Choose an individual zone or another effect.",
                    control.label()
                );
                ensure!(
                    matches!(previous, Value::Effect(8, _))
                        || presets::supported(mask, previous)
                        || (global && presets::supported(1 << 4, previous)),
                    "Unknown previous lighting effect"
                );
                edits.push(Change {
                    pid,
                    control,
                    previous,
                    next,
                });
            }
        }
        // The previous global mode can only be restored as a whole-device
        // command. Reject a mixed or externally owned starting state.
        if global && edits.iter().any(|c| presets::supported(1 << 4, c.previous)) {
            ensure!(
                edits.iter().all(|c| c.previous == edits[0].previous),
                "Previous global Wave is not uniform"
            );
            ensure!(level.is_none(), "Set brightness separately.");
        }
        if let Some(raw) = level {
            for (control, previous) in Zone::levels(pid, actual, &zones)? {
                edits.push(Change {
                    pid,
                    control,
                    previous: Value::Brightness(previous),
                    next: Value::Brightness(raw),
                });
            }
        }
        ensure!(
            linked_lid || edits.iter().any(|c| c.previous != c.next),
            "All live zones already match"
        );
        Ok(Self {
            pid,
            edits,
            write_only,
            stored: None,
            zones: zones.into_iter().map(Zone::control).collect(),
            global_wave,
            shared_argb: None,
        })
    }
    pub fn storage(&self) -> Option<&StaticColor> {
        self.stored.as_ref().map(|s| &s.request)
    }
    /// Only a positive response to the slot confirmation may call this.
    pub fn approve_storage(&mut self) {
        if let Some(stored) = &mut self.stored {
            stored.approved = true;
        }
    }
    /// Only the explicit approval of this particular confirmation counts.
    pub fn approve_review(&mut self) {
        self.approve_storage();
        if let Some(WriteOnly::Picture(picture)) = &mut self.write_only {
            picture.approved = true;
        }
    }

    pub fn picture(&self) -> Option<&matrix::still::Still> {
        match self.write_only.as_ref()? {
            WriteOnly::Picture(picture) => Some(picture),
            _ => None,
        }
    }
    fn guard(&self, l: &mut Link, baseline: Option<u8>) -> Result<()> {
        if let Some(stored) = &self.stored {
            let slot = &stored.request.slot;
            ensure!(
                l.pid == stored.request.pid && stored.unit == units::selected(),
                "The lighting device changed. Review the color again."
            );
            ensure!(
                baseline
                    == (StaticColor::capacity(l.pid).is_some_and(|n| n > 1)).then_some(slot.id),
                "The active slot changed. Read controls again."
            );
            let (current, mode) = onboard::lighting_key(l, slot.id)?;
            ensure!(
                current == *slot && mode == stored.mode,
                "The active slot or device mode changed. Review the color again."
            );
        } else {
            onboard::guard(l, baseline)?;
        }
        Ok(())
    }
    fn read(&self, l: &mut Link, control: Control, baseline: Option<u8>) -> Result<Value> {
        if let Some(request) = self.storage() {
            control.read_at(l, request.slot.id)
        } else {
            control.read_checked(l, baseline)
        }
    }
    fn change(
        &self,
        l: &mut Link,
        baseline: Option<u8>,
        control: Control,
        old: Value,
        new: Value,
    ) -> Result<()> {
        if self.fixed_brightness_only() {
            return control.change_from(l, old, new, baseline, None, &mut None);
        }
        if matches!(control, Control::Brightness { .. }) {
            // Pin the reviewed bank even if the user cycles profiles during
            // verification. A late acknowledgement only warrants another GET.
            let slot = baseline.unwrap_or(1);
            ensure!(control.read_at(l, slot)? == old, StaleLighting);
            self.verify_zones(l)?;
            onboard::guard(l, baseline)?;
            control.write_at(l, slot, old, new)?;
            ensure!(
                control.backlight_after_write(l, slot, old)? == new,
                "Device did not confirm the new value"
            );
            Ok(())
        } else if let Some(request) = self.storage() {
            let slot = request.slot.id;
            control.write_at(l, slot, old, new)?;
            l.confirm(|l| Ok(control.read_at(l, slot)? == new), control.label())
        } else {
            control.change(l, old, new)
        }
    }
    /// The reviewed gesture may be a preview that differs from what is on
    /// disk. This compares the intended values only, never device readback.
    pub fn matches_preferences(&self, level: Option<u8>, effect: Option<Value>) -> bool {
        if let Some(request) = self.storage() {
            return effect == Some(Value::Effect(1, request.color));
        }
        if let Some((_, _, value)) = self.shared_argb {
            return effect == Some(value);
        }
        if let Some(action) = &self.write_only {
            return effect
                == Some(match action {
                    WriteOnly::Static(frame) => Value::Effect(1, frame.color),
                    WriteOnly::Standard(command) => command.effect,
                    WriteOnly::Picture(_) => return false,
                });
        }
        !self.edits.is_empty()
            && self.edits.iter().all(|edit| match edit.next {
                Value::Brightness(raw) => level == Some(raw),
                Value::Effect(id, _) if monochrome(self.pid) => {
                    matches!(effect, Some(Value::Effect(saved, _)) if saved == id)
                }
                value => effect == Some(value),
            })
    }

    pub fn write_only(&self) -> bool {
        self.write_only.is_some() || self.stored.as_ref().is_some_and(|s| s.echo.is_some())
    }
    pub fn external(&self) -> bool {
        self.write_only()
            || self
                .edits
                .iter()
                .any(|c| matches!(c.previous, Value::Effect(8, _)))
    }
    pub fn confirmation(&self) -> String {
        let device = format!("{} (1532:{:04X})", PRODUCTS[&self.pid].name, self.pid);
        let mut msg = if let Some(request) = self.storage() {
            format!(
                "Save the static color from “{}” to {device}, onboard slot {} ({})?\n",
                request.profile, request.slot.id, request.slot.label
            )
        } else {
            format!("Apply lighting to {device}?\n")
        };
        if let Some(stored) = &self.stored
            && let Some((control, _)) = &stored.echo
        {
            msg.push_str(&format!(
                "\n{} · {}",
                control.label(),
                Value::Effect(1, stored.request.color).display()
            ));
            msg.push_str("\n\nThis mouse only acknowledges the command. UnSynapsed cannot read, verify or restore the stored color. To undo this change, select the old color and save it again.");
        }
        if let Some(action) = &self.write_only {
            msg.push_str(&match action {
                WriteOnly::Static(frame) => frame.confirmation(),
                WriteOnly::Standard(command) => command.confirmation(),
                WriteOnly::Picture(picture) => picture.confirmation(),
            });
        }
        for c in self.edits.iter().filter(|c| c.previous != c.next) {
            msg.push_str(&format!(
                "\n{} · {} → {}",
                c.control.label(),
                c.previous.display(),
                c.next.display()
            ));
        }
        if self.write_only() {
            return msg;
        }
        if self.external() {
            msg.push_str("\n\nThis replaces live custom lighting (mode 8). UnSynapsed cannot reconstruct that effect. Close other lighting controllers first.");
        }
        if self.stored.is_some() {
            msg.push_str("\n\nOnly the listed effects will change. Brightness, assignments and other slots stay unchanged.");
        } else if self
            .edits
            .iter()
            .any(|c| matches!(c.control, Control::Brightness { .. }) && c.previous != c.next)
        {
            msg.push_str("\n\nBrightness changes apply to the keyboard’s active profile.");
        } else {
            msg.push_str("\n\nOnboard profile settings stay unchanged.");
        }
        msg
    }
    fn verify_zones(&self, l: &mut Link) -> Result<()> {
        if self.fixed_brightness_only() {
            // Fixed catalog controls are not discovered Chroma regions.
            return Ok(());
        }
        let mut all = Vec::new();
        for c in &PRODUCTS[&self.pid].controls {
            if let Control::Chroma(tx) = c {
                all.extend(regions(l, *tx)?);
            }
        }
        ensure!(
            all.len() == self.zones.len() && all.iter().all(|c| self.zones.contains(c)),
            "The lighting zones changed. Read controls again."
        );
        Ok(())
    }
}

// These single-command edits cannot roll back. A SET that reached
// the transport without an acknowledgement is still unconfirmed.
fn single_write_evidence(progress: EditWrite) -> Option<WriteEvidence> {
    match progress {
        EditWrite::NotSent => Some(WriteEvidence::NotSent),
        EditWrite::Attempted => None,
        EditWrite::Acknowledged => Some(WriteEvidence::Sent),
    }
}

impl Session {
    /// Require a restorable preset from every slot-addressed zone. The
    /// single-zone exception in read_static_color requires a separate
    /// acknowledgement-only review and cannot join a reversible edit.
    pub fn review_static_color(&mut self, request: StaticColor) -> Result<Plan> {
        let (l, allowed) = self.0.as_mut().context("Read controls first")?;
        let pid = request.pid;
        let slot = request.slot.id;
        ensure!(
            l.pid == pid && StaticColor::capacity(pid).is_some_and(|n| (1..=n).contains(&slot)),
            "No matching lighting slot on this connection"
        );
        onboard::guard(l, self.2)?;
        let (current, mode) = onboard::lighting_key(l, slot)?;
        ensure!(current == request.slot, "The active profile changed");
        let next = Value::Effect(1, request.color);
        let zones = Zone::read(pid, allowed)?;
        let (_, active) = zones
            .first()
            .and_then(|z| z.effect)
            .context("Read live effects first")?;
        ensure!(
            StaticColor::accepts_live(request.color, active),
            "Check the live effect before saving a static color"
        );
        let mut plan = Plan {
            pid,
            zones: zones.iter().copied().map(Zone::control).collect(),
            edits: Vec::new(),
            write_only: None,
            global_wave: false,
            shared_argb: None,
            stored: Some(Box::new(Stored {
                request,
                unit: units::selected(),
                mode,
                live: active,
                echo: None,
                approved: false,
            })),
        };
        plan.verify_zones(l)?;
        for z in zones {
            let Some((control @ Control::Effect { mask, .. }, live)) = z.effect else {
                bail!("Read all live effects first")
            };
            ensure!(
                live == active
                    && control.read(l)? == active
                    && effect_control(l, z.tx, z.id)? == control,
                "Live lighting changed. Refresh and review again."
            );
            let snapshot = read_static_color(l, control, slot).with_context(|| {
                format!(
                    "Cannot verify {} in slot {slot}. No color was stored",
                    control.label()
                )
            })?;
            let previous = match snapshot {
                ColorRead::Stored(previous) => previous,
                ColorRead::LiveEcho(report) => {
                    ensure!(
                        plan.zones.len() == 1
                            && presets::supported_on(pid, mask, next, Some(live))
                            && matches!(read_static_color(l, control, slot)?, ColorRead::LiveEcho(fresh) if fresh == report),
                        "Stored lighting changed since review"
                    );
                    plan.stored.as_mut().context("Read controls first")?.echo =
                        Some((control, report));
                    continue;
                }
            };
            ensure!(
                presets::supported_on(pid, mask, next, Some(previous))
                    && presets::supported_on(pid, mask, previous, Some(next)),
                "The existing effect in slot {slot} cannot be restored safely"
            );
            plan.edits.push(Change {
                pid,
                control,
                previous,
                next,
            });
        }
        plan.guard(l, self.2)?;
        ensure!(
            plan.write_only() || plan.edits.iter().any(|c| c.previous != c.next),
            "Slot {slot} already stores this color."
        );
        Ok(plan)
    }

    pub fn apply_quick_lighting(&mut self, plan: Plan) -> Result<()> {
        self.apply_quick_lighting_observed(plan, &mut None)
    }
    pub fn apply_quick_lighting_observed(
        &mut self,
        plan: Plan,
        evidence: &mut Option<WriteEvidence>,
    ) -> Result<()> {
        *evidence = Some(WriteEvidence::NotSent);
        ensure!(
            plan.stored.as_ref().is_none_or(|s| s.approved),
            "Review and confirm the onboard color before saving"
        );
        ensure!(
            plan.picture().is_none_or(|p| p.approved),
            "Review this Studio picture first."
        );
        let (mut l, allowed) = self.0.take().context("Read controls first")?;
        let slot = self.2.take();
        ensure!(
            l.pid == plan.pid
                && (scenes::candidate(l.pid)
                    || plan.fixed_brightness_only()
                    || monochrome(l.pid)
                    || (matrix::supported(l.pid)
                        && matches!(
                            plan.write_only,
                            Some(WriteOnly::Standard(_) | WriteOnly::Picture(_))
                        ))),
            "Wrong lighting connection"
        );
        plan.guard(&mut l, slot)?;
        if let Some((ports, mask, next)) = plan.shared_argb {
            let mut progress = EditWrite::NotSent;
            let result = scenes::set_argb_native(&mut l, ports, mask, next, &mut progress, |l| {
                plan.guard(l, slot)
            });
            *evidence = single_write_evidence(progress);
            return result;
        }
        if let Some(action) = &plan.write_only {
            if plan.edits.is_empty() {
                if plan.picture().is_none() {
                    *evidence = None;
                }
                return match action {
                    WriteOnly::Static(frame) => frame.apply(&mut l, &allowed),
                    WriteOnly::Standard(command) => command.apply(&mut l, &allowed),
                    WriteOnly::Picture(picture) => picture.apply(&mut l, &allowed, evidence),
                };
            }
            let WriteOnly::Static(frame) = action else {
                bail!("Unknown lighting zone");
            };
            frame.check(&mut l, &allowed)?;
        }
        plan.verify_zones(&mut l)?;
        if let Some(stored) = &plan.stored
            && let Some((control, expected)) = &stored.echo
        {
            let id = stored.request.slot.id;
            ensure!(
                plan.edits.is_empty()
                    && plan.zones.len() == 1
                    && allowed.contains(&(*control, stored.live))
                    && control.read_checked(&mut l, slot)? == stored.live
                    && matches!(read_static_color(&mut l, *control, id)?, ColorRead::LiveEcho(fresh) if fresh == *expected),
                "Stored lighting changed since review"
            );
            plan.guard(&mut l, slot)?;
            // One SET, with no rollback or retry. The slot's previous
            // contents are unknown even when a fresh GET looks identical.
            let next = Value::Effect(1, stored.request.color);
            let (result, sent, _) =
                track_edit(l.pid, || control.write_at(&mut l, id, stored.live, next));
            *evidence = single_write_evidence(sent);
            return result;
        }
        for c in &plan.edits {
            let live = plan.stored.as_ref().map_or(c.previous, |s| s.live);
            ensure!(
                allowed.contains(&(c.control, live))
                    && c.control.read_checked(&mut l, slot)? == live,
                StaleLighting
            );
            if plan.stored.is_some() {
                ensure!(
                    plan.read(&mut l, c.control, slot)? == c.previous,
                    "Stored lighting changed since review"
                );
            }
            if let Control::Effect { tx, zone, .. } = c.control {
                ensure!(
                    effect_control(&mut l, tx, zone)? == c.control,
                    "Effect list changed"
                );
            }
        }
        let previous_wave = plan.edits.first().map(|c| c.previous).filter(|&v| {
            presets::supported(1 << 4, v)
                && plan.edits.iter().all(|c| {
                    c.previous == v && matches!(c.control, Control::Effect { mask: 0x12f, .. })
                })
        });
        let global_route = global_wave_route(l.pid, l.io.paired_receiver().map(|r| r.0));
        if plan.global_wave {
            ensure!(
                global_route
                    && global_wave_available(l.pid, l.io.paired_receiver().map(|r| r.0), &allowed),
                "Global Wave connection changed"
            );
            plan.guard(&mut l, slot)?;
            let next = plan.edits[0].next;
            let expected: Vec<_> = plan.edits.iter().map(|c| (c.control, c.previous)).collect();
            let (result, sent, may_have_changed) = track_edit(l.pid, || {
                global_wave_set(&mut l, next, &expected, |l| plan.guard(l, slot))
            });
            if sent != EditWrite::NotSent {
                *evidence = None;
            }
            if let Err(error) = result {
                if !may_have_changed {
                    return Err(error);
                }
                plan.guard(&mut l, slot)?;
                // Only undo an exact observed transition; never resend a
                // timed-out command or override another RGB controller.
                let mut changed = false;
                let mut current = Vec::new();
                for c in &plan.edits {
                    let actual = plan.read(&mut l, c.control, slot)?;
                    if actual != c.previous && actual != next {
                        return Err(error).context("Lighting changed during recovery");
                    }
                    changed |= actual != c.previous;
                    current.push((c.control, actual));
                }
                if !changed {
                    return Err(error);
                }
                if let Some(previous) = previous_wave {
                    global_wave_set(&mut l, previous, &current, |l| plan.guard(l, slot))?;
                } else {
                    for c in &plan.edits {
                        if plan.read(&mut l, c.control, slot)? == next && next != c.previous {
                            // These are live effects. A profile switch can replace
                            // the remaining zones while the first one is restored.
                            plan.guard(&mut l, slot)?;
                            plan.change(&mut l, slot, c.control, next, c.previous)?;
                        }
                    }
                }
                return Err(error);
            }
            plan.guard(&mut l, slot)?;
            return Ok(());
        }
        let mut rollback = Vec::new();
        let write = (|| -> Result<()> {
            for c in plan.edits.iter().filter(|c| c.previous != c.next) {
                plan.guard(&mut l, slot)?;
                if let Some(stored) = &plan.stored {
                    ensure!(
                        plan.read(&mut l, c.control, slot)? == c.previous
                            && c.control.read(&mut l)? == stored.live,
                        "Stored or live color changed. Review again."
                    );
                }
                // The final GET, capability checks and receiver can still
                // stop this zone before its SET. A rejected SET was sent,
                // but neither case authorizes undoing another editor's value.
                let (result, sent, may_have_changed) = track_edit(l.pid, || {
                    plan.change(&mut l, slot, c.control, c.previous, c.next)
                });
                if sent != EditWrite::NotSent {
                    *evidence = None;
                }
                if may_have_changed {
                    rollback.push(c);
                }
                result?;
            }
            for c in &plan.edits {
                ensure!(
                    plan.read(&mut l, c.control, slot)? == c.next,
                    "Lighting changed during verification"
                );
            }
            plan.guard(&mut l, slot)?;
            // Finish with the non-readable part. On a refused row the
            // guarded rollback below can still restore the previous lid.
            if let Some(WriteOnly::Static(frame)) = &plan.write_only {
                *evidence = None;
                frame.apply(&mut l, &allowed)?;
            }
            Ok(())
        })();
        if let Err(e) = write {
            if rollback.is_empty() {
                return Err(e);
            }
            if let Some(previous) = previous_wave.filter(|_| global_route) {
                plan.guard(&mut l, slot)?;
                let mut current = Vec::new();
                for c in &plan.edits {
                    let actual = plan.read(&mut l, c.control, slot)?;
                    // Wave affects every zone. An untouched zone must
                    // still hold the original Wave, even if a rival chose
                    // exactly the preset in our plan.
                    let expected = rollback
                        .iter()
                        .any(|edit| edit.control == c.control && edit.next == actual);
                    if actual != previous && !expected {
                        return Err(e).context("Lighting changed during recovery");
                    }
                    current.push((c.control, actual));
                }
                if current.iter().any(|&(_, value)| value != previous) {
                    global_wave_set(&mut l, previous, &current, |l| plan.guard(l, slot))?;
                }
                return Err(e);
            }
            let mut uncertain = 0;
            for c in rollback.iter().rev() {
                let restore = (|| -> Result<()> {
                    plan.guard(&mut l, slot)?;
                    let actual = plan.read(&mut l, c.control, slot)?;
                    if actual == c.previous {
                        return Ok(());
                    }
                    ensure!(
                        actual == c.next && !matches!(c.previous, Value::Effect(8, _)),
                        "Previous lighting cannot be restored"
                    );
                    plan.change(&mut l, slot, c.control, c.next, c.previous)
                })();
                uncertain += usize::from(restore.is_err());
            }
            if uncertain > 0 {
                return Err(e).with_context(|| {
                    format!("Lighting recovery incomplete. Check the affected zones ({uncertain})")
                });
            }
            return Err(e);
        }
        *evidence = None;
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    const TX: u8 = 0x1f;
    const ZONES: [u8; 2] = [4, 5];
    #[test]
    fn fixed_brightness_requires_complete_verified_channels() -> Result<()> {
        for pid in [0x59, 0x5a, 0x60, 0x6f, 0x70] {
            let controls = fixed_brightness_controls(pid);
            assert_eq!(controls.len(), 4);
            let actual: Vec<_> = controls
                .iter()
                .enumerate()
                .map(|(i, &c)| (c, Value::Brightness(20 + i as u8)))
                .collect();
            let plan = Plan::fixed_brightness(pid, &actual, 150)?;
            assert!(plan.fixed_brightness_only());
            assert_eq!(plan.live_edits().len(), controls.len());
            for (edit, &(c, old)) in plan.live_edits().iter().zip(&actual) {
                assert!(edit.control == c && edit.previous == old);
                assert_eq!(edit.next, Value::Brightness(150));
            }
            assert!(Plan::fixed_brightness(pid, &actual[1..], 150).is_err());
            let mut duplicate = actual.clone();
            duplicate.push(actual[0]);
            assert!(Plan::fixed_brightness(pid, &duplicate, 150).is_err());
        }
        assert!(fixed_brightness_controls(0xffff).is_empty());
        Ok(())
    }
    #[test]
    fn fixed_brightness_discovery_uses_catalog_capabilities() -> Result<()> {
        for pid in [0x43, 0x6e, 0x71] {
            let controls = fixed_brightness_controls(pid);
            assert_eq!(controls.len(), 2);
            let actual: Vec<_> = controls
                .iter()
                .map(|&c| (c, Value::Brightness(20)))
                .collect();
            assert!(Plan::fixed_brightness(pid, &actual, 150)?.fixed_brightness_only());
        }
        // A global stored value is not a third independent channel.
        assert!(fixed_brightness_controls(0xcc).is_empty());
        assert!(fixed_brightness_controls(0xcd).is_empty());
        Ok(())
    }
    #[test]
    fn basilisk_global_wave_uses_only_verified_routes_and_complete_zones() {
        let wave = Value::Preset(presets::Preset::Wave {
            direction: 1,
            rate: 40,
        });
        let actual: Vec<_> = [1, 4, 10]
            .into_iter()
            .flat_map(|zone| {
                [
                    (Control::Zone { tx: TX, zone }, Value::Brightness(84)),
                    (
                        Control::Effect {
                            tx: TX,
                            zone,
                            mask: 0x12f,
                        },
                        Value::Effect(3, [0; 3]),
                    ),
                ]
            })
            .collect();
        for (pid, receiver) in [
            (0x99, None),
            (0xaa, None),
            (0xab, None),
            (0xcb, None),
            (0xcc, None),
            (0xcd, None),
            (0xd6, None),
            (0xd7, None),
            (0xcd, Some(0xa4)),
        ] {
            let plan = Plan::build_with_receiver(pid, receiver, &actual, None, Some(wave)).unwrap();
            assert!(plan.global_wave);
            assert!(plan.live_edits().is_empty()); // never schedule an individual-zone resume
            assert!(
                plan.edits
                    .iter()
                    .all(|c| matches!(c.control, Control::Effect { mask: 0x12f, .. }))
            );
            assert!(
                Plan::build_with_receiver(pid, receiver, &actual[..4], None, Some(wave)).is_err()
            );
            assert!(
                Plan::build_with_receiver(pid, receiver, &actual, Some(42), Some(wave)).is_err()
            );
        }
        assert!(Plan::build_with_receiver(0xcd, Some(0xf1), &actual, None, Some(wave)).is_err());
        assert!(!global_wave_route(0xce, None));
        let mut native = actual.clone();
        for (c, _) in &mut native {
            if let Control::Effect { mask, .. } = c {
                *mask |= 1 << 4;
            }
        }
        assert!(
            !Plan::build_with_receiver(0xcc, None, &native, None, Some(wave))
                .unwrap()
                .global_wave
        );
    }

    #[test]
    fn basilisk_global_wave_set_uses_one_volatile_write_and_reads_all_zones() -> Result<()> {
        use crate::link::Transport;
        use std::{cell::RefCell, rc::Rc};
        #[derive(Default)]
        struct State {
            writes: Vec<Vec<u8>>,
            reads: Vec<u8>,
            wave: bool,
            partial: bool,
            status: u8,
        }
        struct Mock {
            state: Rc<RefCell<State>>,
            reply: [u8; 90],
        }
        impl Transport for Mock {
            fn paired_receiver(&self) -> Option<(u16, bool)> {
                Some((0xa4, false))
            }
            fn send(&mut self, b: &[u8; 90]) -> Result<()> {
                assert_eq!((b[1], b[6]), (0x1f, 15));
                let mut s = self.state.borrow_mut();
                let value = match b[7] {
                    0x80 => vec![1, 0x19, 3, 1, 1, 4, 0x19, 3, 1, 1, 10, 0x19, 3, 1, 11],
                    0x81 => vec![b[8], 0, 1, 2, 3, 5, 8],
                    2 => {
                        let data = b[8..8 + usize::from(b[5])].to_vec();
                        assert_eq!(data, [0, 0, 4, 1, 40, 0]);
                        s.writes.push(data.clone());
                        s.wave = true;
                        data
                    }
                    0x82 => {
                        let zone = b[9];
                        s.reads.push(zone);
                        if s.wave && !(s.partial && zone == 10) {
                            vec![0, zone, 4, 1, 40, 0]
                        } else {
                            vec![0, zone, 3, 0, 0, 0]
                        }
                    }
                    _ => panic!("Unexpected Wave packet"),
                };
                let mut r = *b;
                r[0] = if b[7] == 2 { s.status } else { 2 };
                r[5] = value.len() as u8;
                r[8..8 + value.len()].copy_from_slice(&value);
                r[88] = r[2..88].iter().fold(0, |a, b| a ^ b);
                self.reply = r;
                Ok(())
            }
            fn recv(&mut self) -> Result<[u8; 90]> {
                Ok(self.reply)
            }
        }
        // A timeout can be resolved by reading every zone. A refusal
        // cannot, even when another controller selected the same Wave.
        for (status, partial) in [(2, false), (2, true), (4, false), (4, true), (5, false)] {
            let state = Rc::new(RefCell::new(State {
                partial,
                status,
                ..Default::default()
            }));
            let mut link = Link {
                pid: 0xcd,
                io: Box::new(Mock {
                    state: state.clone(),
                    reply: [0; 90],
                }),
            };
            let wave = Value::Preset(presets::Preset::Wave {
                direction: 1,
                rate: 40,
            });
            let expected: Vec<_> = [1, 4, 10]
                .into_iter()
                .map(|zone| {
                    (
                        Control::Effect {
                            tx: TX,
                            zone,
                            mask: 0x12f,
                        },
                        Value::Effect(3, [0; 3]),
                    )
                })
                .collect();
            let (result, sent, may_have_changed) = track_edit(link.pid, || {
                global_wave_set(&mut link, wave, &expected, |_| Ok(()))
            });
            assert_eq!(result.is_ok(), !partial && status != 5);
            assert!(sent != EditWrite::NotSent);
            assert_eq!(sent == EditWrite::Acknowledged, status == 2);
            assert_eq!(may_have_changed, status != 5);
            let state = state.borrow();
            assert_eq!(state.writes, [vec![0, 0, 4, 1, 40, 0]]);
            if status == 5 {
                assert_eq!(state.reads, [1, 4, 10]);
            } else {
                assert_eq!(state.reads, [1, 4, 10, 1, 4, 10]);
            }
        }
        Ok(())
    }

    #[test]
    fn separate_keyboard_effect_requires_exact_blade_zones_and_a_known_keyboard_mode() {
        let keyboard = Control::Effect {
            tx: TX,
            zone: 5,
            mask: 0x10f,
        };
        let mut actual = vec![
            (Control::Zone { tx: TX, zone: 5 }, Value::Brightness(120)),
            (Control::Zone { tx: TX, zone: 4 }, Value::Brightness(80)),
            (keyboard, Value::Effect(3, [0; 3])),
        ];
        let available = Zone::separate_keyboard_effect;
        let mut eligible = 0;
        for p in PRODUCTS.values() {
            let expected = p.family == "Laptop"
                && p.controls.contains(&Control::BladeBrightness)
                && p.controls
                    .contains(&Control::System(crate::catalog::system::Field::Lid))
                && p.controls.contains(&Control::Chroma(TX));
            assert_eq!(
                available(p.pid, &actual),
                expected.then_some(keyboard),
                "{:04X}",
                p.pid
            );
            eligible += usize::from(expected);
        }
        assert_eq!(eligible, 26);
        let pid = static_frame::PID;
        // The linked editor still requires the unreadable lid.
        assert!(Plan::build(pid, &actual, None, Some(Value::Effect(2, [3, 9, 4]))).is_err());
        for i in 0..actual.len() {
            let mut invalid = actual.clone();
            invalid.remove(i);
            assert!(available(pid, &invalid).is_none());
            invalid.extend([actual[i], actual[i]]);
            assert!(available(pid, &invalid).is_none());
        }
        for extra in [
            (Control::Zone { tx: TX, zone: 1 }, Value::Brightness(99)),
            (
                Control::Effect {
                    tx: TX,
                    zone: 4,
                    mask: 0x10f,
                },
                Value::Effect(1, [1; 3]),
            ),
            (
                Control::Effect {
                    tx: 0xff,
                    zone: 4,
                    mask: 0x10f,
                },
                Value::Effect(1, [1; 3]),
            ),
        ] {
            actual.push(extra);
            assert!(available(pid, &actual).is_none());
            actual.pop();
        }
        actual[2].1 = Value::Effect(8, [0; 3]);
        assert_eq!(available(pid, &actual), Some(keyboard));
        actual[2].1 = Value::Effect(3, [1; 3]);
        assert!(available(pid, &actual).is_none());
    }
    #[test]
    fn only_a_single_known_keyboard_backlight_uses_the_profile_control() {
        for p in PRODUCTS.values() {
            for &c in &p.controls {
                let Control::Chroma(tx) = c else { continue };
                let zone = Control::Zone { tx, zone: 5 };
                let logo = Control::Zone { tx, zone: 4 };
                let target = single_backlight(p.pid, [zone]);
                let expected = p.controls.iter().copied().find(|c| {
                    p.family == "Keyboard"
                        && matches!(
                            c,
                            Control::Brightness {
                                tx: 0x1f | 0x3f | 0x9f,
                                extended: true,
                                zone: 5,
                            }
                        )
                });
                assert_eq!(target, expected, "{:04X}", p.pid);
                assert_eq!(single_backlight(p.pid, [zone, logo]), None);
                assert_eq!(single_backlight(p.pid, [zone, zone]), None);
                assert_eq!(single_backlight(p.pid, [logo]), None);
            }
        }
    }
    #[test]
    fn united_lighting_requires_both_live_zones_and_ignores_saved_logo() {
        let mut actual = vec![(
            Control::Brightness {
                zone: 4,
                tx: TX,
                extended: true,
            },
            Value::Brightness(2),
        )];
        for zone in ZONES {
            actual.push((
                Control::Effect {
                    tx: TX,
                    zone,
                    mask: 0x10f,
                },
                Value::Effect(8, [0; 3]),
            ));
            actual.push((Control::Zone { tx: TX, zone }, Value::Brightness(2)));
        }
        let make = |v: &[(Control, Value)]| {
            Plan::build(0xa7, v, Some(12), Some(Value::Effect(1, [0, 255, 0])))
        };
        let plan = make(&actual).unwrap();
        assert_eq!(plan.edits.len(), 4);
        assert!(plan.confirmation().contains("mode 8"));
        assert!(
            plan.edits
                .iter()
                .all(|c| matches!(c.control, Control::Zone { .. } | Control::Effect { .. }))
        );
        actual.remove(2);
        assert!(make(&actual).is_err());
    }
    #[test]
    fn mask_intersection_blocks_unsupported_presets_but_allows_brightness() {
        let rows = ZONES
            .into_iter()
            .flat_map(|zone| {
                [
                    (Control::Zone { tx: TX, zone }, Value::Brightness(2)),
                    (
                        Control::Effect {
                            tx: TX,
                            zone,
                            mask: if zone == 4 { 0x10f } else { 0x102 },
                        },
                        Value::Effect(8, [0; 3]),
                    ),
                ]
            })
            .collect::<Vec<_>>();
        assert!(Plan::build(0xa8, &rows, Some(0), Some(Value::Effect(3, [0; 3]))).is_err());
        assert!(Plan::build(0xa8, &rows, Some(0), None).is_ok());
        assert!(Plan::build(0xa9, &rows, Some(0), None).is_err());
        assert!(Plan::build(0xa8, &rows, Some(2), None).is_err());
    }
}
