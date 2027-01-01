//! A single Save in Customize can set a live button without activating a
//! local profile. Remember only that switch, layer and output. Rebuild the
//! output from the selected profile, never from an untrusted saved report.
use super::*;
use crate::catalog::{Control, Session};
use serde::{Deserialize, Serialize};

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConfirmedButton {
    id: u8,
    shift: bool,
    action: [u8; 32],
}

fn stamp(action: &Output) -> Option<[u8; 32]> {
    let bytes = serde_json::to_vec(action).ok()?;
    ring::digest::digest(&ring::digest::SHA256, &bytes)
        .as_ref()
        .try_into()
        .ok()
}

impl ConfirmedButton {
    pub fn capture(target: Target, edit: &super::super::Edit) -> Option<Self> {
        let product = PRODUCTS.get(&target.pid)?;
        if target.id == 1
            || !Plan::available(product)
            || super::super::mouse_dpi(product).is_none()
            || edit.touches_turn()
            || edit.binding.kind == ActionKind::SavedSetting
        {
            return None;
        }
        let out = if edit.binding.kind.is_macro() {
            Output::Macro {
                binding: edit.binding.clone(),
                sequence: edit.sequence.clone()?,
            }
        } else {
            Output::Encoded(edit.binding.encode().ok()?)
        };
        Some(Self {
            id: target.id,
            shift: target.shift,
            action: stamp(&out)?,
        })
    }

    pub fn replace(self, buttons: &mut Vec<Self>) {
        buttons.retain(|b| (b.id, b.shift) != (self.id, self.shift));
        buttons.push(self);
    }

    fn matches(&self, k: &Key) -> bool {
        k.id == self.id && k.shift == self.shift && stamp(&k.action) == Some(self.action)
    }
}

impl Plan {
    pub(crate) fn confirmed_buttons(
        p: &Product,
        set: &Profiles,
        macros: &[Sequence],
        plate: Option<u8>,
        saved: &[ConfirmedButton],
        slot: Option<&Slot>,
    ) -> Option<Self> {
        if saved.is_empty()
            || !crate::catalog::restore::profile_scope(p.pid, slot)
            || !Self::available(p)
            || super::super::mouse_dpi(p).is_none()
        {
            return None;
        }
        let selected = set.entries.get(&set.selected)?;
        let mut layers = Layers::default();
        for b in &p.layout().buttons {
            let Some(id) = physical(p, &b.input, &b.view) else {
                continue;
            };
            for (layer, map) in selected.iter().enumerate() {
                if let Some(binding) = map.get(&b.id)
                    && saved.iter().any(|a| a.id == id && a.shift == (layer == 1))
                {
                    layers[layer].insert(b.id.clone(), binding.clone());
                }
            }
        }
        // Use the normal encoder, plate checks and action allowlist, but
        // keep unrelated profile DPI, macros and draft keys out of the plan.
        let mut plan = Self::build(p, &layers, plate, Some(macros), None).ok()??;
        plan.keys.retain(|key| saved.iter().any(|a| a.matches(key)));
        plan.plate = plan.keys.iter().find_map(|k| side_plate(p.pid, k.id));
        plan.expected_key = slot.filter(|s| s.id > 1).cloned();
        (!plan.keys.is_empty()).then_some(plan)
    }

    pub(crate) fn restore_buttons(self, session: &mut Session) -> Result<usize> {
        let (link, allowed) = session
            .0
            .take()
            .context("Read mouse controls before restoring buttons")?;
        let p = PRODUCTS.get(&link.pid).context("Unknown mouse")?;
        let dpi = super::super::mouse_dpi(p).context("Missing mouse control")?;
        ensure!(
            self.pid == link.pid
                && self.dpi.is_none()
                && self.manual.is_none()
                && allowed
                    .iter()
                    .any(|(c, v)| *c == dpi && matches!(v, crate::catalog::Value::Dpi(..))),
            "Mouse button restore requires a verified connection"
        );
        // Applied::select checks the slot, other layer, plate, inventory
        // and installed macro bodies, and rolls back a partial live change.
        // No stored button write or macro allocation is possible here.
        let changed = Applied::select(link, session.2, self, None, None)?;
        Ok(changed.changed_buttons())
    }

    pub(crate) fn button_control(&self) -> Option<Control> {
        super::super::mouse_dpi(PRODUCTS.get(&self.pid)?)
    }
}
