//! Fixed-selector mouse replies. Use the requested
//! address to decode the action only after verifying both selectors.
//! A saved slot never vouches for the live bank (or conversely).
use super::{Link, PRODUCTS, Record, Route, physical, spec};
use crate::bindings::{ActionKind, Binding};
use anyhow::{Context, Result, bail, ensure};

pub(super) fn v2(link: &Link) -> bool {
    match link.io.paired_receiver() {
        None => matches!(link.pid, 0x00a7 | 0x00a8),
        Some((receiver, _)) => link.pid == 0x00a8 && crate::pairing::supports(receiver, link.pid),
    }
}

// Only these connections may prove a fixed echo with another switch in
// the *same* bank. A live profile never vouches for a stored one.
pub(super) fn bank_proof(link: &Link, slot: u8) -> bool {
    if v2(link) {
        return true;
    }
    if link.io.paired_receiver().is_some() {
        return false;
    }
    match link.pid {
        // Naga X (#53, product 150) and Basilisk V3 (product 153).
        0x0096 => slot == 1,
        0x0099 => slot == 0,
        // #17, 00E3: live input 57 and stored input 14 returned
        // Standard for HyperShift. Product 226's getSingleButtonAssignment
        // uses the requested layer. Check each bank independently.
        0x00e3 => spec(link.pid).is_some_and(|s| slot <= s.slots),
        // Lancehead TE: numbered slots only.
        0x0060 => spec(link.pid).is_some_and(|s| (1..=s.slots).contains(&slot)),
        _ => false,
    }
}

pub(super) fn paired(link: &Link, slot: u8) -> bool {
    bank_proof(link, slot)
        || (matches!(link.pid, 0x008f | 0x0090) && link.io.paired_receiver().is_none())
}

// A length byte or leftover padding is not independent evidence. A
// recognized but unresolved macro opcode can distinguish two selectors,
// never authorize allocating or replacing a macro.
pub(super) fn different(pid: u16, id: u8, a: [u8; 7], b: [u8; 7]) -> bool {
    if a[0] != b[0] {
        return [a, b]
            .iter()
            .all(|v| ActionKind::from_report(v).is_some() || factory_button(pid, id, *v));
    }
    matches!((Binding::from_report(&a), Binding::from_report(&b)), (Some(x), Some(y)) if x != y)
}

// Synapse's model-specific RazerKey tables call the same switch by two
// numbers. For example, reading input 57 can return RazerKey 89. Accept a
// complete record only on its own switch and only as read evidence. This
// does not make an arbitrary RazerKey editable or exportable as a shortcut.
pub(super) fn factory_button(pid: u16, id: u8, action: [u8; 7]) -> bool {
    let [17, 1, key, 0, 0, 0, 0] = action else {
        return false;
    };
    let model = PRODUCTS[&pid].model;
    match model {
        226 => matches!(
            (id, key),
            (14, 80) | (96, 82) | (106, 84) | (57, 89) | (128, 210)
        ),
        167 => matches!((id, key), (14, 80) | (96, 82) | (109, 87)),
        153 => matches!((id, key), (14, 80) | (15, 81) | (96, 82) | (106, 84)),
        150 => (id, key) == (96, 82),
        96 => (id, key) == (14, 80),
        _ => false,
    }
}

// If the first Standard read after HyperShift repeats the last reply,
// only that exact sibling or a length-only discrepancy for a
// known action is eligible for a fresh check. Discard the suspect sample
// and require both original, unmodified records again in both directions.
// Every GET goes through the original observer (including macro scans).
pub(super) fn confirm_reverse(
    pid: u16,
    id: u8,
    layer: u8,
    [normal, shifted]: [Record; 2],
    reverse: Record,
    mut sample: impl FnMut(u8) -> Result<Record>,
) -> Result<bool> {
    let expected = if layer == 0 { normal } else { shifted };
    let delayed =
        layer == 0 && reverse == shifted && different(pid, id, normal.action, shifted.action);
    let size_only = reverse.reported == expected.reported
        && reverse.matches(expected)
        && Binding::from_report(&expected.action).is_some();
    if !delayed && !size_only {
        return Ok(false);
    }
    for i in [0, 0, 1, 1, 1, 0] {
        let expected = if i == 0 { normal } else { shifted };
        if sample(i)? != expected {
            return Ok(false);
        }
    }
    Ok(true)
}

// Only reuse evidence during a single read-only inventory pass. Every SET
// needs its own fresh check, including intermediate states and restoration.
#[derive(Default)]
pub(super) struct BankCheck(Option<(u16, u8, Option<u8>)>);

impl BankCheck {
    pub(super) fn read(
        &mut self,
        route: Route,
        link: &mut Link,
        slot: u8,
        id: u8,
    ) -> Result<Vec<Record>> {
        self.verified(route, link, slot, id)?
            .with_context(|| indistinguishable(id))
    }

    // An export or a reviewed profile may omit a stable but unproven pair. All other
    // failures, including a changing inventory, must abort the entire read.
    pub(super) fn verified(
        &mut self,
        route: Route,
        link: &mut Link,
        slot: u8,
        id: u8,
    ) -> Result<Option<Vec<Record>>> {
        let pair = route.observe_layers(link, slot, id, |_, _, _| Ok(()))?;
        Ok(self.proven(route, link, slot, id, &pair)?.then_some(pair))
    }

    pub(super) fn proven(
        &mut self,
        route: Route,
        link: &mut Link,
        slot: u8,
        id: u8,
        pair: &[Record],
    ) -> Result<bool> {
        if let [a, b] = pair
            && bank_proof(link, slot)
            && a.reported == b.reported
        {
            // The Lancehead TE echoes the last layer written to each
            // switch. Other mice require one consistent bank-wide mode.
            let mode = (!link.direct_lancehead_te()).then_some(a.reported);
            let key = (link.pid, slot, mode);
            if self.0 != Some(key) && !different(link.pid, id, a.action, b.action) {
                let proven = witness(route, link, slot, id, a.reported, &[])?;
                ensure!(
                    route.observe_layers(link, slot, id, |_, _, _| Ok(()))? == pair,
                    "The mouse button changed"
                );
                if !proven {
                    return Ok(false);
                }
            }
            self.0 = Some(key);
        }
        Ok(true)
    }
}

pub(super) fn skipped(label: &str) -> String {
    format!("Skipped {label}. The mouse did not distinguish Standard from HyperShift.")
}

pub(super) fn indistinguishable(id: u8) -> String {
    format!("Cannot distinguish Standard and HyperShift on input {id} with a fixed layer echo")
}

// In two wired V2 captures, all 180 GETs returned mode zero even for
// HyperShift. Most pairs had the same result. Check a different physical
// address in this bank, on this same transport. Try the 12-button plate
// first. Never issue a trial SET or use an address outside the inventory.
fn witness(
    route: Route,
    link: &mut Link,
    slot: u8,
    id: u8,
    mode: u8,
    exclude: &[u8],
) -> Result<bool> {
    let ids = route.inventory(link)?;
    ensure!(ids.contains(&id), "Input {id} disappeared");
    let p = &PRODUCTS[&link.pid];
    let s = *spec(link.pid).context("No profile storage")?;
    let any_mode = link.direct_lancehead_te();
    let mut candidates: Vec<_> = p
        .layout()
        .buttons
        .iter()
        .filter_map(|b| physical(p, s, b))
        .filter(|&other| other != id && ids.contains(&other) && !exclude.contains(&other))
        .collect();
    // The underside profile switch is outside the top view. On the
    // Lancehead TE it can distinguish layers even on a fresh profile.
    if any_mode && id != 14 && ids.contains(&14) && !exclude.contains(&14) {
        candidates.push(14);
    }
    candidates.sort_unstable_by_key(|n| (!(matches!(*n, 64..=75) || (any_mode && *n == 14)), *n));
    candidates.dedup();
    for other in candidates {
        // A quick comparison can rule a candidate out. Only a complete
        // repeated pair with a matching reverse pass can establish it.
        let (_, a) = route.sample(link, [slot, other, 0])?;
        let (_, b) = route.sample(link, [slot, other, 1])?;
        // An accurately echoed switch cannot prove a fixed echo. Only
        // the Lancehead TE can use another switch with a different echo.
        if a.reported != b.reported
            || (!any_mode && a.reported != mode)
            || !different(link.pid, other, a.action, b.action)
        {
            continue;
        }
        ensure!(
            route.observe_layers(link, slot, other, |_, _, _| Ok(()))? == [a, b],
            "Unstable layer replies for input {other} in slot {slot}"
        );
        ensure!(
            route.inventory(link)? == ids,
            "Device changed. Review the profile again"
        );
        return Ok(true);
    }
    Ok(false)
}

pub(super) fn projected(
    route: Route,
    link: &mut Link,
    slot: u8,
    id: u8,
    old: &[Record],
    actions: [[u8; 7]; 2],
    exclude: &[u8],
) -> Result<()> {
    if !bank_proof(link, slot) {
        return super::distinct(id, actions[0], actions[1]);
    }
    let [a, b] = old else {
        bail!("Missing mouse layer")
    };
    if different(link.pid, id, actions[0], actions[1])
        || !different(link.pid, id, a.action, b.action)
    {
        return Ok(());
    }
    // The target might be the last distinguishable pair. Verify another
    // one before collapsing it, so subsequent reads are still verifiable.
    let active = (slot == 0)
        .then(|| crate::catalog::onboard::active(link))
        .transpose()?;
    ensure!(
        witness(route, link, slot, id, a.reported, exclude)?,
        indistinguishable(id)
    );
    ensure!(
        route.observe_layers(link, slot, id, |_, _, _| Ok(()))? == old,
        "The mouse button changed"
    );
    if let Some(slot) = active {
        crate::catalog::onboard::guard(link, Some(slot))?;
    }
    Ok(())
}
