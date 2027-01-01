//! Manual profile selection addresses physical switches and DPI in the live
//! bank. Focused games own only the Standard side keys approved for that link.
use super::{LiveRoute, Target, mouse_inventory, physical};
use crate::{
    bindings::{ActionKind, Binding, Sequence, key_action},
    catalog::{PRODUCTS, Product, onboard, sensitivity},
    link::Link,
    model::{MOUSE, Slot},
    pairing::radio,
    product::{AssignmentLabel, Input, Layers, Profiles, defaults},
};
use anyhow::{Context, Result, ensure};
use std::collections::BTreeMap;
mod manual;
mod reconnect;
mod upload;
pub use manual::{Applied, Suspended};
pub use reconnect::ConfirmedButton;
pub use upload::Activation;

pub(super) fn side_plate(pid: u16, id: u8) -> Option<u8> {
    if !matches!(pid, 0x67 | 0x8f | 0x90 | 0xa7 | 0xa8) {
        return None;
    }
    match id {
        4 | 5 => Some(2),
        64..=75 => Some(12),
        80..=86 if pid == 0x67 => Some(7),
        80..=85 => Some(6),
        _ => None,
    }
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(untagged)]
enum Output {
    // Keep the original serialized bytes for existing linked-game approvals.
    Encoded([u8; 7]),
    Macro {
        binding: Binding,
        sequence: Sequence,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
struct Key {
    id: u8,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    shift: bool,
    input: String,
    label: String,
    action: Output,
}
impl Key {
    // The ID is resolved against a verified existing body on this mouse.
    // Neither foreground activation nor a guarded return can upload it.
    fn report(
        &self,
        link: &mut Link,
        matched: &mut BTreeMap<String, onboard::ResolvedMacro>,
        review: Option<&onboard::MacroPlan>,
    ) -> Result<([u8; 7], Option<onboard::ResolvedMacro>)> {
        match &self.action {
            Output::Encoded(bytes) => Ok((*bytes, None)),
            Output::Macro { binding, sequence } => {
                let resolved = if let Some(&known) = matched.get(&sequence.name) {
                    known
                } else {
                    let found = super::onboard(link, sequence, review)
                        .context(Step::Macro)?
                        .context(Step::Macro)
                        .with_context(|| format!(
                            "“{}” needs an onboard copy. Save its button in Customize to review the upload.",
                            sequence.name
                        ))?;
                    matched.insert(sequence.name.clone(), found);
                    found
                };
                let report = Binding {
                    value: resolved.id,
                    ..binding.clone()
                }
                .encode()?;
                Ok((report, Some(resolved)))
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct Plan {
    pub pid: u16,
    plate: Option<u8>,
    keys: Vec<Key>,
    manual: Option<(String, Option<u8>)>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expected_key: Option<Slot>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dpi: Option<[u16; 2]>,
}

impl Plan {
    pub fn available(p: &Product) -> bool {
        p.family == "Mouse"
            && !p.dedicated()
            && (super::mouse_dpi(p).is_some()
                || sensitivity::Sensor::new(p.pid).is_some_and(|s| s.model == p.model))
    }
    pub fn covers(p: &Product, b: &Input) -> bool {
        !p.dedicated()
            && p.family == "Mouse"
            && matches!(
                super::mouse_id(p, &b.input, &b.view),
                Some(64..=75 | 80..=86)
            )
    }
    pub fn handles(&self, b: &Input) -> bool {
        self.keys.iter().any(|k| k.input == b.id)
    }
    pub fn key_count(&self) -> usize {
        self.keys.len()
    }
    pub fn labels(&self) -> Vec<String> {
        self.review_labels().map(|l| l.text).collect()
    }
    pub fn review_labels(&self) -> impl Iterator<Item = AssignmentLabel> + '_ {
        self.keys.iter().map(|k| {
            let label = if k.shift {
                format!("Hypershift + {}", k.label)
            } else {
                k.label.clone()
            };
            let literal = match &k.action {
                Output::Macro { .. } => true,
                Output::Encoded(report) => matches!(
                    ActionKind::from_report(report),
                    Some(ActionKind::Shortcut | ActionKind::TurboKey)
                ),
            };
            AssignmentLabel {
                text: label,
                literal,
            }
        })
    }
    pub fn selection(&self) -> Option<&str> {
        self.manual.as_ref().map(|(s, _)| s.as_str())
    }
    /// Only the live outputs belong to a local profile. On a new connection
    /// the worker checks the newly observed slot, plate and macro bodies
    /// again. Never reuse an old slot as authority for a live write.
    pub fn local_inputs(&self) -> impl serde::Serialize + '_ {
        (self.pid, self.plate, &self.keys, self.dpi)
    }
    /// Allow a single verified edit to advance an existing approval. A
    /// different profile, layer, plate or unrelated key must not ride along.
    pub fn revises(&self, old: &Self, button: Option<Target>) -> bool {
        if self.pid != old.pid || self.manual != old.manual || self.expected_key != old.expected_key
        {
            return false;
        }
        let Some(target) = button else {
            return self.dpi != old.dpi && self.keys == old.keys && self.plate == old.plate;
        };
        let other = |k: &&Key| k.id != target.id || k.shift != target.shift;
        target.pid == self.pid
            && self.dpi == old.dpi
            && self.keys != old.keys
            && self
                .keys
                .iter()
                .filter(other)
                .eq(old.keys.iter().filter(other))
            && (self.plate == old.plate || side_plate(target.pid, target.id).is_some())
    }
    pub fn for_profile(p: &Product, layers: &Layers, plate: Option<u8>) -> Result<Option<Self>> {
        Self::build(p, layers, plate, None, None)
    }
    pub fn manual(
        p: &Product,
        profiles: &Profiles,
        name: &str,
        plate: Option<u8>,
        slot: Option<u8>,
        macros: &[Sequence],
        replacing: bool,
    ) -> Result<Option<Self>> {
        let layers = profiles
            .entries
            .get(name)
            .context("This profile no longer exists")?;
        if !Self::available(p) {
            return Ok(None);
        }
        let dpi = sensitivity::profile_dpi(profiles, name, p.pid).filter(|&pair| {
            sensitivity::Sensor::new(p.pid)
                .is_some_and(|s| s.model == p.model && s.accepts(sensitivity::Action::Clutch(pair)))
        });
        let mut plan = Self::build(p, layers, plate, Some(macros), dpi)?;
        if plan.is_none() && replacing {
            plan = Some(Self::empty(p.pid));
        }
        if let Some(plan) = &mut plan {
            plan.manual = Some((name.into(), slot));
        }
        Ok(plan)
    }
    fn empty(pid: u16) -> Self {
        Self {
            pid,
            plate: None,
            keys: vec![],
            manual: None,
            expected_key: None,
            dpi: None,
        }
    }
    fn build(
        p: &Product,
        layers: &Layers,
        plate: Option<u8>,
        macros: Option<&[Sequence]>,
        dpi: Option<[u16; 2]>,
    ) -> Result<Option<Self>> {
        let manual = macros.is_some();
        if !manual
            && (super::mouse_dpi(p).is_none()
                || !p.layout().buttons.iter().any(|b| Self::covers(p, b)))
        {
            return Ok(None);
        }
        let mut keys = Vec::new();
        for b in &p.layout().buttons {
            if !manual && !Self::covers(p, b) || onboard::inputs::route(p, b).is_some() {
                continue;
            }
            let Some(id) = physical(p, &b.input, &b.view).filter(|&id| id != 1) else {
                continue;
            };
            if side_plate(p.pid, id).is_some_and(|count| Some(count) != plate) {
                continue;
            }
            for (layer, assignments) in layers.iter().enumerate().take(if manual { 2 } else { 1 }) {
                let shift = layer == 1;
                if !b.layer_editable(p, shift) {
                    continue;
                }
                let Some(assignment) = assignments.get(&b.id) else {
                    continue;
                };
                let binding = &assignment.binding;
                let sequence = if let Some(macros) = macros
                    && binding.kind.is_macro()
                    && binding.kind != ActionKind::MacroQueue
                    && b.accepts_macro(p, shift)
                    && !b.requires_macro_shortcut(p)
                    && onboard::spec(p.pid).is_some_and(|s| s.allows_macro_bindings())
                {
                    let name = assignment.name.as_ref().context("Missing macro name")?;
                    let mut matching = macros.iter().filter(|m| m.name == *name);
                    let seq = matching
                        .next()
                        .with_context(|| format!("Missing local macro “{name}”"))?;
                    ensure!(matching.next().is_none(), "Duplicate macro name “{name}”");
                    Some(seq.playable_on(p.pid, macros)?.into_owned())
                } else {
                    None
                };
                let shared = matches!(
                    binding.kind,
                    ActionKind::Shortcut
                        | ActionKind::Mouse
                        | ActionKind::Media
                        | ActionKind::Disabled
                        | ActionKind::DoubleClick
                        | ActionKind::TurboKey
                        | ActionKind::TurboMouse
                );
                // The clutch is a button action. Do not change the profile's
                // base DPI or turn it into a software sensitivity shortcut.
                let profile_only = manual
                    && match binding.kind {
                        ActionKind::DpiClutch => {
                            defaults::menu(p.model, &b.id).is_some_and(|m| m.offers(binding.kind))
                                && onboard::spec(p.pid).is_some_and(|s| {
                                    super::stored::supported(p, *s, &b.id, assignment)
                                })
                        }
                        ActionKind::Dpi
                        | ActionKind::DpiStage
                        | ActionKind::Profile
                        | ActionKind::ProfileSlot
                        | ActionKind::HyperShift
                        | ActionKind::WheelMode
                        | ActionKind::ScrollStage => true,
                        _ => false,
                    };
                if !(shared || profile_only || sequence.is_some())
                    || !defaults::allows_extra(p, &b.id, shift, binding)
                {
                    continue;
                }
                // The ID is resolved from a verified name and body on the
                // current mouse before any button is touched.
                let (action, output) = if let Some(sequence) = sequence {
                    let name = sequence.name.clone();
                    (
                        Output::Macro {
                            binding: binding.clone(),
                            sequence,
                        },
                        name,
                    )
                } else {
                    let bytes = binding.encode()?;
                    (
                        Output::Encoded(bytes),
                        crate::bindings::describe(&bytes, |id| id.to_string()),
                    )
                };
                ensure!(
                    !keys.iter().any(|k: &Key| k.id == id && k.shift == shift),
                    "Duplicate mouse button"
                );
                keys.push(Key {
                    id,
                    shift,
                    input: b.id.clone(),
                    label: format!("{} → {output}", b.label),
                    action,
                });
            }
        }
        Ok((!keys.is_empty() || dpi.is_some()).then_some(Self {
            plate: keys.iter().find_map(|key| side_plate(p.pid, key.id)),
            keys,
            dpi,
            ..Self::empty(p.pid)
        }))
    }
}

type Focus = (
    crate::foreground::Target,
    std::sync::Weak<std::sync::atomic::AtomicBool>,
    radio::InputSource,
);
/// Only these fixed labels may leave the editor in a copied support
/// report. The error chain itself can contain macro and profile names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Open,
    Slot,
    Mode,
    Inventory,
    Layers,
    Original,
    Macro,
    Write,
    Dpi,
    Restore,
}
impl std::fmt::Display for Step {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Open => "mouse connection",
            Self::Slot => "active profile",
            Self::Mode => "device mode",
            Self::Inventory => "button inventory",
            Self::Layers => "button layers",
            Self::Original => "original assignment",
            Self::Macro => "onboard macros",
            Self::Write => "live assignment and readback",
            Self::Dpi => "live DPI",
            Self::Restore => "assignment restoration",
        })
    }
}
pub struct Request {
    pub plan: Plan,
    pub focus: Option<Focus>,
}

impl Target {
    // Synapse's mouse tasks (226/235, 7846) retain the ModeButtonkey
    // fields byId + D1..D4 and also define RazerKey.HyperShiftButton
    // (89). A live undo can replay that exact report on its own switch.
    // These are not portable bindings or new choices in the editor.
    pub(super) fn can_restore(self, raw: &[u8; 7]) -> bool {
        if Binding::from_report(raw).is_some() {
            return raw[0] != 22; // Perfect 180 uses its separate stored route.
        }
        matches!(
            raw,
            [12, 5, ..] | [12, 1, 0, 0, 0, 0, 0] | [17, 1, 89, 0, 0, 0, 0]
        ) && onboard::spec(self.pid)
            .is_some_and(|s| s.tx == MOUSE && s.protocol == "rz25" && s.feature("hyperShiftGroup"))
            && PRODUCTS.get(&self.pid).is_some_and(|p| {
                p.layout().buttons.iter().any(|b| {
                    b.input == "DKM_HYPERSHIFT"
                        && physical(p, &b.input, &b.view) == Some(self.id)
                        && b.layer_editable(p, self.shift)
                })
            })
    }
}

#[derive(Clone, Copy)]
struct Change {
    target: Target,
    old: [u8; 7],
    new: [u8; 7],
    sibling: Option<[u8; 7]>,
    original_macro: Option<crate::device::MacroStamp>,
}
impl Change {
    fn original_macro(link: &mut Link, old: [u8; 7]) -> Result<Option<crate::device::MacroStamp>> {
        super::assigned_macro(&old)
            .map(|id| link.macro_stamp(id).context(Step::Macro))
            .transpose()
    }
    fn capture(link: &mut Link, target: Target, old: [u8; 7], new: [u8; 7]) -> Result<Self> {
        Ok(Self {
            target,
            old,
            new,
            sibling: None,
            original_macro: Self::original_macro(link, old)?,
        })
    }
    fn check_original(&self, link: &mut Link) -> Result<Option<onboard::ResolvedMacro>> {
        let Some(stamp) = self.original_macro else {
            return Ok(None);
        };
        let id = u16::from_be_bytes([self.old[2], self.old[3]]);
        ensure!(
            link.macro_ids()?.contains(&id) && link.matches_macro_stamp(id, stamp)?,
            "Original macro for button {} is missing or changed",
            self.target.id
        );
        Ok(Some(onboard::ResolvedMacro { id, stamp }))
    }
}

pub struct Active {
    link: Link,
    route: LiveRoute,
    slot: Option<u8>,
    key: Option<Slot>,
    plate: Option<u8>,
    driver: bool,
    focus: Option<Focus>,
    changed: Vec<Change>,
}
// A manual selection with DPI only may not have read input mode.
// Keep that route usable without treating an unknown mode as standalone.
fn check_bank(
    link: &mut Link,
    slot: Option<u8>,
    key: Option<&Slot>,
    driver: Option<bool>,
) -> Result<()> {
    let current = if let Some(key) = key {
        let (current, mode) = onboard::active_key(link, key.id).context(Step::Slot)?;
        ensure!(current == *key, "The active profile was replaced");
        mode
    } else {
        onboard::guard(link, slot).context(Step::Slot)?;
        if driver.is_none() {
            return Ok(());
        }
        onboard::driver_mode(link, MOUSE).context(Step::Mode)?
    };
    ensure!(driver.is_none_or(|d| d == current), "Device mode changed");
    Ok(())
}

impl Active {
    fn overlay(
        mut link: Link,
        slot: Option<u8>,
        plate: Option<u8>,
        focus: Option<Focus>,
    ) -> Result<Self> {
        // Mouse slot 1 is fixed. Another controller can replace a user
        // slot without changing its number while a program has focus.
        let (key, driver) = if let Some(id) = slot.filter(|&id| id > 1) {
            let (key, driver) = onboard::active_key(&mut link, id).context(Step::Slot)?;
            (Some(key), driver)
        } else {
            (
                None,
                onboard::driver_mode(&mut link, MOUSE).context(Step::Mode)?,
            )
        };
        Ok(Self {
            route: LiveRoute::capture(&link),
            link,
            slot,
            key,
            plate,
            driver,
            focus,
            changed: vec![],
        })
    }
    pub fn pid(&self) -> u16 {
        self.link.pid
    }
    // The worker can observe a short focus change between two UI polls.
    // Permit a new activation only after the old one was cleanly restored.
    pub fn release_focus(mut self) -> Result<()> {
        let focus = self.focus.take();
        self.restore()?;
        if let Some((_, lease, _)) = focus
            && let Some(active) = lease.upgrade()
        {
            active.store(false, std::sync::atomic::Ordering::Release);
        }
        Ok(())
    }
    pub fn current(&self) -> bool {
        self.focus
            .as_ref()
            .is_none_or(|(target, lease, _)| lease.upgrade().is_some() && target.focused())
    }
    fn guard(&mut self) -> Result<()> {
        self.route.check(&self.link)?;
        check_bank(
            &mut self.link,
            self.slot,
            self.key.as_ref(),
            Some(self.driver),
        )?;
        if let Some(count) = self.plate {
            ensure!(
                crate::wheel::plate(&mut self.link).context(Step::Inventory)? == count,
                "The side plate changed"
            );
        }
        Ok(())
    }
    fn undo(&mut self, change: &Change) -> Result<()> {
        self.guard()?;
        let original = change.check_original(&mut self.link)?;
        let now = change.target.read_layers(&mut self.link)?;
        if key_action(now.action) == key_action(change.old) {
            return Ok(());
        }
        ensure!(
            key_action(now.action) == key_action(change.new) && now.other == change.sibling,
            "The assignment changed outside UnSynapsed"
        );
        let write = change.target.prepare(&mut self.link, now, change.old)?;
        write.recheck_macros(&mut self.link, None, original)?;
        self.guard()?;
        write.send(&mut self.link).map(drop)
    }
    // Keep the rejection from the failed request, even if the subsequent
    // attempt to restore its inputs also fails. The UI can show both errors,
    // but a support report may only copy the original typed step and status.
    fn rollback(self, cause: anyhow::Error) -> anyhow::Error {
        match self.restore() {
            Ok(()) => cause,
            Err(recovery) => cause.context(format!("{recovery:#}")),
        }
    }
    pub fn restore(mut self) -> Result<()> {
        let mut failures = vec![];
        while let Some(change) = self.changed.pop() {
            if let Err(e) = self.undo(&change) {
                failures.push(format!("{} ({e:#})", change.target.id));
            }
        }
        ensure!(
            failures.is_empty(),
            "Could not verify restoration of buttons {}",
            failures.join(", ")
        );
        Ok(())
    }
    fn write(&mut self, keys: Vec<Key>, previous: &[Change]) -> Result<Vec<Change>> {
        self.write_checked(keys, previous, None, None, || Ok(()))
    }
    fn write_checked(
        &mut self,
        keys: Vec<Key>,
        previous: &[Change],
        returning: Option<&[Change]>,
        review: Option<&onboard::MacroPlan>,
        approved: impl Fn() -> Result<()>,
    ) -> Result<Vec<Change>> {
        self.guard()?;
        let ids = mouse_inventory(&mut self.link, MOUSE).context(Step::Inventory)?;
        let mut changes = vec![];
        let mut owned = vec![];
        let mut matched = BTreeMap::new();
        for key in &keys {
            if !ids.contains(&key.id) {
                return Err(anyhow::anyhow!("Mouse button {} is unavailable", key.id))
                    .context(Step::Inventory);
            }
            let target = Target {
                pid: self.link.pid,
                id: key.id,
                shift: key.shift,
            };
            let (new, resolved) = key.report(&mut self.link, &mut matched, review)?;
            let prior = previous.iter().find(|c| c.target == target);
            let old = if prior.is_some() {
                target.read(&mut self.link).context(Step::Layers)?
            } else {
                let Some(old) = target
                    .unowned_change(&mut self.link, new)
                    .context(Step::Layers)?
                else {
                    continue;
                };
                old
            };
            let mut initial = prior
                .filter(|c| key_action(c.new) == key_action(old))
                .copied();
            if key_action(old) != key_action(new) {
                if !target.can_restore(&old) {
                    return Err(anyhow::anyhow!("Cannot safely restore {}", key.label))
                        .context(Step::Original);
                }
                let change = Change::capture(&mut self.link, target, old, new)?;
                changes.push((change, resolved));
                initial.get_or_insert(change);
            }
            if self.focus.is_none()
                && let Some(initial) = initial
                && key_action(initial.old) != key_action(new)
            {
                owned.push(Change { new, ..initial });
            }
        }
        for prior in previous {
            let target = prior.target;
            if !ids.contains(&target.id)
                || keys
                    .iter()
                    .any(|k| (k.id, k.shift) == (target.id, target.shift))
            {
                continue;
            }
            let now = target.read(&mut self.link).context(Step::Layers)?;
            if key_action(now) == key_action(prior.new) {
                let original = prior.check_original(&mut self.link)?;
                let change = Change::capture(&mut self.link, target, now, prior.old)?;
                changes.push((change, original));
            }
        }
        if let Some(expected) = returning {
            // Compare the whole proposal before the first change. A user
            // edit to even one mapped field invalidates this return.
            ensure!(
                changes.len() == expected.len()
                    && changes.iter().all(|(next, _)| {
                        expected.iter().any(|old| {
                            old.target == next.target
                                && key_action(old.old) == key_action(next.old)
                                && key_action(old.new) == key_action(next.new)
                                && old.original_macro == next.original_macro
                        })
                    }),
                "The assignment changed outside UnSynapsed"
            );
        }
        for (change, resolved) in changes {
            // Both macro checks can take multiple pages. A button edit
            // during either read must survive activation and rollback.
            let original = change.check_original(&mut self.link)?;
            if let Some(expected) = resolved {
                expected.checked_id(&mut self.link).context(Step::Macro)?;
            }
            let before = change
                .target
                .read_layers(&mut self.link)
                .context(Step::Layers)?;
            if before.action != change.old {
                return Err(anyhow::anyhow!("The mouse button changed")).context(Step::Layers);
            }
            let write = change
                .target
                .prepare(&mut self.link, before, change.new)
                .context(Step::Layers)?;
            write
                .recheck_macros(&mut self.link, original, resolved)
                .context(Step::Macro)?;
            self.guard()?;
            if !self.current() {
                break;
            }
            approved()?;
            // A refusal or rejection owns nothing. Keep the original
            // after an accepted SET or a potentially lost reply.
            let sibling = write.before.other;
            let written = std::cell::Cell::new(false);
            let result = write.send_observed(&mut self.link, &written);
            if written.get() {
                self.changed.push(Change { sibling, ..change });
            }
            result.context(Step::Write)?;
        }
        self.guard()?;
        approved()?;
        Ok(owned)
    }
}
impl Request {
    pub fn apply(
        self,
        routes: &radio::Routes,
        profiles: &mut BTreeMap<u16, Applied>,
    ) -> Result<Option<Active>> {
        let link = match &self.focus {
            Some((_, _, source)) => source.open(self.plan.pid, routes),
            None => radio::controls(self.plan.pid, routes),
        }
        .context(Step::Open)?;
        self.apply_on(link, profiles)
    }
    pub(super) fn apply_on(
        self,
        link: Link,
        profiles: &mut BTreeMap<u16, Applied>,
    ) -> Result<Option<Active>> {
        self.apply_reviewed(link, profiles, None)
    }

    fn apply_reviewed(
        self,
        mut link: Link,
        profiles: &mut BTreeMap<u16, Applied>,
        review: Option<&onboard::MacroPlan>,
    ) -> Result<Option<Active>> {
        let Self { plan, focus } = self;
        let p = PRODUCTS.get(&link.pid).context("Unknown mouse")?;
        ensure!(
            link.pid == plan.pid
                && Plan::available(p)
                && (super::mouse_dpi(p).is_some() || plan.keys.is_empty())
                && plan.manual.is_some() != focus.is_some(),
            "Wrong mouse or request"
        );
        let slot = onboard::baseline(&mut link).context(Step::Slot)?;
        if let Some((_, expected)) = &plan.manual {
            ensure!(
                expected.is_none() || slot == *expected,
                "The active mouse profile changed"
            );
            let pid = plan.pid;
            let state = Applied::select(link, slot, plan, profiles.get(&pid), review)?;
            profiles.insert(pid, state);
            return Ok(None);
        }
        let mut live = Active::overlay(link, slot, plan.plate, focus)?;
        if live.current()
            && let Err(error) = live.write(plan.keys, &[])
        {
            return Err(live.rollback(error));
        }
        if !live.current() {
            live.release_focus()?;
            return Ok(None);
        }
        Ok(Some(live))
    }
}

#[cfg(test)]
mod tests;
