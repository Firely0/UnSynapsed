//! Persistent memory for catalog products. Capability data is compiled in.
//! Never infer storage from a device family, an artwork ID or a response to
//! an unrelated live control.
pub use super::onboard_settings::project;
use super::{PRODUCTS, Product, Value, buttons, onboard_settings};
use crate::{bindings::Sequence, device::onboard_meta, link::Link, product::Layers};
use anyhow::{Context, Result, bail, ensure};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{
        Arc, LazyLock,
        atomic::{AtomicBool, Ordering},
    },
};

pub mod actuation;
pub mod analog;
pub mod cooling;
mod export;
pub mod inputs;
pub mod joystick;
pub mod keymap;
pub mod keypad;
pub mod knob;
pub mod local;
mod macros;
pub use macros::ButtonUpload;
pub(super) use macros::{Plan as MacroPlan, ResolvedMacro};
pub(crate) use macros::{macro_bank, storage};
pub mod output;
pub mod pod;
pub mod reports;
mod stick;
#[cfg(any(test, feature = "test-support"))]
mod tests;
#[cfg(any(test, feature = "test-support"))]
pub use tests::{button_slot_sample, exported_sample};
mod wheel;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Spec {
    pub protocol: &'static str,
    pub slots: u8,
    pub tx: u8,
    pub navigation: &'static str,
    features: &'static str,
    pub source: &'static str,
}

impl Spec {
    // Capability of the mapping format. Slot and transport checks are
    // separate, so a local-only keyboard keeps its existing editor.
    pub(crate) fn allows_macro_bindings(self) -> bool {
        !self.controller() && self.feature("macroGroup") && !self.feature("noMacros")
    }

    pub fn feature(&self, name: &str) -> bool {
        self.features.split(',').any(|k| k == name)
    }
    pub fn controller(self) -> bool {
        matches!(self.protocol, "sage" | "sagepc")
    }
    pub fn permits(self, value: u16) -> bool {
        let action = match value {
            1 => 'N',
            2 => 'P',
            4 => 'U',
            5 => 'D',
            _ => return false,
        };
        self.slots > 1 && self.navigation.contains(action)
    }
}

pub static MODELS: LazyLock<BTreeMap<u16, Spec>> = LazyLock::new(|| {
    let mut models = BTreeMap::new();
    for line in include_str!("../../../../devices/onboard.tsv")
        .lines()
        .filter(|s| !s.is_empty() && !s.starts_with('#'))
    {
        let [model, protocol, slots, tx, navigation, features, source]: [&str; 7] = line
            .split('\t')
            .collect::<Vec<_>>()
            .try_into()
            .expect("Invalid onboard model row");
        let model = u16::from_str_radix(model, 16).expect("Invalid model");
        let tx = if tx == "-" {
            0
        } else {
            u8::from_str_radix(tx, 16).expect("Invalid transaction")
        };
        let slots = slots.parse().expect("Invalid capacity");
        assert!(
            models
                .insert(
                    model,
                    Spec {
                        protocol,
                        slots,
                        tx,
                        navigation,
                        features,
                        source
                    }
                )
                .is_none()
        );
    }
    models
});

static ROUTES: LazyLock<BTreeMap<u16, Spec>> =
    LazyLock::new(|| PRODUCTS.values().filter_map(route_spec).collect());
fn route_spec(p: &Product) -> Option<(u16, Spec)> {
    if p.dedicated()
        || p.bluetooth
        || p.interface.is_none()
        || !matches!(p.variant, "Main" | "USB" | "Receiver")
    {
        return None;
    }
    let mut s = *MODELS.get(&p.model)?;
    if s.slots == 0 || s.slots > 8 {
        return None;
    }
    match (s.protocol, p.family) {
        ("rz25" | "oled", "Keyboard" | "Mouse" | "Keypad") => {
            if p.variant == "Receiver" && p.family == "Keyboard" && s.protocol != "oled" {
                s.tx |= 0x80;
            }
        }
        ("sage" | "sagepc", "Gamepad") if super::gamepad::layout(p.pid).is_some() => {}
        _ => return None,
    }
    Some((p.pid, s))
}
pub fn spec(pid: u16) -> Option<&'static Spec> {
    ROUTES.get(&pid)
}
fn supported(l: &Link) -> Result<Spec> {
    spec(l.pid)
        .copied()
        .context("This connection has no confirmed onboard profile protocol")
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Inventory {
    pub pid: u16,
    pub capacity: u8,
    pub active: u8,
    pub slots: BTreeMap<u8, String>,
    // Opaque profile IDs or, for controllers without profile UUIDs, the
    // controller fingerprint. Slot keys keep these across app restarts.
    identities: BTreeMap<u8, [u8; 16]>,
    // A different controller can connect to the same receiver between
    // review and confirmation without a USB disconnect.
    receiver: Option<super::gamepad::Peer>,
    pub driver: bool,
    // A change in the mode reply shape also invalidates a reviewed edit.
    short_mode: bool,
    // Preserve a nonstandard directory exactly for the next review check.
    padded_directory: Option<Vec<u8>>,
}
fn read_slot(l: &mut Link, s: Spec) -> Result<u8> {
    let [id] = l.request(s.tx, 5, 0x84, 1, &[])?[..] else {
        bail!("Missing active profile")
    };
    ensure!((1..=s.slots).contains(&id), "Invalid active profile ID");
    Ok(id)
}
pub fn active(l: &mut Link) -> Result<u8> {
    let s = supported(l)?;
    if s.slots == 1 {
        return Ok(1);
    }
    read_slot(l, s)
}
pub(super) fn baseline(l: &mut Link) -> Result<Option<u8>> {
    if spec(l.pid).is_some_and(|s| s.slots > 1) {
        Ok(Some(active(l)?))
    } else {
        Ok(None)
    }
}
pub(crate) fn guard(l: &mut Link, before: Option<u8>) -> Result<()> {
    ensure!(
        before == baseline(l)?,
        "The active profile changed. Read controls again."
    );
    Ok(())
}

fn ids(data: &[u8], count: u8, limit: u8, padded: bool) -> Result<Vec<u8>> {
    let (&n, rest) = data.split_first().context("Empty profile inventory")?;
    ensure!(
        (1..=limit).contains(&count)
            && (n == limit || n == count || (padded && count < n && n < limit)),
        "Unexpected profile count"
    );
    if padded {
        ensure!(rest.len() >= usize::from(n), "Short profile list");
        ensure!(rest.first() == Some(&1), "Unrecognized profile inventory");
    }
    let (items, tail) = rest
        .split_at_checked(count as usize)
        .context("Short profile list")?;
    let mut items = items.to_vec();
    items.sort_unstable();
    ensure!(
        tail.iter().all(|&v| v == 0)
            && items[0] == 1
            && items.iter().all(|id| (1..=limit).contains(id))
            && items.windows(2).all(|a| a[0] != a[1]),
        "Unrecognized profile inventory"
    );
    Ok(items)
}
struct Directory {
    occupied: Vec<u8>,
    padded: Option<Vec<u8>>,
}

fn directory(l: &mut Link, s: Spec) -> Result<Directory> {
    if s.slots == 1 {
        return Ok(Directory {
            occupied: vec![1],
            padded: None,
        });
    }
    if !s.controller() {
        ensure!(
            l.request(s.tx, 5, 0x8a, 1, &[])? == [s.slots],
            "Device capacity differs from the model's profile layout"
        );
    }
    let [count] = l.request(s.tx, 5, 0x80, 1, &[])?[..] else {
        bail!("Unknown profile count")
    };
    let list = l.request(s.tx, 5, 0x81, 80, &[])?;
    if s.controller() {
        // The Sage directory contains the number of actual presets. A
        // count mismatch is not a partially populated keyboard directory.
        ensure!(
            list.first() == Some(&count),
            "Controller preset list changed"
        );
    }
    // Product 653: rzDevice25.getProfileIDList slices 05/81 by its own
    // length. obmEngineKeyboard.loadProfilesFromDevice iterates the first
    // 05/80 entries only. A zero count skips enumeration, never implying
    // an occupied default. For an intermediate span require the entire
    // list, fixed ID 1 first, zero padding and a matching second snapshot.
    let v4_pro = (l.pid, s.protocol, s.tx, s.slots) == (0x028d, "rz25", 0, 5)
        && l.io.paired_receiver().is_none();
    let padded = v4_pro && list.first().is_some_and(|&n| count < n && n < s.slots);
    let occupied = ids(&list, count, s.slots, padded).map_err(|error| {
        if !v4_pro {
            return error;
        }
        // Only include the list header and at most five numeric slot IDs.
        let head = &list[..list.len().min(usize::from(s.slots) + 1)];
        anyhow::anyhow!(
            "{error}\n028D · 05/8A={} · 05/80={count} · 05/81({})={head:?}",
            s.slots,
            list.len()
        )
    })?;
    if padded {
        ensure!(
            l.request(s.tx, 5, 0x8a, 1, &[])? == [s.slots]
                && l.request(s.tx, 5, 0x80, 1, &[])? == [count]
                && l.request(s.tx, 5, 0x81, 80, &[])? == list,
            "Device profiles changed. Review again"
        );
    }
    Ok(Directory {
        occupied,
        padded: padded.then_some(list),
    })
}

pub(super) fn occupied(l: &mut Link, s: Spec) -> Result<Vec<u8>> {
    Ok(directory(l, s)?.occupied)
}

pub(super) fn controller_slots(l: &mut Link) -> Result<Vec<u8>> {
    let s = supported(l)?;
    ensure!(s.controller(), "Expected a gamepad");
    occupied(l, s)
}

pub fn mode(l: &mut Link, s: Spec) -> Result<bool> {
    profile_mode(l, s).map(|(driver, _)| driver)
}

fn profile_mode(l: &mut Link, s: Spec) -> Result<(bool, bool)> {
    if s.controller() {
        return Ok((false, false));
    }
    let (mode, param) = mode_bytes(l, s.tx, ModeRead::Profiles)?;
    Ok((mode == 3, param.is_none()))
}

enum ModeRead {
    Profiles,
    Buttons,
    Inputs,
    Lighting,
}

// rzDevice25.getDeviceMode decodes mode and param separately. For example,
// product 599 (Huntsman Mini) can omit param on 00/84. Synapse compares
// mode alone and still sends [mode, 0] on SET. Never infer a missing byte
// on a different route or extend profile permission to input interception.
fn accepts_mode_only(l: &Link, tx: u8, purpose: ModeRead) -> bool {
    let Some(s) = spec(l.pid).filter(|s| s.tx == tx) else {
        return false;
    };
    let p = &PRODUCTS[&l.pid];
    if p.family != "Keyboard" {
        return false;
    }
    // V4 Pro and V4 Pro 75% have separate evidence for live input sessions.
    if matches!((l.pid, tx), (0x028d | 0x02b3 | 0x02b4, 0)) {
        return true;
    }
    match purpose {
        ModeRead::Lighting => matches!(s.protocol, "rz25" | "oled"),
        ModeRead::Inputs => false,
        ModeRead::Buttons => matches!((l.pid, tx, s.protocol), (0x0228 | 0x0295, 0, "rz25")),
        // Reclusa Mini 65% (#70) also returned a single mode on the cable.
        // Scope this exception to the profile operation and that connection.
        // Its original receiver and Bluetooth use different handlers.
        ModeRead::Profiles => {
            s.protocol == "rz25"
                && tx == 0
                && p.variant == "Main"
                && l.io.paired_receiver().is_none()
                && (l.pid == 0x02f4
                    || !PRODUCTS
                        .values()
                        .any(|other| other.model == p.model && other.variant == "Receiver"))
        }
    }
}

fn mode_bytes(l: &mut Link, tx: u8, purpose: ModeRead) -> Result<(u8, Option<u8>)> {
    let data = l.request(tx, 0, 0x84, 2, &[])?;
    let lighting = matches!(purpose, ModeRead::Lighting);
    let short = data.len() != 2 && accepts_mode_only(l, tx, purpose);
    let (mode, param) = match data[..] {
        [mode, param] => (mode, Some(param)),
        [mode] if short => (mode, None),
        _ => bail!(
            "Device mode returned {} bytes, expected {}. Refresh the device.",
            data.len(),
            if short { "1 or 2" } else { "2" }
        ),
    };
    ensure!(
        matches!(mode, 0 | 3),
        "Unsupported device mode {mode:02X}. Reconnect the device and refresh."
    );
    // Mode changes and restoration only know how to write parameter zero.
    if !lighting && let Some(param) = param {
        ensure!(
            param == 0,
            "Unsupported device mode parameter {param:02X}. Reconnect the device and refresh."
        );
    }
    Ok((mode, param))
}

pub(crate) fn driver_mode(l: &mut Link, tx: u8) -> Result<bool> {
    let (mode, _) = mode_bytes(l, tx, ModeRead::Inputs)?;
    Ok(mode == 3)
}

/// Only for temporary button sessions with a validated input route.
/// The second flag binds subsequent checks to the original reply shape.
pub(crate) fn button_mode(l: &mut Link, tx: u8) -> Result<(bool, bool)> {
    if matches!(l.pid, 0x0228 | 0x0295) {
        ensure!(
            tx == 0 && l.io.paired_receiver().is_none(),
            "Unknown input protocol"
        );
    }
    let (mode, param) = mode_bytes(l, tx, ModeRead::Buttons)?;
    Ok((mode == 3, param.is_none()))
}

/// Lighting never writes device mode. Bind the whole reply to the live
/// session without treating the parameter as permission to change modes.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct LightingMode {
    pid: u16,
    bytes: (u8, Option<u8>),
}
impl LightingMode {
    fn read(l: &mut Link, s: Spec) -> Result<Self> {
        ensure!(
            matches!(s.protocol, "rz25" | "oled"),
            "Unknown lighting profile protocol"
        );
        Ok(Self {
            pid: l.pid,
            bytes: mode_bytes(l, s.tx, ModeRead::Lighting)?,
        })
    }
    pub(super) fn check(&self, l: &mut Link) -> Result<()> {
        let s = supported(l)?;
        ensure!(
            self.pid == l.pid && self.bytes == mode_bytes(l, s.tx, ModeRead::Lighting)?,
            "Lighting device mode changed"
        );
        Ok(())
    }
}

fn controller_name(l: &mut Link, slot: u8) -> Result<String> {
    let mut bytes = Vec::new();
    let mut total = None;
    for (offset, len) in [(0, 64), (64, 16)] {
        let v = l.request(0, 5, 0x88, len + 5, &[slot, 0, offset])?;
        ensure!(
            v.len() >= 5 && v.starts_with(&[slot, 0, offset]),
            "Incorrect controller profile or name offset"
        );
        let size = u16::from_be_bytes([v[3], v[4]]) as usize;
        ensure!(
            *total.get_or_insert(size) == size,
            "Profile name changed during read"
        );
        ensure!(
            size <= 80 && size.is_multiple_of(2) && size >= bytes.len(),
            "Invalid controller profile name length"
        );
        let wanted = (size - bytes.len()).min(len as usize);
        bytes.extend_from_slice(v.get(5..5 + wanted).context("Incomplete profile name")?);
        if bytes.len() == size {
            break;
        }
    }
    let words = bytes
        .chunks_exact(2)
        .map(|a| u16::from_le_bytes([a[0], a[1]]))
        .take_while(|c| *c != 0)
        .collect::<Vec<_>>();
    let name = String::from_utf16(&words)?;
    ensure!(!name.chars().any(char::is_control), "Invalid slot label");
    Ok(name)
}

fn read_key(
    l: &mut Link,
    s: Spec,
    id: u8,
    peer: Option<super::gamepad::Peer>,
) -> Result<crate::model::Slot> {
    use crate::model::Slot;
    if s.controller() && s.slots > 1 {
        return Ok(Slot {
            id,
            label: controller_name(l, id)?,
            identity: peer,
        });
    }
    if id == 1 && (s.slots == 1 || PRODUCTS[&l.pid].family == "Mouse") {
        return Ok(Slot::named(id, "Default"));
    }
    // Synapse obmEngineKeyboard treats the first profile on a non-V3
    // board as special. Its name/GUID cache is optional (#24). Only an
    // explicit rejection of that initial GET qualifies. Never substitute
    // a slot name after a partial read or discard a readable identity.
    let head = match l.read_profile_identity(s.tx, id) {
        Err(e)
            if id == 1
                && PRODUCTS[&l.pid].family == "Keyboard"
                && matches!(s.protocol, "rz25" | "oled")
                && !s.feature("analogKeyboardV3")
                && e.is::<crate::link::DefaultNameRejected>() =>
        {
            return Ok(Slot::named(1, "Default"));
        }
        response => response?,
    };
    let label = if id == 1 && head[16] == 0 {
        "Default".to_owned()
    } else {
        onboard_meta::profile_name(&head)?
    };
    Ok(Slot {
        id,
        label,
        identity: Some(head[..16].try_into()?),
    })
}
/// Only fetch the current profile when resuming a local rule. Unrelated
/// profile names must not make the active profile unusable.
pub(super) fn active_key(l: &mut Link, id: u8) -> Result<(crate::model::Slot, bool)> {
    active_key_with(l, id, mode)
}

/// Polling uses the normal control route and does not read or write device
/// mode. Still verify the active slot and peer around the profile identity.
pub(super) fn polling_key(l: &mut Link, id: u8) -> Result<crate::model::Slot> {
    active_key_with(l, id, |_, _| Ok(())).map(|(key, ())| key)
}

/// The wheel has no per-command bank selector. Keep the number and the
/// named profile's identity together without reading any inactive bank.
pub(crate) fn wheel_key(l: &mut Link) -> Result<crate::model::Slot> {
    let s = supported(l)?;
    let id = active(l)?;
    let key = read_key(l, s, id, None)?;
    // The mouse's default slot has no header traffic to bracket.
    if id != 1 {
        guard(l, Some(id))?;
    }
    Ok(key)
}

pub(super) fn lighting_key(l: &mut Link, id: u8) -> Result<(crate::model::Slot, LightingMode)> {
    active_key_with(l, id, LightingMode::read)
}

fn active_key_with<M>(
    l: &mut Link,
    id: u8,
    read_mode: impl FnOnce(&mut Link, Spec) -> Result<M>,
) -> Result<(crate::model::Slot, M)> {
    let spec = supported(l)?;
    let peer = super::gamepad::peer(l)?;
    ensure!(active(l)? == id, "The active profile changed");
    let mode = read_mode(l, spec)?;
    let key = read_key(l, spec, id, peer)?;
    ensure!(
        active(l)? == id && peer == super::gamepad::peer(l)?,
        "The device or active profile changed"
    );
    Ok((key, mode))
}
pub fn inspect(l: &mut Link) -> Result<Inventory> {
    let s = supported(l)?;
    let receiver = super::gamepad::peer(l)?;
    let current = active(l)?;
    let (driver, short_mode) = profile_mode(l, s)?;
    let mut slots = BTreeMap::new();
    let mut identities = BTreeMap::new();
    let directory = directory(l, s)?;
    for id in directory.occupied {
        let key = read_key(l, s, id, receiver)?;
        if let Some(identity) = key.identity {
            identities.insert(id, identity);
        }
        slots.insert(id, key.label);
    }
    ensure!(
        slots.contains_key(&current)
            && current == active(l)?
            && receiver == super::gamepad::peer(l)?,
        "Active profile changed. Refresh the device"
    );
    // Synapse uses the same four-position UI for controllers that return
    // only one preset. Only the directory can authorize a destination.
    let capacity = if s.controller() {
        *slots
            .keys()
            .next_back()
            .context("Missing controller presets")?
    } else {
        s.slots
    };
    Ok(Inventory {
        pid: l.pid,
        capacity,
        active: current,
        driver,
        short_mode,
        padded_directory: directory.padded,
        slots,
        identities,
        receiver,
    })
}

impl Inventory {
    pub fn key(&self, id: u8) -> Result<crate::model::Slot> {
        let label = self
            .slots
            .get(&id)
            .ok_or_else(|| anyhow::anyhow!("Slot {id} is empty"))?;
        Ok(crate::model::Slot {
            id,
            label: label.clone(),
            identity: self.identities.get(&id).copied(),
        })
    }
    fn check(&self, l: &mut Link) -> Result<()> {
        ensure!(
            self.pid == l.pid
                && self.active == active(l)?
                && self.receiver == super::gamepad::peer(l)?,
            "Active profile changed. Review again"
        );
        Ok(())
    }
    fn recheck(&self, l: &mut Link) -> Result<()> {
        ensure!(
            self.pid == l.pid && *self == inspect(l)?,
            "Device profiles changed. Review again"
        );
        Ok(())
    }

    // A reviewed transfer can target an inactive slot. Checking just the
    // selector would let a same-number replacement accept the next SET.
    fn check_identity(&self, l: &mut Link, id: u8) -> Result<()> {
        let spec = supported(l)?;
        ensure!(
            self.pid == l.pid && self.key(id)? == read_key(l, spec, id, self.receiver)?,
            "Device profiles changed. Review again"
        );
        Ok(())
    }

    fn check_destination(&self, l: &mut Link, id: u8) -> Result<()> {
        self.check_identity(l, id)?;
        self.check(l)
    }

    pub fn activate(&self, l: &mut Link, id: u8) -> Result<Inventory> {
        let s = supported(l)?;
        ensure!(
            self.slots.contains_key(&id) && self.capacity > 1,
            "Choose an occupied slot"
        );
        self.recheck(l)?;
        // An earlier header can change while the remaining directory is
        // being read, or while the device leaves driver mode. Verify both
        // ends of the switch immediately before each state change.
        let check_switch = |l: &mut Link| {
            if self.active != id {
                ensure!(
                    self.key(self.active)? == read_key(l, s, self.active, self.receiver)?,
                    "Active profile changed. Review again"
                );
            }
            self.check_destination(l, id)
        };
        if self.driver {
            check_switch(l)?;
            standalone(l, s, self.short_mode)?;
        }
        if id != self.active {
            check_switch(l)?;
            ensure!(
                profile_mode(l, s)? == (false, self.short_mode),
                "Device mode changed during review"
            );
            l.switch_slot_on(s.tx, id, active, "Active profile")?;
        }
        let now = inspect(l)?;
        ensure!(
            !now.driver
                && now.short_mode == self.short_mode
                && now.active == id
                && now.padded_directory == self.padded_directory
                && now.receiver == self.receiver
                && now.slots == self.slots
                && now.identities == self.identities,
            "Unexpected slot after switching"
        );
        Ok(now)
    }

    fn create(&self, l: &mut Link, id: u8, name: &str) -> Result<Inventory> {
        let s = supported(l)?;
        ensure!(
            !s.controller() && (2..=s.slots).contains(&id) && !self.slots.contains_key(&id),
            "Choose an empty device slot"
        );
        let data = onboard_meta::new_header(name)?;
        let mut expected = self.slots.keys().copied().collect::<Vec<_>>();
        expected.push(id);
        expected.sort_unstable();
        self.recheck(l)?;
        // The review reads every named profile after listing the slots.
        // Another editor can claim the destination during those reads.
        ensure!(
            profile_mode(l, s)? == (self.driver, self.short_mode),
            "Device mode changed during review"
        );
        let current = directory(l, s)?;
        ensure!(
            current.occupied.iter().eq(self.slots.keys())
                && current.padded == self.padded_directory,
            "Device profiles changed. Review again"
        );
        self.check(l)?;
        // A missing reply can still leave an allocated slot. Use the same
        // inspection guidance as the dedicated editor. Never replay creation.
        l.request(s.tx, 5, 2, 1, &[id]).with_context(|| {
            format!("Could not confirm creation. Inspect onboard slot {id} before retrying")
        })?;
        let write = (|| -> Result<Inventory> {
            l.confirm(|l| Ok(occupied(l, s)? == expected), "Onboard slot creation")?;
            for (i, part) in data.chunks(64).enumerate() {
                // Allocation confirmed the first page's directory. An earlier
                // page can outlast another change to the set of occupied slots.
                if i != 0 {
                    ensure!(
                        occupied(l, s)? == expected,
                        "Device profiles changed. Review again"
                    );
                }
                self.check(l)?;
                let mut packet = vec![id, 0, (i * 64) as u8, 0, 250];
                packet.extend_from_slice(part);
                l.request(s.tx, 5, 8, packet.len() as u8, &packet)?;
            }
            ensure!(
                l.read_profile_header(s.tx, id)? == data,
                "Could not verify profile metadata"
            );
            let now = inspect(l)?;
            ensure!(
                now.active == self.active
                    && now.driver == self.driver
                    && now.short_mode == self.short_mode
                    && now.slots.keys().copied().eq(expected)
                    && now.slots.get(&id).is_some_and(|v| v == name)
                    && now
                        .identities
                        .get(&id)
                        .is_some_and(|guid| guid[..] == data[..16])
                    && self
                        .slots
                        .iter()
                        .all(|(i, label)| now.slots.get(i) == Some(label)
                            && self.identities.get(i) == now.identities.get(i)),
                "Unexpected profile after creation"
            );
            Ok(now)
        })();
        write.with_context(|| {
            format!("Onboard slot {id} may be incomplete. Inspect it before retrying")
        })
    }
}

fn standalone(l: &mut Link, s: Spec, short: bool) -> Result<()> {
    ensure!(
        !s.controller() && profile_mode(l, s)? == (true, short),
        "Device mode changed during review"
    );
    l.request(s.tx, 0, 4, 2, &[0, 0])?;
    l.confirm(
        |l| Ok(profile_mode(l, s)? == (false, short)),
        "Standalone mode",
    )
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Source {
    pub pid: u16,
    pub dial: Option<u8>,
    pub tuning: analog::Options,
    pub name: String,
    pub layers: Layers,
    pub settings: BTreeMap<String, Value>,
    pub macros: Vec<Sequence>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Review {
    pub source: Source,
    pub slot: u8,
    pub inventory: Inventory,
    pub settings: onboard_settings::Plan,
    pub dial: Option<knob::Plan>,
    pub tuning: analog::Plan,
    address: Option<keymap::Address>,
    pub skipped: Vec<String>,
    bank: Option<inputs::FunctionBank>,
    keys: buttons::StoredKeys,
    uploads: macros::Plan,
}

impl Review {
    pub fn keymap(&self) -> Option<u8> {
        self.address.map(|a| a.active)
    }
    pub fn includes_key(&self, input: &crate::product::Input, shift: bool) -> bool {
        let p = &PRODUCTS[&self.source.pid];
        self.source.layers[usize::from(shift)].contains_key(&input.id)
            && inputs::route(p, input).is_none()
            && !self.bank.is_some_and(|f| f.hidden(p, input, shift))
            && self.keys.includes(input, shift)
    }
    pub fn restores_cycle(&self) -> bool {
        self.keys.restores_cycle()
    }
    pub fn key_count(&self) -> usize {
        self.keys.len()
    }
    pub fn earlier_copies(&self, name: &str) -> &[u16] {
        self.uploads.retained.get(name).map_or(&[], Vec::as_slice)
    }
    pub fn missing(&self) -> impl Iterator<Item = &String> {
        self.uploads.missing()
    }
    fn read(l: &mut Link, source: Source, slot: u8) -> Result<Self> {
        Self::read_target(l, source, slot, false)
    }

    fn read_target(l: &mut Link, source: Source, slot: u8, temporary: bool) -> Result<Self> {
        let s = supported(l)?;
        ensure!(
            source.pid == l.pid && (1..=s.slots).contains(&slot),
            "Invalid destination for this profile"
        );
        ensure!(
            !source.name.trim().is_empty(),
            "Name the local profile first"
        );
        let bank = inputs::FunctionBank::read(l, &source)?;
        let (stored, mut skipped) = inputs::partition(&PRODUCTS[&source.pid], &source.layers, bank);
        skipped.extend(source.tuning.skipped.iter().cloned());
        buttons::validate_stored(source.pid, &stored)?;
        let inventory = inspect(l)?;
        for a in stored
            .iter()
            .flat_map(|l| l.values())
            .filter(|a| a.binding.kind == crate::bindings::ActionKind::ProfileSlot)
        {
            ensure!(
                inventory
                    .slots
                    .contains_key(&u8::try_from(a.binding.value)?),
                "The button targets an empty profile slot"
            );
        }
        // Some keyboards ship with all slots occupied. Patch only fields
        // approved in the review and keep the existing slot name and UUID.
        let target = if inventory.slots.contains_key(&slot) {
            slot
        } else {
            ensure!(!s.controller(), "Controller preset unavailable");
            onboard_meta::new_header(&source.name)?;
            // A blank slot has no address until created. Test the request
            // against the current one without writing to it.
            inventory.active
        };
        let address = keymap::Address::read(l, target)?;
        let (keys, tuning) = keymap::with_target(l, address, temporary, |l| {
            let mut keys = buttons::review_profile(l, s.tx, target, &stored, Some(&mut skipped))?;
            let tuning = source.tuning.review(l, target)?;
            tuning.expect_press(&mut keys)?;
            Ok((keys, tuning))
        })?;
        let dial = knob::review(l, target, source.dial)?;
        let settings = onboard_settings::review(l, target, &source.settings)?;
        let empty = settings.len() + keys.len() + tuning.included().len() == 0 && dial.is_none();
        if empty && !skipped.is_empty() {
            bail!("Nothing to store. Kept locally:\n{}", skipped.join("\n"));
        }
        ensure!(
            !empty,
            "Save a supported assignment or profile setting locally first. Live effects and device-wide options are separate."
        );
        let uploads = macros::Plan::review(l, keys.macro_names(), &source.macros)?;
        inventory.check(l)?;
        Ok(Self {
            source,
            slot,
            inventory,
            settings,
            dial,
            tuning,
            address,
            bank,
            skipped,
            keys,
            uploads,
        })
    }

    #[cfg(any(test, feature = "test-support"))]
    fn store(&self, l: &mut Link) -> Result<Inventory> {
        self.store_managed(l, None)
    }

    fn store_managed(&self, l: &mut Link, revoked: Option<&Arc<AtomicBool>>) -> Result<Inventory> {
        let lighting = revoked.filter(|_| self.settings.has_lighting());
        let check_lighting = || -> Result<()> {
            ensure!(
                !lighting.is_some_and(|flag| flag.load(Ordering::Acquire)),
                super::scenes::MANAGEMENT_DISABLED
            );
            Ok(())
        };
        check_lighting()?;
        let temporary = self.address.is_some_and(|a| a.temporary());
        if let Some(map) = self.address {
            self.inventory.recheck(l)?;
            let target = if self.inventory.slots.contains_key(&self.slot) {
                self.slot
            } else {
                self.inventory.active
            };
            ensure!(
                keymap::Address::read(l, target)? == Some(map),
                "Keymap changed since review"
            );
        }
        let current = Self::read_target(l, self.source.clone(), self.slot, temporary)?;
        ensure!(
            *self == current,
            "The device changed after review. Read the profiles again."
        );
        check_lighting()?;
        let plan = if self.inventory.slots.contains_key(&self.slot) {
            current
        } else {
            let created = self.inventory.create(l, self.slot, &self.source.name)?;
            let mut approved = self.source.clone();
            self.settings.restrict_projection(&mut approved.settings);
            let fresh = Self::read_target(l, approved, self.slot, temporary)?;
            ensure!(
                created == fresh.inventory
                    && self.settings.same_scope(&fresh.settings)
                    && self.tuning.same_scope(&fresh.tuning)
                    && self.keymap() == fresh.keymap()
                    && match (&self.dial, &fresh.dial) {
                        (None, None) => true,
                        (Some(a), Some(b)) => a.same_scope(b),
                        _ => false,
                    }
                    && self.bank == fresh.bank
                    && self.keys.same_scope(&fresh.keys)
                    && self.uploads == fresh.uploads,
                "New slot does not match the review. Read it again."
            );
            fresh
        };
        let inv = &plan.inventory;
        let destination = |l: &mut Link| inv.check_destination(l, plan.slot);
        inv.recheck(l)?;
        check_lighting()?;
        // resolve_checked checks the active selector after this callback.
        let ids = plan
            .uploads
            .resolve_checked(l, inv, |l| inv.check_identity(l, plan.slot))?;
        if !ids.is_empty() {
            let verified = macros::Plan::review(l, plan.keys.macro_names(), &plan.source.macros)?;
            ensure!(
                verified.matches(&ids),
                "Could not verify all onboard macros"
            );
        }
        inv.recheck(l)?;
        check_lighting()?;
        onboard_settings::store_managed(l, &plan.settings, lighting, destination)?;
        if let Some(dial) = &plan.dial {
            dial.commit(l, destination)?;
        }
        keymap::with_target(l, plan.address, temporary, |l| {
            let guard = |l: &mut Link| {
                destination(l)?;
                if let Some(bank) = plan.bank {
                    bank.check(l)?;
                }
                keymap::check(l, plan.address)
            };
            plan.tuning.commit(l, guard)?;
            plan.keys.commit(l, &ids, guard)
        })?;
        inv.recheck(l)?;
        let s = supported(l)?;
        if inv.driver {
            standalone(l, s, inv.short_mode)?;
        }
        let now = inspect(l)?;
        ensure!(
            !now.driver
                && now.short_mode == inv.short_mode
                && now.slots == inv.slots
                && now.padded_directory == inv.padded_directory
                && now.identities == inv.identities
                && now.receiver == inv.receiver,
            "Profile inventory changed during storage"
        );
        Ok(now)
    }
}

pub enum Request {
    Inspect(u16),
    Export(Inventory, u8),
    Keymaps(Inventory, Option<(keymap::Maps, u8)>),
    Thumbstick(u16, Option<(joystick::State, u8)>),
    Review(Box<Source>, u8, bool),
    Store(Box<Review>),
    Activate(Inventory, u8),
}
impl Request {
    pub fn pid(&self) -> u16 {
        match self {
            Self::Inspect(pid) | Self::Thumbstick(pid, _) => *pid,
            Self::Review(source, ..) => source.pid,
            Self::Store(plan) => plan.source.pid,
            Self::Activate(inv, _) | Self::Export(inv, _) | Self::Keymaps(inv, _) => inv.pid,
        }
    }
}
pub enum Response {
    Inventory(Inventory),
    Exported(Inventory, Box<crate::model::Library>, Vec<String>),
    Keymaps(Inventory, keymap::Maps, bool),
    Thumbstick(joystick::State),
    Preview(Box<Review>),
    Stored {
        inventory: Inventory,
        name: String,
        slot: u8,
        keymap: Option<u8>,
        partial: bool,
    },
    Switched(Inventory),
}

pub fn bluetooth(pid: u16) -> bool {
    super::ble::supports_profiles(pid)
}

/// Whether a previously read bank has enough identity for an automatic
/// selection. Bluetooth reports numbers and fixed controller presets may
/// have no UUID. An erased USB profile header is never a numbered preset.
pub fn can_reselect(pid: u16, slot: &crate::model::Slot) -> bool {
    slot.identifies_bank()
        || (slot.id != 0
            && slot.identity.is_none()
            && (bluetooth(pid) || spec(pid).is_some_and(|s| s.controller())))
}

fn wireless_inventory(pid: u16, capacity: u8, active: u8, ids: Vec<u8>) -> Result<Inventory> {
    let slots = ids
        .iter()
        .map(|&id| (id, format!("Profile {id}")))
        .collect::<BTreeMap<_, _>>();
    ensure!(
        capacity == MODELS[&PRODUCTS[&pid].model].slots
            && slots.contains_key(&active)
            && slots.len() == ids.len()
            && ids.iter().all(|id| (1..=capacity).contains(id)),
        "Invalid Bluetooth profile list"
    );
    Ok(Inventory {
        pid,
        capacity,
        active,
        slots,
        driver: false,
        short_mode: false,
        padded_directory: None,
        identities: BTreeMap::new(),
        receiver: None,
    })
}

fn wireless(pid: u16, request: Request) -> Result<Response> {
    let read = || {
        let (capacity, active, ids) = super::ble::profiles(pid)?;
        wireless_inventory(pid, capacity, active, ids)
    };
    match request {
        Request::Inspect(_) => Ok(Response::Inventory(read()?)),
        Request::Activate(inv, id) => {
            // Manual activation also needs a single subscription until
            // the inventory after activation has been verified.
            let _connection = super::ble::profile_connection(pid)?;
            // Compare the same fresh snapshot used to authorize the write.
            super::ble::activate_profile(pid, id, |capacity, active, ids| {
                ensure!(
                    inv == wireless_inventory(pid, capacity, active, ids)?,
                    "Bluetooth profiles changed. Refresh and retry."
                );
                Ok(())
            })?;
            let now = read()?;
            ensure!(
                now.active == id && now.slots == inv.slots,
                "Bluetooth profile switch not confirmed"
            );
            Ok(Response::Switched(now))
        }
        _ => bail!("Use USB or the receiver to store a profile."),
    }
}

impl super::Session {
    pub fn observed(&self) -> Option<(u16, u8)> {
        Some((self.0.as_ref()?.0.pid, self.2?))
    }
    /// Native Smart Dimming reads the profile header with the other
    /// controls. Reuse it on refresh without querying another bank or mode.
    pub fn observed_panel(&self) -> Option<(u16, u8, Option<crate::model::Slot>)> {
        let (pid, slot) = self.observed()?;
        Some((pid, slot, self.3.as_ref().map(|r| r.key.clone())))
    }
    pub fn observed_key(&mut self) -> Option<crate::model::Slot> {
        if let Some(super::SpecialSession::Bluetooth(s)) = &self.1 {
            let (capacity, active, ids) = s.profile_directory().ok()?;
            return wireless_inventory(s.pid, capacity, active, ids)
                .ok()?
                .key(active)
                .ok();
        }
        let (_, slot) = self.observed()?;
        active_key(&mut self.0.as_mut()?.0, slot)
            .ok()
            .map(|(key, _)| key)
    }
    /// Live mouse controls use selector zero and do not switch device mode.
    /// Keep the active slot and its identity verified without requiring an
    /// unrelated mode GET (which some receiver routes do not implement).
    pub fn observed_control_key(&mut self) -> Option<crate::model::Slot> {
        let (pid, slot) = self.observed()?;
        if PRODUCTS.get(&pid).is_some_and(|p| p.family == "Mouse") {
            polling_key(&mut self.0.as_mut()?.0, slot).ok()
        } else {
            self.observed_key()
        }
    }
    pub fn physical_switch(&mut self) -> Option<(u16, u8)> {
        let (pid, slot) = self.observed()?;
        let current = active(&mut self.0.as_mut()?.0).ok()?;
        if slot == current {
            return None;
        }
        self.invalidate_controls();
        self.2 = Some(current);
        Some((pid, current))
    }
    /// Keep monitoring the profile while discarding authorizations for
    /// rows that no longer belong to the panel shown by the editor.
    pub fn invalidate_controls(&mut self) {
        if let Some((_, allowed)) = &mut self.0 {
            allowed.clear();
        }
        self.3 = None;
    }
    pub fn memory(
        &mut self,
        routes: &crate::pairing::radio::Routes,
        request: Request,
    ) -> Result<Response> {
        self.memory_with_lighting(routes, request, None)
    }

    /// Keep the worker's original lighting permission through a stored
    /// profile's final writes without interrupting macro or keymap cleanup.
    pub fn memory_with_lighting(
        &mut self,
        routes: &crate::pairing::radio::Routes,
        request: Request,
        revoked: Option<&Arc<AtomicBool>>,
    ) -> Result<Response> {
        let pid = request.pid();
        if bluetooth(pid) {
            *self = Self::default();
            return wireless(pid, request);
        }
        ensure!(spec(pid).is_some(), "Unsupported profile route");
        // A preview never shares a write handle with a previous review.
        *self = Self::default();
        let mut link = crate::pairing::radio::controls(pid, routes)?;
        let l = &mut link;
        let response = match request {
            Request::Thumbstick(_, change) => {
                let state = match change {
                    Some((state, mode)) => state.apply(l, mode)?,
                    None => joystick::read(l)?,
                };
                Response::Thumbstick(state)
            }
            Request::Inspect(_) => Response::Inventory(inspect(l)?),
            Request::Export(inv, slot) => {
                let (library, warnings) = inv.export(l, slot)?;
                Response::Exported(inv, Box::new(library), warnings)
            }
            Request::Keymaps(inv, change) => {
                ensure!(pid == joystick::PID, "Unsupported keypad");
                inv.recheck(l)?;
                let maps = match &change {
                    Some((before, id)) => {
                        ensure!(
                            !inv.driver && inv.active == before.slot,
                            "Select the active standalone profile"
                        );
                        before.switch(l, *id)?
                    }
                    None => keymap::Maps::read(l, inv.active)?,
                };
                inv.recheck(l)?;
                Response::Keymaps(inv, maps, change.is_some())
            }
            Request::Review(source, id, temporary) => {
                let review = if temporary {
                    Review::read_target(l, *source, id, true)?
                } else {
                    Review::read(l, *source, id)?
                };
                Response::Preview(Box::new(review))
            }
            Request::Store(plan) => {
                let now = plan
                    .store_managed(l, revoked)
                    .context("Profile storage could not be verified. Partial changes may remain. Refresh before retrying")?;
                Response::Stored {
                    inventory: now,
                    slot: plan.slot,
                    keymap: plan.keymap(),
                    partial: !plan.skipped.is_empty() || !plan.settings.skipped.is_empty(),
                    name: plan.source.name,
                }
            }
            Request::Activate(inv, id) => match inv.activate(l, id) {
                Ok(now) => Response::Switched(now),
                Err(error) => {
                    // A failed confirmation may have left another slot
                    // active. Keep only the read-only switch monitor. Its
                    // next successful read can invalidate the old overlay.
                    self.2 = (inv.capacity > 1).then_some(inv.active);
                    self.0 = Some((link, Vec::new()));
                    return Err(error);
                }
            },
        };
        let inventory = match &response {
            Response::Inventory(inv)
            | Response::Exported(inv, ..)
            | Response::Switched(inv)
            | Response::Stored { inventory: inv, .. }
            | Response::Keymaps(inv, ..) => inv,
            Response::Preview(plan) => &plan.inventory,
            Response::Thumbstick(_) => {
                self.2 = baseline(l)?;
                self.0 = Some((link, Vec::new()));
                return Ok(response);
            }
        };
        self.2 = (inventory.capacity > 1).then_some(inventory.active);
        self.0 = Some((link, Vec::new()));
        Ok(response)
    }
}
