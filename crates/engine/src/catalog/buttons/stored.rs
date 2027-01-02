//! Stored mappings use ten-byte reports. Each edit names a physical input,
//! a nonzero slot and a layer. Read the other layer too, even for a single edit.
use super::{ActionKind, Control, Link, PRODUCTS, Product, mouse_id, mouse_inventory};
use crate::{
    catalog::onboard::{ResolvedMacro, Spec, spec},
    product::{Assignment, Input, Layers},
};
use anyhow::{Context, Result, bail, ensure};
use std::collections::{BTreeMap, BTreeSet};

mod cycle;
mod diagnostic;
pub(super) mod keyboard;
mod slot;
pub use slot::SlotEdit;
pub(super) use slot::device as mouse_identity;
mod snapshot;
pub(crate) use snapshot::snapshot_keys;
#[cfg(test)]
mod tests;

const MOUSE: u8 = 0x0c;
const KEY: u8 = 0x0d;
const ANALOG: u8 = 0x12;
const TRINITY: u16 = 0x0067;

mod selectors;
use selectors::paired as paired_selectors;

/// Without an independent layer echo, equal actions cannot demonstrate
/// that the device honors the selector. A length-byte difference alone
/// does not distinguish functions. Apply the same rule before each SET.
pub(super) fn distinct(id: u8, a: [u8; 7], b: [u8; 7]) -> Result<()> {
    ensure!(
        super::key_action(a) != super::key_action(b),
        selectors::indistinguishable(id)
    );
    Ok(())
}

fn fixed_selector(link: &Link, slot: u8, layers: &[Record]) -> bool {
    paired_selectors(link, slot) && matches!(layers, [a, b] if a.reported == b.reported)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Route {
    pid: u16,
    tx: u8,
    op: u8,
    controller: bool,
}

impl Route {
    fn new(p: &Product, s: Spec) -> Result<Self> {
        let controller = matches!(s.protocol, "sage" | "sagepc");
        let op = match (s.protocol, p.family) {
            ("rz25", "Mouse") | ("sage" | "sagepc", "Gamepad") => MOUSE,
            // Generation 3 analog models use regular digital assignments.
            ("rz25", "Keyboard")
                if s.feature("analogKeyboard") && !s.feature("analogKeyboardV3") =>
            {
                ANALOG
            }
            ("rz25" | "oled", "Keyboard" | "Keypad") => KEY,
            _ => bail!("Unsupported key layout"),
        };
        Ok(Self {
            pid: p.pid,
            tx: s.tx,
            op,
            controller,
        })
    }

    fn fits(self, action: &[u8; 7]) -> bool {
        // The two thresholds precede the function and length in a 10-byte report.
        self.op != ANALOG || action[1] <= 3
    }

    fn check(self, link: &Link, tx: u8) -> Result<()> {
        ensure!(
            link.pid == self.pid && tx == self.tx,
            "Device route changed"
        );
        Ok(())
    }

    // Sage encodes media usages little-endian. Use the same conversion
    // when serializing a binding and when reading it into a portable file.
    fn media_order(self, action: &mut [u8; 7]) {
        if self.controller && action[0] == 10 {
            action.swap(2, 3);
        }
    }

    fn inventory(self, link: &mut Link) -> Result<BTreeSet<u8>> {
        if self.op == MOUSE && !self.controller {
            return Ok(mouse_inventory(link, self.tx)?.into_iter().collect());
        }
        // The keyboard engine builds its firmware list from normal-mode
        // input IDs. Include read-only keys when scanning for references.
        let p = &PRODUCTS[&self.pid];
        let s = *spec(self.pid).context("Unknown device route")?;
        let ids = p
            .layout()
            .buttons
            .iter()
            .filter_map(|b| physical(p, s, b))
            .collect::<BTreeSet<_>>();
        ensure!(!ids.is_empty(), "No firmware key inventory");
        Ok(ids)
    }

    fn read(self, link: &mut Link, address: [u8; 3]) -> Result<Record> {
        self.repeated(address, false, &mut |address| {
            self.sample(link, address).map(|(_, v)| v)
        })
    }

    fn sample(self, link: &mut Link, address: [u8; 3]) -> Result<(u8, Record)> {
        // rzDevice25._getTransactionId cycles through 0..30. Fresh IDs
        // distinguish successive replies even when the mode byte is fixed.
        let paired = paired_selectors(link, address[0]);
        let tx = if self.pid == TRINITY || paired {
            crate::link::fresh_transaction()
        } else {
            self.tx
        };
        let reply = link.request(tx, 2, self.op | 0x80, 10, &address)?;
        let echo = &reply[..reply.len().min(3)];
        ensure!(
            reply.starts_with(&address[..2]) && matches!(reply.get(2), Some(0 | 1)),
            "Incorrect profile, input or layer echo. Expected {address:?}, got {echo:?} ({} bytes)",
            reply.len()
        );
        if self.pid == TRINITY || paired || reply[2] != address[2] {
            ensure!(reply.len() == 10, "Invalid assignment size");
        }
        let body = reply.get(3..10).context("Short assignment reply")?;
        let mut thresholds = [0; 2];
        let data = if self.op == ANALOG {
            thresholds.copy_from_slice(&body[..2]);
            &body[2..]
        } else {
            body
        };
        ensure!(
            data[1] as usize <= data.len() - 2,
            "Invalid assignment length"
        );
        let mut action = [0; 7];
        action[..data.len()].copy_from_slice(data);
        Ok((
            tx,
            Record {
                reported: reply[2],
                thresholds,
                action,
            },
        ))
    }

    fn repeated(
        self,
        address: [u8; 3],
        paired: bool,
        sample: &mut impl FnMut([u8; 3]) -> Result<Record>,
    ) -> Result<Record> {
        let mut first = None;
        let mut consecutive = 0;
        let mut siblings = 0;
        let mut fixed = None;
        loop {
            let record = sample(address)?;
            if record.reported != address[2] {
                // A late reply must not count towards either matching read.
                // Three identical wrong echoes can only be evaluated as part
                // of a pair, never as a verified standalone address.
                if self.op == MOUSE && !self.controller && siblings < 2 {
                    fixed = if siblings == 0 {
                        Some(record)
                    } else {
                        fixed.filter(|r| *r == record)
                    };
                    siblings += 1;
                    consecutive = 0;
                    continue;
                }
                ensure!(
                    paired && first.is_none() && fixed == Some(record),
                    "Incorrect layer echo for {address:?}. Got layer {}",
                    record.reported
                );
                return Ok(record);
            }
            ensure!(
                first.is_none_or(|previous| record == previous),
                "Inconsistent assignment reads"
            );
            consecutive += 1;
            if consecutive == 2 {
                return Ok(record);
            }
            first = Some(record);
        }
    }

    fn has_shift(self, id: u8) -> bool {
        // Sage/SagePC has only a normal layer. Some keyboards reserve the
        // shifted navigation block for built-in profile shortcuts and omit
        // those addresses from both the read and write lists.
        !(self.controller
            || (matches!(PRODUCTS[&self.pid].model, 678 | 679 | 719 | 720)
                && matches!(id, 75 | 76 | 80 | 81 | 85 | 86)))
    }

    fn layers(self, link: &mut Link, slot: u8, id: u8) -> Result<Vec<Record>> {
        selectors::BankCheck::default().read(self, link, slot, id)
    }

    fn observe_layers(
        self,
        link: &mut Link,
        slot: u8,
        id: u8,
        mut observe: impl FnMut(u8, u8, Record) -> Result<()>,
    ) -> Result<Vec<Record>> {
        // The mouse storage engine indexes the action by the
        // requested layer. Firmware can echo one mode for both requests
        // (#13, #17, #53). A single inverted response is never sufficient.
        let paired_mouse = paired_selectors(link, slot);
        let require_distinct = paired_mouse && !selectors::bank_proof(link, slot);
        let paired = (self.pid == TRINITY && slot != 0) || paired_mouse;
        let v2 = selectors::v2(link);
        let mut sample = |address: [u8; 3]| {
            let (tx, value) = self.sample(link, address)?;
            observe(tx, address[2], value)?;
            Ok(value)
        };
        let records = (0..=u8::from(self.has_shift(id)))
            .map(|layer| self.repeated([slot, id, layer], paired, &mut sample))
            .collect::<Result<Vec<_>>>()?;
        if let [normal, shifted] = records.as_slice()
            && (normal.reported != 0 || shifted.reported != 1)
        {
            ensure!(
                paired && normal.reported == shifted.reported,
                "Inverted layer replies for input {id} in slot {slot}"
            );
            if require_distinct {
                distinct(id, normal.action, shifted.action)?;
            }
            // Each action and the common mode must survive a reverse pass.
            // No SET, mode change or slot activation is needed to check it.
            for layer in [1, 0] {
                let reverse = sample([slot, id, layer])?;
                let expected = records[layer as usize];
                if reverse == expected {
                    continue;
                }
                ensure!(
                    v2 && selectors::confirm_reverse(
                        self.pid,
                        id,
                        layer,
                        [*normal, *shifted],
                        reverse,
                        |i| { sample([slot, id, i]) }
                    )?,
                    "Unstable layer replies for input {id} in slot {slot}"
                );
                // The fresh pass already ended with HyperShift then Standard.
                // A second Standard read would have no preceding sibling.
                break;
            }
        }
        Ok(records)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Record {
    // Part of the before-write comparison, never the SET destination.
    reported: u8,
    thresholds: [u8; 2],
    action: [u8; 7],
}

impl Record {
    fn same_payload(self, other: Self) -> bool {
        self.thresholds == other.thresholds && self.action == other.action
    }
    // Firmware can echo a different length for the same function and data.
    fn matches(self, other: Self) -> bool {
        self.thresholds == other.thresholds
            && self.action[0] == other.action[0]
            && self.action[2..] == other.action[2..]
    }

    fn packet(self, op: u8, address: [u8; 3]) -> [u8; 10] {
        let mut args = [0; 10];
        args[..3].copy_from_slice(&address);
        if op == ANALOG {
            args[3..5].copy_from_slice(&self.thresholds);
            args[5..].copy_from_slice(&self.action[..5]);
        } else {
            args[3..].copy_from_slice(&self.action);
        }
        args
    }
}

pub(super) fn physical(p: &Product, s: Spec, b: &Input) -> Option<u8> {
    if s.feature(&format!("omit_{}", b.input)) {
        return None;
    }
    match p.family {
        "Mouse" => mouse_id(p, &b.input, &b.view),
        "Keyboard" | "Keypad" => keyboard::id(p.model, &b.input),
        "Gamepad" => match b.input.as_str() {
            "BUTTON_M1" => Some(16),
            "BUTTON_M2" => Some(17),
            "BUTTON_M3" => Some(18),
            "BUTTON_M4" => Some(19),
            "BUTTON_M5" => Some(20),
            "BUTTON_M6" => Some(21),
            "SHARE_BUTTON" => Some(61),
            _ => None,
        },
        _ => None,
    }
}

pub(super) fn supported(p: &Product, s: Spec, key: &str, a: &Assignment) -> bool {
    use ActionKind::*;
    let v = a.binding.value;
    match a.binding.kind {
        Disabled => s.feature("disableGroup"),
        Shortcut | TurboKey => s.feature("keyboardGroup"),
        Mouse | TurboMouse | DoubleClick => s.feature("mouseGroup"),
        HyperShift => s.feature("hyperShiftGroup"),
        MacroHeld | MacroToggle | MacroRepeat => s.allows_macro_bindings(),
        Media => {
            s.feature("multimediaGroup")
                && (!s.feature("MuteVolume")
                    || matches!(v, 0xe2 | 0xe9 | 0xea | 0xcd | 0xb5 | 0xb6))
        }
        Dpi => match v {
            1 => s.feature("DPI_Up"),
            2 => s.feature("DPI_Down"),
            6 => s.feature("DPI_CycleUp"),
            7 => s.feature("DPI_CycleDown"),
            _ => false,
        },
        DpiClutch => {
            s.feature("DPI_Clutch")
                && p.controls
                    .iter()
                    .any(|c| matches!(c, Control::Dpi { max,.. } if v<=*max))
        }
        Profile => s.permits(v),
        ProfileSlot => s.navigation.contains('S') && (1..=u16::from(s.slots)).contains(&v),
        WheelMode | Controller | ScrollStage => {
            crate::product::defaults::allows_extra(p, key, false, &a.binding)
        }
        Perfect180 | NativeDefault | LocalKeymap | MacroQueue | DpiStage | SavedSetting => false,
    }
}

/// Width only. A local switch does not consume a stored action. The full
/// planner still validates addresses, layers, macro IDs and action contents.
pub fn exceeds_payload(p: &Product, b: &Input, binding: &super::Binding) -> bool {
    let Some(&s) = spec(p.pid) else { return false };
    Route::new(p, s).is_ok_and(|route| {
        binding.encode().is_ok_and(|a| !route.fits(&a))
            && crate::catalog::onboard::inputs::route(p, b).is_none()
            && super::stored_address(p, b).is_some()
    })
}

type Changes = BTreeMap<u8, [Option<Assignment>; 2]>;
fn plan(pid: u16, layers: &Layers) -> Result<(Route, Changes)> {
    let p = PRODUCTS.get(&pid).context("Unknown device")?;
    let s = *spec(pid).context("No onboard mapping capability")?;
    let route = Route::new(p, s)?;
    let mut edits = Changes::new();
    for (layer, entries) in layers.iter().enumerate() {
        for (key, a) in entries {
            let b = p
                .layout()
                .buttons
                .iter()
                .find(|b| b.id == *key)
                .with_context(|| format!("Unknown device input {key}"))?;
            ensure!(b.editable(p), "{} is protected", b.label);
            let id = physical(p, s, b)
                .with_context(|| format!("{} has no stored mapping address", b.label))?;
            if layer == 1 {
                ensure!(
                    route.has_shift(id)
                        && s.feature("hyperShiftGroup")
                        && (b.layer_editable(p, true)
                            || crate::product::function_row::alternate(p, b)
                                && p.controls.iter().any(|c| matches!(
                                    c,
                                    super::Control::FunctionRow { selector: None, .. }
                                ))),
                    "{} has no editable onboard HyperShift layer",
                    b.label
                );
            }
            ensure!(
                !(a.binding.kind.is_macro() && b.requires_macro_shortcut(p)),
                "Review the desktop macro on {} in Customize and save its shortcut before writing this profile",
                b.label
            );
            ensure!(
                if matches!(
                    a.binding.kind,
                    ActionKind::NativeDefault | ActionKind::Perfect180
                ) {
                    crate::product::defaults::allows_extra(p, &b.id, layer == 1, &a.binding)
                } else {
                    supported(p, s, key, a)
                },
                "{} cannot store {} on {}",
                p.name,
                a.binding.kind.label(),
                b.label
            );
            let mut binding = a.binding.clone();
            if binding.kind.is_macro() {
                ensure!(
                    binding.value == 0
                        && binding.count > 0
                        && a.name.as_deref().is_some_and(|v| !v.trim().is_empty()),
                    "Choose a named local macro for {}",
                    b.label
                );
                // Validate the packet width without trusting a saved device ID.
                binding.value = 1;
            } else {
                ensure!(a.name.is_none(), "Unexpected macro on {}", b.label);
            }
            let action = binding.encode()?;
            ensure!(
                route.fits(&action),
                "{} exceeds the analog assignment payload",
                b.label
            );
            ensure!(
                edits.entry(id).or_default()[layer]
                    .replace(a.clone())
                    .is_none(),
                "Duplicate firmware input {id}"
            );
        }
    }
    Ok((route, edits))
}

impl super::Target {
    // Slot zero uses the same selector as numbered slots. Never redirect
    // a live edit to a persistent slot because a read failed.
    fn live_route(self) -> Route {
        Route {
            pid: self.pid,
            tx: crate::model::MOUSE,
            op: MOUSE,
            controller: false,
        }
    }

    /// A plain read that echoes the requested layer is enough to display
    /// that button. Always recheck *both* layers for an edit or linked game.
    pub(super) fn inspect(self, link: &mut Link) -> Result<[u8; 7]> {
        if !selectors::bank_proof(link, 0) {
            return self.read(link);
        }
        let route = self.live_route();
        route.check(link, route.tx)?;
        let address = self.address();
        let sample = route.repeated(address, true, &mut |a| {
            route.sample(link, a).map(|(_, r)| r)
        })?;
        if sample.reported != address[2] {
            let pair = route.layers(link, 0, self.id)?;
            ensure!(
                pair[usize::from(self.shift)] == sample,
                "The mouse button changed"
            );
        }
        Ok(sample.action)
    }

    // A live profile often includes unchanged wheel tilts. The requested
    // layer must echo back and be stable in both directions. A match can
    // only skip work. It cannot claim ownership or authorize a SET.
    pub(super) fn unowned_change(self, link: &mut Link, next: [u8; 7]) -> Result<Option<[u8; 7]>> {
        if !selectors::bank_proof(link, 0) || self.turn_capable() {
            return self.read(link).map(Some);
        }
        let route = self.live_route();
        route.check(link, route.tx)?;
        let pair = route.observe_layers(link, 0, self.id, |_, _, _| Ok(()))?;
        let current = pair[usize::from(self.shift)];
        if current.reported == u8::from(self.shift)
            && super::key_action(current.action) == super::key_action(next)
        {
            return Ok(None);
        }
        ensure!(
            selectors::BankCheck::default().proven(route, link, 0, self.id, &pair)?,
            selectors::indistinguishable(self.id)
        );
        Ok(Some(current.action))
    }

    pub(super) fn check_live_pair(
        self,
        link: &mut Link,
        mode: u8,
        old: [u8; 7],
        sibling: [u8; 7],
        next: [u8; 7],
    ) -> Result<()> {
        let mut pair = [old, sibling].map(|action| Record {
            reported: mode,
            thresholds: [0; 2],
            action,
        });
        if self.shift {
            pair.swap(0, 1);
        }
        selectors::projected(
            self.live_route(),
            link,
            0,
            self.id,
            &pair,
            [next, sibling],
            &[],
        )
    }

    fn live_pair(self, link: &Link, pair: &[Record]) -> super::LiveReading {
        let layer = usize::from(self.shift);
        super::LiveReading {
            action: pair[layer].action,
            other: Some(pair[1 - layer].action),
            fixed_mode: fixed_selector(link, 0, pair).then_some(pair[0].reported),
        }
    }

    pub(super) fn same_live_pair(
        self,
        link: &mut Link,
        before: &super::LiveReading,
    ) -> Result<bool> {
        let route = self.live_route();
        route.check(link, route.tx)?;
        let pair = route.observe_layers(link, 0, self.id, |_, _, _| Ok(()))?;
        Ok(self.live_pair(link, &pair) == *before)
    }

    pub(super) fn live_read(self, link: &mut Link) -> Result<super::LiveReading> {
        let route = self.live_route();
        route.check(link, route.tx)?;
        if paired_selectors(link, 0) {
            let pair = route.layers(link, 0, self.id)?;
            Ok(self.live_pair(link, &pair))
        } else {
            Ok(super::LiveReading {
                action: route.read(link, self.address())?.action,
                other: None,
                fixed_mode: None,
            })
        }
    }

    pub(in crate::catalog) fn stored_action(self, link: &mut Link) -> Result<[u8; 7]> {
        let p = PRODUCTS.get(&self.pid).context("Unknown product")?;
        let route = Route::new(p, *spec(self.pid).context("No onboard profile route")?)?;
        route.check(link, crate::model::MOUSE)?;
        ensure!(
            route.op == MOUSE && !route.controller && (!self.shift || route.has_shift(self.id)),
            "Unsupported button layer"
        );
        Ok(route.read(link, [1, self.id, u8::from(self.shift)])?.action)
    }
}
pub fn validate_stored(pid: u16, layers: &Layers) -> Result<()> {
    plan(pid, layers).map(|_| ())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct StoredKeys {
    route: Route,
    slot: u8,
    edits: Changes,
    original: BTreeMap<u8, Vec<Record>>,
    restore_cycle: bool,
}

// A direct edit has no exclusion list. Require the entire request.
fn review_stored(link: &mut Link, tx: u8, slot: u8, layers: &Layers) -> Result<StoredKeys> {
    review_profile(link, tx, slot, layers, None)
}

pub(crate) fn review_profile(
    link: &mut Link,
    tx: u8,
    slot: u8,
    layers: &Layers,
    mut skipped: Option<&mut Vec<String>>,
) -> Result<StoredKeys> {
    let (route, mut edits) = plan(link.pid, layers)?;
    route.check(link, tx)?;
    let s = spec(link.pid).context("No profile storage")?;
    ensure!(
        (1..=s.slots).contains(&slot),
        "Invalid stored profile number"
    );
    let mut original = BTreeMap::new();
    let mut bank = selectors::BankCheck::default();
    let mut lost_differences = vec![];
    let mut restore_cycle = false;
    if !edits.is_empty() {
        let ids = route.inventory(link)?;
        for &id in edits.keys() {
            ensure!(
                ids.contains(&id),
                "Input {id} is unavailable on this device"
            );
            let checked =
                |err: anyhow::Error| err.context(format!("Cannot read input {id} in slot {slot}"));
            let pair = route
                .observe_layers(link, slot, id, |_, _, _| Ok(()))
                .map_err(checked)?;
            let choice = if skipped.is_some() {
                cycle::choice(link, slot, id, &pair, &edits[&id])
            } else {
                cycle::Choice::Ordinary
            };
            if choice == cycle::Choice::Restore {
                restore_cycle = true;
                original.insert(id, pair);
                continue;
            }
            if !bank.proven(route, link, slot, id, &pair).map_err(checked)? {
                // As on export, only a stable but unproven pair can be
                // excluded. A stale or malformed reply above still aborts.
                let warnings = skipped
                    .as_deref_mut()
                    .with_context(|| selectors::indistinguishable(id))?;
                let p = &PRODUCTS[&link.pid];
                let input = p
                    .layout()
                    .buttons
                    .iter()
                    .find(|input| {
                        physical(p, *s, input) == Some(id)
                            && layers.iter().any(|layer| layer.contains_key(&input.id))
                    })
                    .context("Unknown device input")?;
                match choice {
                    cycle::Choice::AlreadySet => warnings.push("Both replies already show Cycle up. The profile button will stay unchanged.".into()),
                    cycle::Choice::Suggest => warnings.push("To restore profile cycling on both layers, set the profile button to Cycle up on Standard and HyperShift, then review again.".into()),
                    _ => warnings.push(selectors::skipped(&input.label)),
                }
                continue;
            };
            if fixed_selector(link, slot, &pair) {
                // Verify intermediate states too. A first edit that would
                // hide its sibling cannot be confirmed before the second.
                let mut actions = [Some(pair[0].action), Some(pair[1].action)];
                for (layer, change) in edits[&id].iter().enumerate() {
                    let Some(a) = change else { continue };
                    // Named macro IDs are resolved later. Recheck at commit.
                    actions[layer] = if a.name.is_none() {
                        Some(a.binding.encode()?)
                    } else {
                        None
                    };
                    if let [Some(a), Some(b)] = actions {
                        selectors::projected(
                            route,
                            link,
                            slot,
                            id,
                            &pair,
                            [a, b],
                            &lost_differences,
                        )?;
                    }
                }
                // An earlier key can no longer be used as proof once
                // its two actions are the same. Do not approve a batch
                // whose edits depend on each other's old differences.
                if selectors::bank_proof(link, slot)
                    && !matches!(actions, [Some(a), Some(b)] if selectors::different(link.pid, id, a,b))
                {
                    lost_differences.push(id);
                }
            }
            original.insert(id, pair);
        }
        if edits.len() != original.len() {
            ensure!(
                route.inventory(link)? == ids,
                "Device changed. Review the profile again"
            );
            edits.retain(|id, _| original.contains_key(id));
        }
    }
    Ok(StoredKeys {
        route,
        slot,
        edits,
        original,
        restore_cycle,
    })
}

impl StoredKeys {
    /// A newly created slot has different baselines. It still needs exactly
    /// the same physical switches, layers and assignments as the review.
    pub(crate) fn same_scope(&self, other: &Self) -> bool {
        self.route == other.route
            && self.edits == other.edits
            && self.restore_cycle == other.restore_cycle
    }

    pub(crate) fn expect_thresholds(&mut self, prior: [u8; 5], after: [u8; 2]) -> Result<()> {
        let [slot, id, layer, press, release] = prior;
        ensure!(
            self.route.op == ANALOG && self.slot == slot && layer < 2,
            "Invalid switch assignment route"
        );
        if let Some(keys) = self.original.get_mut(&id) {
            let key = keys
                .get_mut(usize::from(layer))
                .context("Missing analog layer")?;
            ensure!(
                key.thresholds == [press, release],
                "Switch changed while reviewing assignments"
            );
            key.thresholds = after;
        }
        Ok(())
    }
    pub(crate) fn includes(&self, input: &Input, shift: bool) -> bool {
        let pid = self.route.pid;
        spec(pid)
            .and_then(|s| physical(&PRODUCTS[&pid], *s, input))
            .and_then(|id| self.edits.get(&id))
            .is_some_and(|a| a[usize::from(shift)].is_some())
    }

    pub(crate) fn len(&self) -> usize {
        self.edits.values().flatten().flatten().count()
    }

    pub(crate) fn macro_names(&self) -> Vec<String> {
        self.edits
            .values()
            .flatten()
            .flatten()
            .filter_map(|a| a.name.clone())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect()
    }

    pub(in crate::catalog) fn commit(
        &self,
        link: &mut Link,
        resolved: &BTreeMap<String, ResolvedMacro>,
        mut guard: impl FnMut(&mut Link) -> Result<()>,
    ) -> Result<()> {
        let route = self.route;
        route.check(link, route.tx)?;
        for name in self.macro_names() {
            ensure!(
                resolved.get(&name).is_some_and(|m| m.id != 0),
                "Missing verified macro “{name}”"
            );
        }
        for (&id, layers) in &self.edits {
            if self.restore_cycle && id == cycle::PROFILE_BUTTON {
                continue;
            }
            let mut expected = self.original[&id].clone();
            for (layer, a) in layers.iter().enumerate() {
                let Some(a) = a else { continue };
                let mut binding = a.binding.clone();
                let fixed = fixed_selector(link, self.slot, &expected);
                let named = a.name.as_ref().map(|name| resolved[name]);
                if let Some(m) = named {
                    // With a fixed echo either pair can require a bank scan.
                    // Use the ID for projection only until that scan finishes.
                    binding.value = if fixed { m.id } else { m.checked_id(link)? };
                }
                let mut next = Record {
                    action: binding.encode()?,
                    ..expected[layer]
                };
                route.media_order(&mut next.action);
                ensure!(
                    route.inventory(link)?.contains(&id),
                    "Input {id} disappeared"
                );
                ensure!(
                    route.layers(link, self.slot, id)? == expected,
                    "Input {id} changed after review"
                );
                let changed = !next.matches(expected[layer]);
                if fixed && changed {
                    selectors::projected(
                        route,
                        link,
                        self.slot,
                        id,
                        &expected,
                        [next.action, expected[1 - layer].action],
                        &[],
                    )?;
                }
                if let Some(m) = named.filter(|_| fixed) {
                    // Check even a matching numeric ID. After flash I/O
                    // repeat the exact proven pair without another bank scan.
                    m.checked_id(link)?;
                    ensure!(
                        route.inventory(link)?.contains(&id),
                        "Input {id} disappeared"
                    );
                    ensure!(
                        route.observe_layers(link, self.slot, id, |_, _, _| Ok(()))? == expected,
                        "Input {id} changed after review"
                    );
                }
                if !changed {
                    continue;
                }
                guard(link)?;
                let args = next.packet(route.op, [self.slot, id, layer as u8]);
                // Do not retry a write after a timeout. The next review reads
                // both layers before deciding which writes are still needed.
                link.request(route.tx, 2, route.op, 10, &args)
                    .with_context(|| {
                        format!("Input {id} write unconfirmed. Read the profile again")
                    })?;
                let mut observed = Vec::new();
                link.confirm(
                    |l| {
                        observed = route.layers(l, self.slot, id)?;
                        // A SET can change the mode byte on both replies.
                        // Every byte of the sibling action must stay intact.
                        Ok(next.matches(observed[layer])
                            && observed
                                .get(1 - layer)
                                .is_none_or(|other| other.same_payload(expected[1 - layer])))
                    },
                    &format!("Input {id} in slot {}", self.slot),
                )?;
                expected = observed;
            }
        }
        if self.restore_cycle {
            self.restore_profile_button(link, guard)?;
        }
        Ok(())
    }
}

/// Reserve even dangling macro IDs before allocating new macros. An unknown
/// function may reference storage that looks free in the macro directory.
pub(crate) fn reserved(link: &mut Link, tx: u8, slots: &[u8]) -> Result<BTreeSet<u16>> {
    Ok(macro_references(link, tx, slots)?.into_keys().collect())
}

pub(crate) fn macro_references(
    link: &mut Link,
    tx: u8,
    slots: &[u8],
) -> Result<BTreeMap<u16, BTreeSet<u8>>> {
    let p = PRODUCTS.get(&link.pid).context("Unknown device")?;
    let s = *spec(link.pid).context("No profile storage")?;
    let route = Route::new(p, s)?;
    route.check(link, tx)?;
    ensure!(s.feature("macroGroup"), "No stored macros on this device");
    let ids = route.inventory(link)?;
    let mut reserved = BTreeMap::<u16, BTreeSet<u8>>::new();
    for slot in std::iter::once(0).chain(slots.iter().copied().filter(|&slot| slot != 0)) {
        ensure!(slot <= s.slots, "Invalid profile number");
        for &id in &ids {
            // Include references from transient samples too. A free ID in
            // the directory might still have been used by a button. This
            // scan authorizes allocation only, never deletion.
            let verified = route.observe_layers(link, slot, id, |_, _, Record { action, .. }| {
                match action[0] {
                    // Macro IV is a sequence. It still stores its ID in
                    // the same first two bytes as the three editable modes.
                    3..=5 | 15 => {
                        let n = u16::from_be_bytes([action[2], action[3]]);
                        ensure!(
                            n != 0,
                            "Invalid macro reference on input {id} in slot {slot}"
                        );
                        reserved.entry(n).or_default().insert(slot);
                    }
                    // Known non-macro functions include keyboard-only media,
                    // lighting, controller, and system keys.
                    0..=2 | 6..=14 | 16..=18 | 21..=22 => (),
                    other => bail!(
                        "Cannot rule out a macro reference for function {other} on input {id} in slot {slot}"
                    ),
                }
                Ok(())
            })?;
            // A paired read can verify a remap while still being too
            // ambiguous to authorize a new macro allocation.
            if paired_selectors(link, slot) {
                ensure!(
                    verified
                        .iter()
                        .enumerate()
                        .all(|(i, r)| usize::from(r.reported) == i),
                    "Cannot verify macro references on input {id} in slot {slot}"
                );
            }
        }
    }
    ensure!(
        route.inventory(link)? == ids,
        "Input inventory changed during macro review"
    );
    Ok(reserved)
}

pub(crate) fn verify_key(link: &mut Link, slot: u8, id: u8, usage: u8) -> Result<()> {
    let p = PRODUCTS.get(&link.pid).context("Unknown keyboard")?;
    let s = *spec(link.pid).context("Unknown keyboard route")?;
    let route = Route::new(p, s)?;
    ensure!(
        matches!(route.op, KEY | ANALOG) && (1..=s.slots).contains(&slot),
        "No stored keyboard assignment"
    );
    let data = route.read(link, [slot, id, 0])?.action;
    let expected = crate::bindings::Binding {
        kind: ActionKind::Shortcut,
        value: usage.into(),
        mods: 0,
        ..Default::default()
    }
    .encode()?;
    ensure!(
        data[..4] == expected[..4],
        "The stored key for {} is different. Restore its standard keyboard action first.",
        crate::bindings::key_name(usage)
    );
    Ok(())
}
