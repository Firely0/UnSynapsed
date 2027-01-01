//! A mouse can echo a new live assignment while standalone playback still
//! uses a different stored action. Offer one explicit edit to the linked
//! active slot. Never create slots, activate a profile or change device mode.
use super::{Assignment, Layers, Link, PRODUCTS, Record, StoredKeys, review_stored, spec};
use crate::{
    bindings::{ActionKind, Binding, key_action},
    catalog::{
        Session, Value,
        buttons::{Target, live, mouse_dpi},
        onboard, units,
    },
    model::{Library, MOUSE, Slot},
};
use anyhow::{Context, Result, ensure};

pub struct SlotEdit {
    target: Target,
    profile: String,
    input: String,
    binding: Binding,
    slot: Slot,
    unit: Option<units::Unit>,
    device: [u8; 16],
    live: Vec<Record>,
    stored: StoredKeys,
    approved: bool,
}

enum Check {
    BeforeWrite,
    AfterWrite,
}

pub(in crate::catalog::buttons) fn device(link: &mut Link) -> Result<[u8; 16]> {
    let raw = link.request(MOUSE, 0, 0x82, 22, &[])?;
    let serial = raw.split(|&b| b == 0).next().unwrap_or_default();
    ensure!(
        raw.len() == 22
            && serial.iter().all(u8::is_ascii_graphic)
            && serial
                .iter()
                .any(|b| b.is_ascii_alphanumeric() && *b != b'0'),
        "Could not identify the mouse"
    );
    let digest = ring::digest::digest(&ring::digest::SHA256, serial);
    Ok(digest.as_ref()[..16].try_into()?)
}

fn mouse(session: &mut Session, target: Target) -> Result<&mut Link> {
    let dpi = mouse_dpi(PRODUCTS.get(&target.pid).context("Unknown mouse")?)
        .context("Unsupported mouse")?;
    let (link, controls) = session.0.as_mut().context("Read controls first")?;
    ensure!(
        target.id != 1
            && link.pid == target.pid
            && link.io.paired_receiver().is_none()
            && controls
                .iter()
                .any(|(c, v)| *c == dpi && matches!(v, Value::Dpi(..))),
        "Read controls on the same mouse first"
    );
    Ok(link)
}

impl SlotEdit {
    pub fn target(&self) -> Target {
        self.target
    }
    pub fn slot(&self) -> u8 {
        self.slot.id
    }
    pub fn slot_name(&self) -> &str {
        &self.slot.label
    }
    pub fn profile(&self) -> &str {
        &self.profile
    }
    pub fn input_id(&self) -> &str {
        &self.input
    }
    pub fn binding(&self) -> &Binding {
        &self.binding
    }
    pub fn previous(&self) -> [u8; 7] {
        self.stored.original[&self.target.id][usize::from(self.target.shift)].action
    }
    pub fn approved(&self) -> bool {
        self.approved
    }

    /// Only the confirmation path can arm the one-shot ticket.
    pub fn approve(&mut self, lib: &Library) -> bool {
        self.approved = self.matches(lib);
        self.approved
    }

    /// Require a recorded device link and the exact saved layer. Two names
    /// looking alike is never permission to edit a stored profile.
    pub fn matches(&self, lib: &Library) -> bool {
        let model = PRODUCTS[&self.target.pid].model;
        lib.products.get(&model).is_some_and(|set| {
            set.selected == self.profile
                && set.onboard.get(&self.slot.id) == Some(&self.profile)
                && set.stored_slots.get(&self.slot.id) == Some(&self.slot)
                && set
                    .entries
                    .get(&self.profile)
                    .and_then(|layers| layers[usize::from(self.target.shift)].get(&self.input))
                    .is_some_and(|a| a.name.is_none() && a.binding == self.binding)
        })
    }

    fn check(&self, link: &mut Link, stage: Check) -> Result<()> {
        ensure!(
            self.unit == units::selected() && self.device == device(link)?,
            "The mouse changed. Review the assignment again."
        );
        if let Some(plate) = live::side_plate(self.target.pid, self.target.id) {
            ensure!(
                crate::wheel::plate(link)? == plate,
                "The side plate changed"
            );
        }
        let live = self.stored.route.layers(link, 0, self.target.id)?;
        // A SET can change the echoed selector for both banks. The read
        // above independently verifies the pair. After the sole stored SET
        // allow only this selector change, never a payload change.
        let unchanged = match stage {
            Check::BeforeWrite => live == self.live,
            Check::AfterWrite => {
                live.len() == self.live.len()
                    && live.iter().zip(&self.live).all(|(a, b)| a.same_payload(*b))
            }
        };
        ensure!(
            unchanged,
            "A live assignment changed. Read the button again."
        );
        let s = *spec(link.pid).context("No onboard mouse profiles")?;
        ensure!(
            onboard::occupied(link, s)?.contains(&self.slot.id),
            "The active slot is empty"
        );
        let (slot, driver) = onboard::active_key(link, self.slot.id)?;
        ensure!(
            !driver && slot == self.slot,
            "The mouse profile or mode changed"
        );
        Ok(())
    }
}

impl Session {
    /// Read-only. A successful live SET alone cannot establish which bank a
    /// physical switch uses. Offer the choice only when both banks are known.
    pub fn review_button_slot(
        &mut self,
        target: Target,
        report: [u8; 7],
        profile: String,
        binding: Binding,
    ) -> Result<SlotEdit> {
        let s = *spec(target.pid).context("No onboard mouse profiles")?;
        ensure!(
            s.protocol == "rz25"
                && s.tx == MOUSE
                && s.slots > 1
                && !profile.trim().is_empty()
                && !binding.kind.is_macro()
                && !matches!(
                    binding.kind,
                    ActionKind::Perfect180 | ActionKind::ProfileSlot
                )
                && key_action(binding.encode()?) == key_action(report),
            "Use the full onboard profile review for this assignment"
        );
        let p = &PRODUCTS[&target.pid];
        let input = target.input_id(p)?.to_owned();
        let layer = usize::from(target.shift);
        let mut layers = Layers::default();
        layers[layer].insert(
            input.clone(),
            Assignment {
                binding: binding.clone(),
                name: None,
            },
        );
        let id = self.2.context("Read the active slot first")?;
        let link = mouse(self, target)?;
        // An unrelated slot's name must not delay or invalidate a live edit.
        let (slot, driver) = onboard::active_key(link, id)?;
        ensure!(
            !driver && !slot.label.trim().is_empty() && slot.identifies_bank(),
            "Select a named standalone slot first"
        );
        let device = device(link)?;
        let stored = review_stored(link, s.tx, id, &layers)?;
        let live = stored.route.layers(link, 0, target.id)?;
        ensure!(
            live[layer].action == report && stored.len() == 1,
            "The live assignment changed"
        );
        let edit = SlotEdit {
            target,
            profile,
            input,
            binding,
            slot,
            unit: units::selected(),
            device,
            live,
            stored,
            approved: false,
        };
        ensure!(
            key_action(edit.previous()) != key_action(report)
                && Binding::from_report(&edit.previous())
                    .is_some_and(|b| !b.kind.is_macro() && b.kind != ActionKind::Perfect180),
            "No separate stored button edit available"
        );
        edit.check(link, Check::BeforeWrite)?;
        Ok(edit)
    }

    pub fn store_button(&mut self, edit: SlotEdit) -> Result<u8> {
        ensure!(edit.approved, "Confirm this stored assignment first");
        ensure!(self.2 == Some(edit.slot()), "The active slot changed");
        let link = mouse(self, edit.target)?;
        edit.check(link, Check::BeforeWrite)?;
        // StoredKeys revalidates the switch inventory and both stored layers,
        // sends one SET, then verifies both the target and its sibling.
        edit.stored.commit(link, &Default::default(), |link| {
            edit.check(link, Check::BeforeWrite)
        })?;
        edit.check(link, Check::AfterWrite)
            .context("Stored action confirmed. Refresh the live mouse profile")?;
        Ok(edit.slot())
    }
}
