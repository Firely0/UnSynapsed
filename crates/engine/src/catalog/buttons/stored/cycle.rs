//! The profile switch can have the same factory action on both layers.
//! A fixed echo cannot justify changing just one of them. A user who
//! explicitly selected the factory action twice can restore both in a
//! full profile save. Never send a test assignment to prove a selector.
use super::{ActionKind, Assignment, Link, Record, StoredKeys, selectors};
use crate::{bindings::Binding, catalog::PRODUCTS, product::defaults};
use anyhow::{Context, Result, ensure};

pub(super) const PROFILE_BUTTON: u8 = 14;

#[derive(PartialEq, Eq)]
pub(super) enum Choice {
    Ordinary,
    Suggest,
    AlreadySet,
    Restore,
}

// Products 167 and 226 store DKM_SB_01 on both layers. Check the catalog
// and the actual connection, not a display name or an arbitrary Profile
// assignment. The caller already validated the plan and slot inventory.
pub(super) fn choice(
    link: &Link,
    slot: u8,
    id: u8,
    pair: &[Record],
    edits: &[Option<Assignment>; 2],
) -> Choice {
    let [a, b] = pair else {
        return Choice::Ordinary;
    };
    let [Some(normal), shifted] = edits else {
        return Choice::Ordinary;
    };
    if slot == 0
        || id != PROFILE_BUTTON
        || a.reported != b.reported
        || link.io.paired_receiver().is_some()
        || !selectors::bank_proof(link, slot)
        || normal.binding.kind != ActionKind::Profile
        || normal.binding.value != 4
        // Ignore editor fields that are not serialized for Profile.
        || shifted.as_ref().is_some_and(|s| s.binding.encode().ok() != normal.binding.encode().ok())
    {
        return Choice::Ordinary;
    }
    let p = &PRODUCTS[&link.pid];
    let Some(input) = p.layout().buttons.iter().find(|i| i.input == "DKM_SB_01") else {
        return Choice::Ordinary;
    };
    if ![false, true].into_iter().all(|shift| {
        input.layer_editable(p, shift) && defaults::is_original(p, &input.id, shift, normal)
    }) {
        return Choice::Ordinary;
    }
    // Unknown bytes, unresolved macros or a difference only in length
    // or padding are never a reason to relax the ordinary slot checks.
    if !pair.iter().all(|r| {
        selectors::factory_button(link.pid, id, r.action)
            || Binding::from_report(&r.action).is_some_and(|v| !v.kind.is_macro())
    }) || (a != b && !selectors::different(link.pid, id, a.action, b.action))
    {
        return Choice::Ordinary;
    }
    if pair.iter().all(|r| {
        Binding::from_report(&r.action)
            .is_some_and(|v| v.kind == ActionKind::Profile && v.value == 4)
    }) {
        return Choice::AlreadySet;
    }
    if shifted.is_some() {
        Choice::Restore
    } else {
        Choice::Suggest
    }
}

impl StoredKeys {
    pub(crate) fn restores_cycle(&self) -> bool {
        self.restore_cycle
    }

    // Run last. A genuinely distinct pair may be the only witness in
    // this slot. No other edit may rely on it after it becomes equal.
    pub(super) fn restore_profile_button(
        &self,
        link: &mut Link,
        mut guard: impl FnMut(&mut Link) -> Result<()>,
    ) -> Result<()> {
        let id = PROFILE_BUTTON;
        let route = self.route;
        let slot = self.slot;
        let layers = &self.edits[&id];
        let mut expected = self.original[&id].clone();
        ensure!(
            choice(link, slot, id, &expected, layers) == Choice::Restore,
            "Input {id} changed after review"
        );
        for (layer, assignment) in layers.iter().enumerate() {
            let next = Record {
                action: assignment
                    .as_ref()
                    .context("Missing mouse layer")?
                    .binding
                    .encode()?,
                ..expected[layer]
            };
            if next.matches(expected[layer]) {
                continue;
            }
            ensure!(
                route.inventory(link)?.contains(&id),
                "Input {id} disappeared"
            );
            let read = |link: &mut Link| route.observe_layers(link, slot, id, |_, _, _| Ok(()));
            ensure!(read(link)? == expected, "Input {id} changed after review");
            guard(link)?;
            let packet = next.packet(route.op, [slot, id, layer as u8]);
            let mut attempted = false;
            let result = link.set_tracked(route.tx, (2, route.op), &packet, || attempted = true);
            if let Err(err) = result {
                if attempted && guard(link).is_ok() {
                    // A late or missing acknowledgment is still a failed save.
                    // Only read back. Another review can finish a partial save.
                    let _ = read(link);
                }
                return Err(err).with_context(|| {
                    format!("Input {id} write unconfirmed. Read the profile again")
                });
            }
            let observed = read(link)?;
            ensure!(
                next.matches(observed[layer])
                    && observed[1 - layer].same_payload(expected[1 - layer]),
                "Input {id} write unconfirmed. Read the profile again"
            );
            expected = observed;
        }
        Ok(())
    }
}
