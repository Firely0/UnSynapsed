//! Live mouse assignments and persistent mappings for catalog products.
//! The model layout identifies the switch. Only a live device can authorize it.
use super::{Control, PRODUCTS, Product, Session, Value, units};
use crate::{
    bindings::{ActionKind, Binding, Sequence, assigned_macro, key_action},
    link::Link,
    model::MOUSE,
};
#[cfg(test)]
use anyhow::bail;
use anyhow::{Context, Result, ensure};

pub mod live;
mod stored;
/// Fixed-table boards can address switch rules without a profile directory.
pub(super) fn keyboard_switch(model: u16, input: &str) -> Option<u8> {
    stored::keyboard::id(model, input)
}
pub fn stored_address(p: &Product, input: &crate::product::Input) -> Option<u8> {
    let s = *super::onboard::spec(p.pid)?;
    input
        .editable(p)
        .then(|| stored::physical(p, s, input))
        .flatten()
}
pub use stored::{SlotEdit, exceeds_payload, validate_stored};
pub(crate) use stored::{
    StoredKeys, macro_references, reserved, review_profile, snapshot_keys, verify_key,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Target {
    pub pid: u16,
    pub id: u8,
    pub shift: bool,
}

#[derive(Debug, PartialEq, Eq)]
struct LiveReading {
    action: [u8; 7],
    other: Option<[u8; 7]>,
    fixed_mode: Option<u8>,
}

// A one-button upload must still belong to this connection and this
// pair of layers after the full scan of stored references.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct UploadTarget {
    route: LiveRoute,
    layers: LiveReading,
    original_macro: Option<crate::device::MacroStamp>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct LiveRoute {
    pid: u16,
    unit: Option<units::Unit>,
    receiver: Option<u16>,
}
impl LiveRoute {
    fn capture(link: &Link) -> Self {
        Self {
            pid: link.pid,
            unit: units::selected(),
            // A keyboard joining the same receiver changes polling limits
            // but must not prevent restoring the mouse's original buttons.
            receiver: link.io.paired_receiver().map(|(pid, _)| pid),
        }
    }
    fn check(self, link: &Link) -> Result<()> {
        // Focus cleanup retains the opened handle outside the request scope.
        // A new scoped arrival can never inherit the old handle's authority.
        let physical = self.receiver.unwrap_or(self.pid);
        ensure!(
            self.pid == link.pid
                && self.receiver == link.io.paired_receiver().map(|(pid, _)| pid)
                && self.unit.is_none_or(|u| u.pid == physical && !u.bluetooth)
                && units::selected().is_none_or(|u| Some(u) == self.unit),
            "Device route changed"
        );
        Ok(())
    }
}

struct LiveWrite {
    target: Target,
    route: LiveRoute,
    before: LiveReading,
    value: [u8; 7],
}

pub struct Edit {
    pub old: [u8; 7],
    pub binding: Binding,
    pub sequence: Option<Sequence>,
    pub upload: Option<Box<super::onboard::ButtonUpload>>,
    pub profile: String,
    /// Name at the last manual activation, only for edits to that live bank.
    /// The current library name above can change while the bank stays active.
    pub overlay: Option<String>,
}

impl Edit {
    /// Perfect 180 and the assignment that replaces it update slot one.
    /// Other immediate button edits target the live selector.
    pub fn touches_turn(&self) -> bool {
        self.old[0] == 22 || self.binding.kind == ActionKind::Perfect180
    }

    fn check_overlay(
        &self,
        link: &mut Link,
        slot: Option<u8>,
        local: Option<&live::Applied>,
    ) -> Result<()> {
        if let Some(name) = &self.overlay {
            local
                .context("The active local profile changed")?
                .check_edit(link, name, slot)?;
        }
        Ok(())
    }

    pub fn saved_in(&self, target: Target, library: &crate::model::Library) -> bool {
        let Some(product) = PRODUCTS.get(&target.pid) else {
            return false;
        };
        let Some(stored) = library
            .products
            .get(&product.model)
            .filter(|set| set.selected == self.profile)
            .and_then(|set| set.entries.get(&self.profile))
            .and_then(|layers| {
                layers[usize::from(target.shift)].get(target.input_id(product).ok()?)
            })
        else {
            return false;
        };
        if stored.binding != self.binding {
            return false;
        }
        match (&self.sequence, &stored.name) {
            (Some(seq), Some(name)) if self.binding.kind.is_macro() => &seq.name == name,
            (None, None) => !self.binding.kind.is_macro(),
            _ => false,
        }
    }
}

/// Only a button read or edit that can arm a held wheel gesture needs
/// this proof. Keep ordinary button inspection usable without it.
pub struct WheelReview {
    pub key: Option<crate::model::Slot>,
    pub power_generation: u64,
}

pub const WHEEL_REPLACES_TURN: &str =
    "Remove Perfect 180 from this button before assigning a wheel shortcut.";

impl WheelReview {
    fn check(&self, link: &mut Link, slot: Option<u8>) -> Result<()> {
        let sensor =
            super::sensitivity::Sensor::new(link.pid).context("No compatible mouse route")?;
        let matches = match &self.key {
            Some(key) => {
                sensor.banked()
                    && key.identifies_bank()
                    && Some(key.id) == slot
                    && super::onboard::polling_key(link, key.id)? == *key
            }
            None => !sensor.banked() && slot.is_none(),
        };
        ensure!(matches, "The active profile changed. Try again.");
        ensure!(
            link.io.paired_receiver().is_none_or(|(_, shared)| !shared),
            "This receiver can’t identify the wheel. Use the DPI slider or DPI up and down."
        );
        Ok(())
    }
}

fn mouse_dpi(p: &Product) -> Option<Control> {
    if p.family != "Mouse" || p.dedicated() {
        return None;
    }
    p.controls
        .iter()
        .copied()
        .find(|c| matches!(c, Control::Dpi { tx: MOUSE, .. }))
}

/// Map a Synapse input identifier to its physical switch, independently of the
/// assigned action. The tilt switches are 52/53, not their output codes 104/105.
pub fn physical(p: &Product, input: &str, view: &str) -> Option<u8> {
    mouse_dpi(p)?;
    mouse_id(p, input, view)
}

pub fn mouse_id(p: &Product, input: &str, view: &str) -> Option<u8> {
    Some(match input {
        "LeftClick" => 1,
        "RightClick" => 2,
        "ScrollButton" => 3,
        "Button4" => 4,
        "Button5" => 5,
        "DKM_M_03" => 6,
        "DKM_M_04" => 7,
        "ScrollUp" => 9,
        "ScrollDown" => 10,
        "DKM_M_01" => 11,
        "DKM_M_02" => 12,
        "DKM_SB_01" => 14,
        "DKM_SB_02" => 15,
        "RepeatScrollLeft" | "ScrollLeft" => 52,
        "RepeatScrollRight" | "ScrollRight" => 53,
        "DKM_FN" | "DKM_HYPERSHIFT" => 57,
        "DKM_SB_03" => 96,
        "DKM_M_106" => 106,
        "DKM_SB_08" => 109,
        "DKM_SB_210" => 128,
        "DKM_AI_PROMPT" if matches!(p.model, 0xe2 | 0xeb) => 128,
        _ => {
            // Positions on the six-button panel are not numbered in display order.
            let offset = [
                "KEY_1",
                "KEY_2",
                "KEY_3",
                "KEY_4",
                "KEY_5",
                "KEY_6",
                "KEY_7",
                "KEY_8",
                "KEY_9",
                "KEY_0",
                "KEY_HYPEN",
                "KEY_EQUAL",
            ]
            .iter()
            .position(|&k| input == k)? as u8;
            match (p.model, view.to_ascii_lowercase().as_str()) {
                (103 | 147, "side view 2") if offset < 7 => 80 + offset,
                (143 | 167 | 231, "side view 2") if offset < 6 => 80 + offset,
                (103 | 141 | 143 | 147 | 167 | 180 | 231, "side view 3") | (150, "side view 1") => {
                    64 + offset
                }
                _ => return None,
            }
        }
    })
}

fn mouse_inventory(link: &mut Link, tx: u8) -> Result<Vec<u8>> {
    let inventory = link.request(tx, 2, 0x84, 80, &[])?;
    let (&count, data) = inventory
        .split_first()
        .context("Missing button inventory")?;
    let ids = data
        .get(..count as usize)
        .context("Truncated button inventory")?;
    ensure!(
        !ids.is_empty()
            && ids
                .iter()
                .enumerate()
                .all(|(i, &id)| id != 0 && !ids[..i].contains(&id)),
        "Invalid device inventory"
    );
    Ok(ids.to_vec())
}

impl Target {
    fn input_id(self, p: &Product) -> Result<&'static str> {
        let mut inputs = p.layout().buttons.iter().filter(|input| {
            input.assignment_allowed(p)
                && input.layer_editable(p, self.shift)
                && physical(p, &input.input, &input.view) == Some(self.id)
        });
        let input = inputs.next().context("Unavailable mouse input")?;
        ensure!(inputs.next().is_none(), "Ambiguous mouse input");
        Ok(&input.id)
    }

    fn address(self) -> [u8; 3] {
        [0, self.id, u8::from(self.shift)]
    }

    pub(super) fn check_inventory(self, link: &mut Link) -> Result<()> {
        ensure!(
            mouse_inventory(link, MOUSE)?.contains(&self.id),
            "Button unavailable"
        );
        Ok(())
    }

    pub(super) fn upload_target(
        self,
        link: &mut Link,
        old: [u8; 7],
        macros: &std::collections::BTreeSet<u16>,
    ) -> Result<UploadTarget> {
        let route = LiveRoute::capture(link);
        route.check(link)?;
        // The allocation scan reserves dangling IDs too. Replacing a
        // dangling reference does not require reading a nonexistent macro.
        let original_macro = assigned_macro(&old)
            .filter(|id| macros.contains(id))
            .map(|id| link.macro_stamp(id))
            .transpose()?;
        self.check_inventory(link)?;
        let layers = self.read_layers(link)?;
        ensure!(
            layers.action == old,
            "Assignment changed. Read this button again."
        );
        Ok(UploadTarget {
            route,
            layers,
            original_macro,
        })
    }

    fn read(self, link: &mut Link) -> Result<[u8; 7]> {
        Ok(self.read_layers(link)?.action)
    }

    fn active_turn(self, link: &mut Link) -> Result<Option<[u8; 7]>> {
        if self.turn_capable() && super::onboard::active(link)? == 1 {
            let stored = self.stored_action(link)?;
            ensure!(
                super::onboard::active(link)? == 1,
                "The active profile changed"
            );
            return Ok((stored[0] == 22).then_some(stored));
        }
        Ok(None)
    }

    fn read_layers(self, link: &mut Link) -> Result<LiveReading> {
        if let Some(action) = self.active_turn(link)? {
            return Ok(LiveReading {
                action,
                other: None,
                fixed_mode: None,
            });
        }
        self.live_read(link)
    }

    // Proving a fixed selector can take a full scan of the other switches.
    // Complete it before the caller's final profile, plate and focus checks.
    fn prepare(self, link: &mut Link, before: LiveReading, value: [u8; 7]) -> Result<LiveWrite> {
        ensure!(
            link.pid == self.pid && self.id != 1,
            "Wrong mouse or protected input"
        );
        let route = LiveRoute::capture(link);
        route.check(link)?;
        if let Some(mode) = before.fixed_mode {
            self.check_live_pair(
                link,
                mode,
                before.action,
                before.other.context("Missing mouse layer")?,
                value,
            )?;
        }
        Ok(LiveWrite {
            target: self,
            route,
            before,
            value,
        })
    }
}

impl LiveWrite {
    // With a fixed echo, either the original or projected pair can require
    // scanning another switch. Do not let that scan outlive a macro match.
    fn recheck_macros(
        &self,
        link: &mut Link,
        old: Option<super::onboard::ResolvedMacro>,
        new: Option<super::onboard::ResolvedMacro>,
    ) -> Result<()> {
        if self.before.fixed_mode.is_none() || (old.is_none() && new.is_none()) {
            return Ok(());
        }
        self.route.check(link)?;
        for expected in [old, new].into_iter().flatten() {
            expected.checked_id(link)?;
        }
        // The original and projected pairs have already been proven. Repeat
        // both layers without starting another bank scan after the flash read.
        self.target.check_inventory(link)?;
        ensure!(
            self.target.active_turn(link)?.is_none()
                && self.target.same_live_pair(link, &self.before)?,
            "Assignment changed. Read the button again"
        );
        Ok(())
    }

    fn send(self, link: &mut Link) -> Result<[u8; 7]> {
        self.send_observed(link, &std::cell::Cell::new(false))
    }
    fn send_observed(self, link: &mut Link, written: &std::cell::Cell<bool>) -> Result<[u8; 7]> {
        self.route.check(link)?;
        let mut args = [0; 10];
        args[..3].copy_from_slice(&self.target.address());
        args[3..].copy_from_slice(&self.value);
        // A single assignment is ten bytes. Only the button inventory is
        // eighty. Never reissue an uncertain SET.
        link.set_button_report(&args, written)
            .context("Assignment unconfirmed. Read the button before retrying")?;
        let actual = self
            .target
            .read_layers(link)
            .context("Could not verify the new assignment")?;
        ensure!(
            actual.other == self.before.other,
            "The other layer of button {} changed",
            self.target.id
        );
        ensure!(
            key_action(actual.action) == key_action(self.value),
            "The mouse did not confirm button {}",
            self.target.id
        );
        Ok(actual.action)
    }
}

fn onboard(
    link: &mut Link,
    wanted: &Sequence,
    review: Option<&super::onboard::MacroPlan>,
) -> Result<Option<super::onboard::ResolvedMacro>> {
    wanted.encode()?;
    let ids = link.macro_ids()?;
    if let Some(review) = review
        && let Some(found) = review.recheck_match(link, &ids, wanted)?
    {
        return Ok(Some(found));
    }
    for id in ids {
        let candidate = link.macro_candidate(id)?;
        if candidate.name() == wanted.name
            && let Some(stamp) = candidate.matching_stamp(wanted)?
        {
            return Ok(Some(super::onboard::ResolvedMacro { id, stamp }));
        }
    }
    Ok(None)
}

impl Session {
    /// The first call is read-only when an upload is needed. An approved
    /// ticket is consumed before the button write, which revalidates the
    /// original report, layer and active slot after the upload.
    pub fn prepare_button(
        &mut self,
        target: Target,
        edit: &mut Edit,
        local: Option<&live::Applied>,
    ) -> Result<bool> {
        if !edit.binding.kind.is_macro() {
            ensure!(edit.upload.is_none(), "Unexpected upload");
            return Ok(false);
        }
        let mut b = edit.binding.clone();
        b.value = 1;
        b.encode()?;
        ensure!(
            target.id != 1
                && PRODUCTS.get(&target.pid).is_some_and(|p| p
                    .layout()
                    .buttons
                    .iter()
                    .any(|input| input.enabled
                        && physical(p, &input.input, &input.view) == Some(target.id))),
            "Protected or unavailable input"
        );
        ensure!(
            self.button(target, None)? == edit.old,
            "Assignment changed. Read this button again."
        );
        let (l, _) = self.0.as_mut().context("Read controls first")?;
        super::onboard::guard(l, self.2)?;
        edit.check_overlay(l, self.2, local)?;
        let seq = edit.sequence.as_ref().context("Choose a local macro")?;
        if let Some(approved) = edit.upload.take() {
            approved.store(l, target, edit)?;
            return Ok(false);
        }
        if onboard(l, seq, None)?.is_some() {
            return Ok(false);
        }
        edit.upload = Some(Box::new(super::onboard::ButtonUpload::review(
            l, target, edit,
        )?));
        Ok(true)
    }
    /// Both switches are checked before the first write. Each single-button
    /// operation then rechecks the slot, address, inventory and old bytes.
    pub fn boss(&mut self, change: crate::product::boss::Change) -> Result<usize> {
        use crate::product::boss::MODEL;
        ensure!(
            change.next.kind == ActionKind::Shortcut
                && matches!(change.previous.as_slice(), [(4 | 5, _)] | [(4, _), (5, _)]),
            "Unexpected Boss Key assignment"
        );
        let next = change.next.encode()?;
        let mut edits = vec![];
        for (id, owned) in change.previous {
            let target = Target {
                pid: MODEL,
                id,
                shift: true,
            };
            let old = self.button(target, None)?;
            let default = crate::product::defaults::binding(MODEL, &format!("Button{id}"), true)
                .context("Missing side button")?
                .encode()?;
            if next == old {
                continue;
            }
            ensure!(
                old == default
                    || owned.as_ref().is_some_and(
                        |v| v.kind == ActionKind::Shortcut && v.encode().ok() == Some(old)
                    ),
                "Hypershift button {id} already has another assignment on the mouse. Review it in Customize before changing Boss Key."
            );
            edits.push((target, old));
        }
        for (index, (target, old)) in edits.iter().copied().enumerate() {
            self.button(target,Some(Edit{old,binding:change.next.clone(),sequence:None,upload:None,profile:String::new(),overlay:None}))
                .with_context(||format!("Could not confirm Hypershift button {}. {index} earlier changes confirmed. Read the buttons again.",target.id))?;
        }
        Ok(edits.len())
    }

    pub fn button(&mut self, target: Target, change: Option<Edit>) -> Result<[u8; 7]> {
        self.checked_button(target, change, None)
    }
    pub fn checked_button(
        &mut self,
        target: Target,
        change: Option<Edit>,
        wheel: Option<&WheelReview>,
    ) -> Result<[u8; 7]> {
        self.button_for_profile(target, change, wheel, None)
    }

    fn button_for_profile(
        &mut self,
        target: Target,
        change: Option<Edit>,
        wheel: Option<&WheelReview>,
        local: Option<&live::Applied>,
    ) -> Result<[u8; 7]> {
        if wheel.is_some()
            && let Some(edit) = &change
        {
            // Replacing Perfect 180 writes slot 1. A wheel shortcut only
            // authorizes a live F-key and can never upload a macro.
            ensure!(edit.old[0] != 22, WHEEL_REPLACES_TURN);
            ensure!(
                edit.binding.kind == ActionKind::Shortcut
                    && edit.binding.mods == 0
                    && (104..=115).contains(&edit.binding.value)
                    && edit.upload.is_none()
                    && edit.sequence.is_none(),
                "The sensitivity gesture ended."
            );
        }
        let p = PRODUCTS.get(&target.pid).context("Unknown mouse")?;
        let dpi = mouse_dpi(p).context("No compatible mouse route")?;
        let (link, allowed) = self.0.as_mut().context("Read controls first")?;
        if change.is_some() {
            super::onboard::guard(link, self.2)?;
        }
        ensure!(
            link.pid == target.pid
                && allowed
                    .iter()
                    .any(|(c, v)| *c == dpi && matches!(v, Value::Dpi(..))),
            "Read DPI on this mouse before assigning buttons"
        );
        ensure!(
            change.is_none() || target.id != 1,
            "Primary click is protected"
        );
        ensure!(
            p.layout().buttons.iter().any(|b| {
                (change.is_none() || b.enabled) && physical(p, &b.input, &b.view) == Some(target.id)
            }),
            "No matching switch on this layout"
        );
        target.check_inventory(link)?;
        // Selector zero follows the active profile. A matching F-key on a
        // different bank must never authorize the expected mouse button.
        let check = |link: &mut Link| -> Result<()> {
            if let Some(review) = wheel {
                review.check(link, self.2)?;
            }
            if let Some(edit) = &change {
                edit.check_overlay(link, self.2, local)?;
            }
            Ok(())
        };
        check(link)?;
        let turn = change.as_ref().is_some_and(Edit::touches_turn);
        let Some(edit) = &change else {
            if wheel.is_none() {
                return target.inspect(link);
            }
            // Display-only reads can accept a single echoed layer. A
            // shortcut needs the same evidence as a live assignment.
            let action = target.read(link)?;
            check(link)?;
            return Ok(action);
        };
        let old = edit.old;
        let mut binding = edit.binding.clone();
        let sequence = edit.sequence.as_ref();
        ensure!(
            edit.upload.is_none() && binding.kind != ActionKind::SavedSetting,
            "Restoring a saved slot requires a dedicated editor"
        );
        ensure!(
            if binding.kind == ActionKind::Perfect180 {
                target.turn_capable()
            } else {
                crate::product::defaults::allows_extra(p, "", target.shift, &binding)
            },
            "This output is unavailable on this mouse"
        );
        if let Control::Dpi { max, .. } = dpi {
            ensure!(
                binding.kind != ActionKind::DpiClutch || binding.value <= max,
                "DPI exceeds the mouse limit"
            );
        }
        let resolved = if binding.kind.is_macro() {
            let seq = sequence.context("Choose a local macro to match on the mouse")?;
            let matched = onboard(link, seq, None)?
                .context("No verified matching macro. Review this assignment again.")?;
            binding.value = matched.id;
            // Reading an onboard macro can take long enough for a plate swap.
            target.check_inventory(link)?;
            Some(matched)
        } else {
            ensure!(sequence.is_none(), "Unexpected macro data");
            None
        };
        let next = binding.encode()?;
        let before = target.read_layers(link)?;
        ensure!(
            before.action == old,
            "Assignment changed. Read the button again"
        );
        if turn {
            super::onboard::guard(link, self.2)?;
            check(link)?;
            return target.turn_write(link, old, next);
        }
        let confirmed = if key_action(old) == key_action(next) {
            old
        } else {
            let write = target.prepare(link, before, next)?;
            write.recheck_macros(link, None, resolved)?;
            super::onboard::guard(link, self.2)?;
            check(link)?;
            write.send(link)?
        };
        check(link)?;
        Ok(confirmed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{bindings::Step, link::Transport};
    use std::{cell::Cell, rc::Rc};

    const PID: u16 = 0xA7;
    const TARGET: Target = Target {
        pid: PID,
        id: 64,
        shift: true,
    };
    const ORIGINAL: [u8; 7] = [2, 2, 0, 30, 0, 0, 0];

    #[derive(Clone, Copy, PartialEq)]
    enum Response {
        Normal,
        Wheel {
            slot: u8,
            identity: u8,
            after_read: u8,
            after_write: u8,
        },
        BadLayer,
        DelayedLayer,
        FixedLayer,
        IgnoredLayer,
        ClobberOther,
        Changed,
        Truncated,
        Missing,
        LostAck,
        Ignored,
        LengthEcho,
    }
    struct Mouse {
        target: Target,
        writes: Rc<Cell<u8>>,
        action: [u8; 7],
        reply: [u8; 90],
        reads: u8,
        mode: Response,
    }
    impl Transport for Mouse {
        fn send(&mut self, cmd: &[u8; 90]) -> Result<()> {
            let paired = matches!(self.target.pid, 0x8f | 0x90 | 0x99 | 0xa7 | 0xa8);
            if paired && cmd[6..8] == [2, 0x8c] {
                assert!(cmd[1] < 31);
            } else {
                assert_eq!(cmd[1], MOUSE);
            }
            let bytes = match (cmd[6], cmd[7]) {
                (0, 0x84) => vec![0, 0],
                (5, 0x84) if let Response::Wheel { slot, .. } = self.mode => vec![slot],
                (5, 0x88)
                    if let Response::Wheel {
                        slot,
                        identity,
                        after_read,
                        after_write,
                    } = self.mode =>
                {
                    assert_eq!(cmd[8], slot);
                    let mut data = cmd[8..8 + usize::from(cmd[5])].to_vec();
                    if cmd[10] == 0 {
                        let id = if self.writes.get() != 0 {
                            after_write
                        } else if self.reads != 0 {
                            after_read
                        } else {
                            identity
                        };
                        data[5..21].fill(id);
                        data[21] = b'A';
                    }
                    data
                }
                (5, 0x84) => vec![1],
                (2, 0x84) => match self.mode {
                    Response::Truncated => vec![3, 1, 64],
                    Response::Missing => vec![2, 1, 65],
                    _ => vec![3, 1, self.target.id, 65],
                },
                (2, 0x8c) => {
                    assert_eq!(cmd[5], 10);
                    if matches!(cmd[9], 1 | 65)
                        && self.target.id == 9
                        && matches!(self.mode, Response::ClobberOther | Response::IgnoredLayer)
                    {
                        // Other inventoried buttons also ignore the selector.
                        assert!(matches!(self.target.pid, 0x99 | 0xa7 | 0xa8));
                        assert_eq!(cmd[8], 0);
                    } else {
                        assert_eq!(cmd[8..10], self.target.address()[..2]);
                    }
                    let other = cmd[10] != u8::from(self.target.shift);
                    assert!(!other || paired && cmd[10] <= 1);
                    self.reads += 1;
                    let mut data = cmd[8..11].to_vec();
                    if self.mode == Response::BadLayer
                        || self.mode == Response::DelayedLayer && self.reads == 1
                    {
                        data[2] ^= 1;
                    } else if matches!(
                        self.mode,
                        Response::FixedLayer | Response::IgnoredLayer | Response::ClobberOther
                    ) {
                        data[2] = 1;
                    }
                    if self.mode == Response::Changed && self.reads == 2 {
                        self.action[3] += 1;
                    }
                    data.extend(if other {
                        if self.mode == Response::IgnoredLayer
                            || self.mode == Response::ClobberOther && self.writes.get() > 0
                        {
                            self.action
                        } else {
                            [1, 1, 9, 0, 0, 0, 0]
                        }
                    } else {
                        self.action
                    });
                    data
                }
                (2, 0x0c) => {
                    assert_eq!(cmd[8..11], self.target.address());
                    assert_eq!(cmd[5], 10);
                    assert!(self.reads >= 2);
                    if cmd[11] == 3 {
                        assert_eq!(&cmd[13..15], &[0, 7], "use the matched macro ID");
                    }
                    self.writes.set(self.writes.get() + 1);
                    if self.mode == Response::LostAck {
                        bail!("Lost acknowledgment");
                    }
                    if self.mode != Response::Ignored {
                        self.action = cmd[11..18].try_into()?;
                        if self.mode == Response::LengthEcho {
                            assert_eq!(self.action[1], 1);
                            self.action[1] = 2;
                        }
                    }
                    vec![]
                }
                // Slot 7 contains a named, two-step macro. No macro writes allowed.
                (6, 0x80) => vec![0, 1],
                (6, 0x8b) => vec![0, 0, 0, 1, 0, 7],
                (6, 0x8c) => {
                    let mut data = vec![0; 70];
                    data[1] = 7;
                    data[26..30].copy_from_slice(b"Heal");
                    data
                }
                (6, 0x88) => vec![0, 7, 0, 0, 0, 4],
                (6, 0x89) => vec![0, 7, 0, 0, 0, 0, 4, 1, 4, 2, 4],
                other => panic!("Unexpected report {other:?}"),
            };
            self.reply = [0; 90];
            self.reply[0] = 2;
            self.reply[1] = cmd[1];
            self.reply[5] = bytes.len() as u8;
            self.reply[6..8].copy_from_slice(&cmd[6..8]);
            self.reply[8..8 + bytes.len()].copy_from_slice(&bytes);
            self.reply[88] = self.reply[2..88].iter().fold(0, |sum, x| sum ^ x);
            Ok(())
        }
        fn recv(&mut self) -> Result<[u8; 90]> {
            Ok(self.reply)
        }
    }
    fn session(mode: Response) -> (Session, Rc<Cell<u8>>) {
        for_target(TARGET, mode)
    }
    fn for_target(target: Target, mode: Response) -> (Session, Rc<Cell<u8>>) {
        let writes = Rc::new(Cell::new(0));
        let mouse = Mouse {
            target,
            writes: writes.clone(),
            action: if matches!(mode, Response::Wheel { .. })
                || mode == Response::IgnoredLayer && matches!(target.pid, 0xa7 | 0xa8)
            {
                [2, 2, 0, 104, 0, 0, 0]
            } else {
                ORIGINAL
            },
            reply: [0; 90],
            reads: 0,
            mode,
        };
        let link = Link {
            pid: target.pid,
            io: Box::new(mouse),
        };
        let dpi = mouse_dpi(&PRODUCTS[&target.pid]).unwrap();
        (
            Session::from_controls(link, vec![(dpi, Value::Dpi(800, 800))], Some(1)),
            writes,
        )
    }
    fn key() -> Edit {
        Edit {
            old: ORIGINAL,
            binding: Binding::default(),
            sequence: None,
            upload: None,
            profile: String::new(),
            overlay: None,
        }
    }

    #[test]
    fn only_a_single_bank_mouse_can_verify_a_wheel_button_without_a_profile_key() -> Result<()> {
        let review = WheelReview {
            key: None,
            power_generation: 0,
        };
        let (mut banked, _) = session(Response::Normal);
        assert!(banked.checked_button(TARGET, None, Some(&review)).is_err());

        let target = Target {
            pid: 0xa5, // Viper V2 Pro, single bank with live button editing
            id: 4,
            shift: false,
        };
        let (mut editor, writes) = for_target(target, Response::Normal);
        editor.2 = None;
        let mut edit = key();
        edit.binding.value = 104;
        let next = edit.binding.encode()?;
        assert_eq!(
            editor.checked_button(target, Some(edit), Some(&review))?,
            next
        );
        assert_eq!(editor.checked_button(target, None, Some(&review))?, next);
        assert_eq!(writes.get(), 1);
        Ok(())
    }

    #[test]
    fn a_display_only_hypershift_echo_cannot_arm_a_wheel_shortcut() -> Result<()> {
        let review = WheelReview {
            key: Some(crate::model::Slot::named(1, "Default")),
            power_generation: 0,
        };
        for pid in [0xa7, 0xa8] {
            let target = Target {
                pid,
                id: 9,
                shift: true,
            };
            let (mut editor, writes) = for_target(target, Response::IgnoredLayer);
            assert_eq!(editor.button(target, None)?, [2, 2, 0, 104, 0, 0, 0]);
            let err = editor
                .checked_button(target, None, Some(&review))
                .unwrap_err();
            assert!(err.to_string().contains("Cannot distinguish"), "{err:#}");
            assert_eq!(writes.get(), 0);
        }
        Ok(())
    }

    #[test]
    fn a_wheel_receipt_requires_the_same_live_bank_around_reads_and_writes() -> Result<()> {
        let checked = |slot, identity, after_read, after_write| {
            let (mut editor, writes) = session(Response::Wheel {
                slot,
                identity,
                after_read,
                after_write,
            });
            editor.2 = Some(2); // the last successful control read
            (editor, writes)
        };
        let reviewed = |identity| WheelReview {
            key: Some(crate::model::Slot {
                id: 2,
                label: "A".into(),
                identity,
            }),
            power_generation: 0,
        };
        let expected = reviewed(Some([1; 16]));
        let f13 = [2, 2, 0, 104, 0, 0, 0];
        let edit = || {
            Some(Edit {
                old: f13,
                binding: Binding {
                    value: 105,
                    ..Default::default()
                },
                ..key()
            })
        };
        // The ordinary editor can show the F13 bytes from B. That same
        // report cannot arm a shortcut on A even if the UI never saw B.
        let (mut other, _) = checked(3, 1, 1, 1);
        assert_eq!(other.button(TARGET, None)?, f13);
        for (slot, before, after) in [(3, 1, 1), (2, 2, 2), (2, 1, 2)] {
            for change in [None, edit()] {
                let (mut editor, writes) = checked(slot, before, after, after);
                assert!(
                    editor
                        .checked_button(TARGET, change, Some(&expected))
                        .is_err()
                );
                assert_eq!(writes.get(), 0);
            }
        }
        for blank in [None, Some([0; 16]), Some([255; 16])] {
            let id = blank.unwrap_or_default()[0];
            let (mut editor, writes) = checked(2, id, id, id);
            assert!(
                editor
                    .checked_button(TARGET, edit(), Some(&reviewed(blank)))
                    .is_err()
            );
            assert_eq!(writes.get(), 0);
        }
        let (mut editor, writes) = checked(2, 1, 1, 2);
        assert!(
            editor
                .checked_button(TARGET, edit(), Some(&expected))
                .is_err()
        );
        assert_eq!(writes.get(), 1, "never replay a SET after losing the bank");
        let (mut editor, writes) = checked(2, 1, 1, 1);
        assert_eq!(editor.checked_button(TARGET, None, Some(&expected))?, f13);
        assert_eq!(
            editor.checked_button(TARGET, edit(), Some(&expected))?[3],
            105
        );
        assert_eq!(writes.get(), 1);
        Ok(())
    }

    #[test]
    fn boss_checks_both_switches_before_the_first_write_and_stops_after_lost_ack() -> Result<()> {
        use crate::product::boss::{Action, Change, MODEL};
        struct Pair {
            keys: [[u8; 7]; 2],
            fault: Option<u8>,
            log: Rc<Cell<u8>>,
            reply: [u8; 90],
        }
        impl Transport for Pair {
            fn send(&mut self, b: &[u8; 90]) -> Result<()> {
                assert_eq!((b[1], b[6]), (31, 2));
                let bytes = match b[7] {
                    0x84 => vec![3, 1, 4, 5],
                    op @ (12 | 140) => {
                        assert!(matches!(b[8..11], [0, 4 | 5, 1]));
                        let key = &mut self.keys[usize::from(b[9] - 4)];
                        if op == 12 {
                            self.log.set(self.log.get() + 1);
                            if self.fault == Some(b[9]) {
                                bail!("No ACK")
                            }
                            key.copy_from_slice(&b[11..18]);
                            assert_eq!(*key, [2, 2, 4, 43, 0, 0, 0]);
                            vec![]
                        } else {
                            [&b[8..11], &key[..]].concat()
                        }
                    }
                    _ => bail!("Unexpected request"),
                };
                self.reply = *b;
                self.reply[0] = 2;
                self.reply[5] = bytes.len() as u8;
                self.reply[8..8 + bytes.len()].copy_from_slice(&bytes);
                self.reply[88] = self.reply[2..88].iter().fold(0, |sum, x| sum ^ x);
                Ok(())
            }
            fn recv(&mut self) -> Result<[u8; 90]> {
                Ok(self.reply)
            }
        }
        for (custom, fault, expected) in [
            (true, None, 0),
            (false, None, 2),
            (false, Some(4), 1),
            (false, Some(5), 2),
        ] {
            let log = Rc::new(Cell::new(0));
            let mut keys = [[1, 1, 4, 0, 0, 0, 0], [1, 1, 5, 0, 0, 0, 0]];
            if custom {
                keys[1] = [2, 2, 0, 41, 0, 0, 0];
            }
            let link = Link {
                pid: MODEL,
                io: Box::new(Pair {
                    keys,
                    log: log.clone(),
                    fault,
                    reply: [0; 90],
                }),
            };
            let dpi = mouse_dpi(&PRODUCTS[&MODEL]).unwrap();
            let mut sess = Session::from_controls(link, vec![(dpi, Value::Dpi(800, 800))], None);
            let r = sess.boss(Change {
                previous: vec![(4, None), (5, None)],
                next: Action::Switch.shortcut().unwrap(),
            });
            assert_eq!(r.is_ok(), !custom && fault.is_none(), "{r:?}");
            assert_eq!(log.get(), expected);
            if fault == Some(5) {
                assert!(r.unwrap_err().to_string().contains("1 earlier"));
            }
        }
        Ok(())
    }

    #[test]
    fn distinct_ids_for_all_enabled_switches_on_compatible_routes() {
        for p in PRODUCTS.values().filter(|p| mouse_dpi(p).is_some()) {
            let mut ids = std::collections::BTreeSet::new();
            for b in p.layout().buttons.iter().filter(|b| b.enabled) {
                let Some(id) = physical(p, &b.input, &b.view) else {
                    panic!("Missing switch for {} / {} / {}", p.name, b.view, b.input);
                };
                assert!(ids.insert(id), "Aliased switch on {} / {}", p.name, b.id);
            }
        }
    }

    #[test]
    fn separate_physical_switches_from_output_and_display_order() {
        for pid in [0xe2, 0xe3, 0xea, 0xeb] {
            assert_eq!(
                physical(&PRODUCTS[&pid], "DKM_AI_PROMPT", "Top view"),
                Some(128)
            );
        }
        let p = &PRODUCTS[&PID];
        assert_eq!(physical(p, "DKM_AI_PROMPT", "Top view"), None);
        assert_eq!(physical(p, "RepeatScrollLeft", "Top view"), Some(52));
        assert_eq!(physical(p, "KEY_6", "Side view 2"), Some(85));
        assert_eq!(physical(p, "KEY_6", "Side view 3"), Some(69));
        assert_eq!(physical(p, "KEY_HYPEN", "Side view 3"), Some(74));
        assert_eq!(physical(p, "KEY_7", "Side view 2"), None);
        assert_eq!(
            physical(&PRODUCTS[&crate::model::WIRED], "Button4", "Top view"),
            None
        );
        assert_eq!(physical(&PRODUCTS[&0x257], "LeftClick", "Top view"), None);
    }

    #[test]
    fn horizontal_scroll_writes_the_switch_and_verifies_the_direction_on_both_routes() -> Result<()>
    {
        for pid in [0x8f, 0x90, 0x99, 0xa7, 0xa8] {
            for (id, value) in [(9, 104), (10, 105), (52, 104), (53, 105), (3, 104)] {
                let target = Target {
                    pid,
                    id,
                    shift: false,
                };
                let (mut session, writes) = for_target(target, Response::LengthEcho);
                let mut edit = key();
                edit.binding = Binding {
                    value,
                    ..Binding::new(ActionKind::Mouse)
                };
                let actual = session.button(target, Some(edit))?;
                assert_eq!(actual, [1, 2, value as u8, 0, 0, 0, 0]);
                let mut same = key();
                same.old = actual;
                same.binding = Binding::from_report(&actual).unwrap();
                session.button(target, Some(same))?;
                assert_eq!(writes.get(), 1);
            }
        }
        Ok(())
    }

    #[test]
    fn live_layer_recovery_needs_stable_actions_and_an_unchanged_sibling() -> Result<()> {
        for pid in [0x8f, 0x90, 0x99, 0xa7, 0xa8] {
            for shift in [false, true] {
                let t = Target { pid, id: 9, shift };
                let (mut s, writes) = for_target(t, Response::DelayedLayer);
                s.button(t, Some(key()))?;
                assert_eq!(writes.get(), 1);
                for bad in [Response::Changed, Response::BadLayer] {
                    let (mut s, writes) = for_target(t, bad);
                    assert!(s.button(t, Some(key())).is_err());
                    assert_eq!(writes.get(), 0);
                }
                let (mut s, writes) = for_target(t, Response::FixedLayer);
                s.button(t, Some(key()))?;
                assert_eq!(writes.get(), 1);
                let (mut s, writes) = for_target(t, Response::ClobberOther);
                assert!(s.button(t, Some(key())).is_err());
                assert_eq!(writes.get(), 1);
                let (mut s, writes) = for_target(t, Response::IgnoredLayer);
                assert!(s.button(t, Some(key())).is_err());
                assert_eq!(writes.get(), 0);
            }
        }
        Ok(())
    }

    #[test]
    fn local_wheel_trigger_verifies_both_layers_without_a_horizontal_mouse_code() -> Result<()> {
        for pid in [0x8f, 0x90, 0xa7, 0xa8] {
            for (id, usage) in [(9, 104), (10, 105)] {
                let t = Target {
                    pid,
                    id,
                    shift: false,
                };
                let (mut session, writes) = for_target(t, Response::FixedLayer);
                let mut edit = key();
                edit.binding = Binding {
                    value: usage,
                    ..Binding::new(ActionKind::Shortcut)
                };
                let report = session.button(t, Some(edit))?;
                assert_eq!(report, [2, 2, 0, usage as u8, 0, 0, 0]);
                assert_eq!(writes.get(), 1);
            }
        }
        Ok(())
    }

    #[test]
    fn fixed_layer_requires_distinct_live_actions_before_and_after_an_edit() -> Result<()> {
        for pid in [0x8f, 0x90] {
            for shift in [false, true] {
                let t = Target { pid, id: 9, shift };
                let (mut s, writes) = for_target(t, Response::IgnoredLayer);
                assert!(s.button(t, Some(key())).is_err());
                assert_eq!(writes.get(), 0);
                for mode in [Response::FixedLayer, Response::Normal] {
                    let (mut s, writes) = for_target(t, mode);
                    let mut edit = key();
                    edit.binding = Binding {
                        value: 9,
                        ..Binding::new(ActionKind::Mouse)
                    };
                    let result = s.button(t, Some(edit));
                    if mode == Response::Normal {
                        result?;
                        assert_eq!(writes.get(), 1);
                    } else {
                        assert!(result.is_err());
                        assert_eq!(writes.get(), 0);
                    }
                }
            }
        }
        Ok(())
    }

    #[test]
    fn naga_v2_alt_numpad_and_tilt_chords_reach_the_correct_switch_intact() -> Result<()> {
        // HID usage, not printable key or PC scan. Pad 3 differs from 3,
        // and physical Tilt Right (53) differs from the Right arrow (79).
        for pid in [0xa7, 0xa8] {
            for (id, mods, usage) in [
                (80, 4, 91),
                (81, 5, 9),
                (64, 64, 91),
                (53, 1, 79),
                (53, 0, 79),
            ] {
                let target = Target {
                    pid,
                    id,
                    shift: false,
                };
                let (mut s, writes) = for_target(target, Response::Normal);
                let mut edit = key();
                edit.binding = Binding::new(ActionKind::Shortcut);
                edit.binding.value = usage.into();
                edit.binding.mods = mods;
                let expected = [2, 2, mods, usage, 0, 0, 0];
                assert_eq!(s.button(target, None)?, ORIGINAL);
                assert_eq!(s.button(target, Some(edit))?, expected);
                assert_eq!(s.button(target, None)?, expected);
                assert_eq!(writes.get(), 1);
            }
        }
        Ok(())
    }

    #[test]
    fn one_write_and_no_blind_retries() {
        let (mut s, writes) = session(Response::Normal);
        assert_eq!(s.button(TARGET, None).unwrap(), ORIGINAL);
        assert_eq!(
            s.button(TARGET, Some(key())).unwrap(),
            Binding::default().encode().unwrap()
        );
        assert!(s.button(TARGET, Some(key())).is_err()); // stale
        assert_eq!(writes.get(), 1);
        for bad in [Response::LostAck, Response::Ignored] {
            let (mut s, writes) = session(bad);
            assert!(s.button(TARGET, Some(key())).is_err());
            assert_eq!(writes.get(), 1);
        }
    }

    #[test]
    fn reject_unverified_routes_controls_and_echoes() {
        for bad in [
            Response::Truncated,
            Response::Missing,
            Response::BadLayer,
            Response::Changed,
        ] {
            let (mut s, writes) = session(bad);
            assert!(s.button(TARGET, Some(key())).is_err());
            assert_eq!(writes.get(), 0);
        }
        let (mut s, writes) = session(Response::Normal);
        assert!(
            s.button(
                Target {
                    id: 1,
                    shift: false,
                    ..TARGET
                },
                Some(key())
            )
            .is_err()
        );
        assert!(
            s.button(
                Target {
                    pid: 0xA8,
                    ..TARGET
                },
                Some(key())
            )
            .is_err()
        );
        assert!(
            s.button(
                TARGET,
                Some(Edit {
                    binding: Binding::new(ActionKind::SavedSetting),
                    ..key()
                })
            )
            .is_err()
        );
        s.0.as_mut().unwrap().1.clear();
        assert!(s.button(TARGET, Some(key())).is_err());
        assert_eq!(writes.get(), 0);
    }

    #[test]
    fn live_profile_only_binds_a_verified_macro_copy() -> Result<()> {
        use crate::product::{Assignment, Layers, Profiles};
        use std::collections::BTreeMap;
        let target = Target {
            pid: 0x8f,
            id: 52,
            shift: false,
        };
        let p = &PRODUCTS[&target.pid];
        let input = p
            .layout()
            .buttons
            .iter()
            .find(|b| b.input == "RepeatScrollLeft")
            .unwrap();
        let mut set = Profiles::default();
        let mut layers = Layers::default();
        layers[0].insert(
            input.id.clone(),
            Assignment {
                binding: Binding::new(ActionKind::MacroRepeat),
                name: Some("Heal".into()),
            },
        );
        set.entries.insert("Work".into(), layers);
        for key in [5, 4] {
            let macros = [Sequence {
                name: "Heal".into(),
                steps: vec![Step::Down(key), Step::Up(key)],
            }];
            let plan =
                live::Plan::manual(p, &set, "Work", Some(12), Some(1), &macros, false)?.unwrap();
            let (session, writes) = for_target(target, Response::Normal);
            let link = session.0.unwrap().0;
            let result = live::Request { plan, focus: None }.apply_on(link, &mut BTreeMap::new());
            if key == 5 {
                let error = result.err().unwrap();
                assert!(error.to_string().contains("onboard copy"));
                assert_eq!(error.downcast_ref::<live::Step>(), Some(&live::Step::Macro));
                assert_eq!(writes.get(), 0);
            } else {
                result?;
                assert_eq!(writes.get(), 1);
            }
        }
        Ok(())
    }

    #[test]
    fn match_onboard_macro_by_name_and_steps_only() {
        let (mut s, writes) = session(Response::Normal);
        let macro_edit = |name: &str, k| Edit {
            binding: Binding::new(ActionKind::MacroRepeat),
            sequence: Some(Sequence {
                name: name.into(),
                steps: vec![Step::Down(k), Step::Up(k)],
            }),
            ..key()
        };
        assert!(s.button(TARGET, Some(macro_edit("heal", 4))).is_err());
        assert!(s.button(TARGET, Some(macro_edit("Heal", 5))).is_err());
        assert_eq!(writes.get(), 0);
        assert_eq!(
            s.button(TARGET, Some(macro_edit("Heal", 4))).unwrap(),
            [3, 3, 0, 7, 1, 0, 0]
        );
        assert_eq!(writes.get(), 1);
    }
}
