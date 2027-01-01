//! Allocate only unused IDs, after explicit approval. Catalog devices never
//! inherit the dedicated mouse's erase or recovery paths.
use super::*;
use crate::device::{MacroMemory, MacroStorage};

pub(crate) fn macro_bank(pid: u16) -> bool {
    spec(pid).is_some_and(|s| matches!(s.protocol, "rz25" | "oled") && s.allows_macro_bindings())
}

/// Use exactly the route, directory and button scan used for allocation.
/// This snapshot is for display only and cannot authorize a later upload.
pub(crate) fn storage(l: &mut Link) -> Result<MacroStorage> {
    let spec = supported(l)?;
    ensure!(macro_bank(l.pid), "No stored macros on this device");
    let before = inspect(l)?;
    ensure!(
        !before.driver,
        "Macro storage checks require standalone mode."
    );
    let slots = before.slots.keys().copied().collect::<Vec<_>>();
    let report = l.storage_snapshot(|l| buttons::macro_references(l, spec.tx, &slots))?;
    before.recheck(l)?;
    Ok(report)
}

impl Sequence {
    /// Resolve nested calls before checking the device. A mouse movement
    /// buried in a child must not make it into a keyboard profile.
    pub fn playable_on<'a>(
        &'a self,
        pid: u16,
        library: &[Self],
    ) -> Result<std::borrow::Cow<'a, Self>> {
        let seq = self.playable(library)?;
        if seq
            .steps
            .iter()
            .any(|s| matches!(s, crate::bindings::Step::MouseDelta(..)))
        {
            ensure!(
                spec(pid).is_some_and(|s| s.protocol == "rz25" && s.allows_macro_bindings())
                    && PRODUCTS.get(&pid).is_some_and(|p| p.family == "Mouse"),
                "Mouse deltas require onboard playback on a compatible mouse."
            );
        }
        Ok(seq)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::catalog) struct ResolvedMacro {
    pub id: u16,
    pub stamp: crate::device::MacroStamp,
}

impl ResolvedMacro {
    pub fn checked_id(self, l: &mut Link) -> Result<u16> {
        ensure!(
            l.macro_ids()?.contains(&self.id) && l.matches_macro_stamp(self.id, self.stamp)?,
            "The profile or macro changed. Review this assignment again."
        );
        Ok(self.id)
    }
}

#[derive(Default, Clone, Debug, PartialEq, Eq)]
pub(in crate::catalog) struct Plan {
    existing: BTreeMap<String, ResolvedMacro>,
    pending: BTreeMap<String, Sequence>,
    pub(super) retained: BTreeMap<String, Vec<u16>>,
    ids: BTreeSet<u16>,
}
impl Plan {
    // A manual activation just searched the directory for all requested
    // names. Re-read the exact match here instead of unrelated headers.
    // Review uses ascending IDs, live selection uses device order. On a
    // changed or differently ordered directory keep the ordinary search.
    pub fn recheck_match(
        &self,
        l: &mut Link,
        ids: &[u16],
        wanted: &Sequence,
    ) -> Result<Option<ResolvedMacro>> {
        if !self.ids.iter().eq(ids) {
            return Ok(None);
        }
        let Some(&found) = self.existing.get(&wanted.name) else {
            return Ok(None);
        };
        let candidate = l.macro_candidate(found.id)?;
        ensure!(
            candidate.name() == wanted.name
                && candidate.matching_stamp(wanted)? == Some(found.stamp),
            "The profile or macro changed. Review this assignment again."
        );
        Ok(Some(found))
    }

    pub fn matches(&self, ids: &BTreeMap<String, ResolvedMacro>) -> bool {
        self.pending.is_empty() && self.existing == *ids
    }
    pub fn missing(&self) -> impl Iterator<Item = &String> {
        self.pending.keys()
    }

    pub fn review(l: &mut Link, names: Vec<String>, local: &[Sequence]) -> Result<Self> {
        if names.is_empty() {
            return Ok(Self::default());
        }
        let spec = supported(l)?;
        ensure!(
            spec.allows_macro_bindings(),
            "This model does not support stored macro assignments"
        );
        let ids = l.macro_ids()?.into_iter().collect::<BTreeSet<_>>();
        let mut wanted = BTreeMap::new();
        for name in names {
            let mut candidates = local.iter().filter(|m| m.name == name);
            let seq = candidates
                .next()
                .with_context(|| format!("Missing local macro “{name}”"))?;
            ensure!(candidates.next().is_none(), "Duplicate macro name “{name}”");
            let seq = seq.playable_on(l.pid, local)?.into_owned();
            wanted.insert(name, seq);
        }
        let mut existing = BTreeMap::new();
        let mut retained = BTreeMap::<String, Vec<u16>>::new();
        for &id in &ids {
            if wanted.is_empty() {
                break;
            }
            let candidate = l.macro_candidate(id)?;
            if let Some(seq) = wanted.get(candidate.name()) {
                let name = seq.name.clone();
                if let Some(stamp) = candidate.matching_stamp(seq)? {
                    existing.insert(name.clone(), ResolvedMacro { id, stamp });
                    wanted.remove(&name);
                } else {
                    retained.entry(name).or_default().push(id);
                }
            }
        }
        retained.retain(|n, _| wanted.contains_key(n));
        let plan = Self {
            retained,
            existing,
            pending: wanted,
            ids,
        };
        if !plan.pending.is_empty() {
            plan.capacity(l)?;
        }
        Ok(plan)
    }

    fn capacity(&self, l: &mut Link) -> Result<u16> {
        let space = l.flash_space()?;
        let limit = space.limit;
        ensure!(
            self.ids.len() + self.pending.len() <= usize::from(limit).min(512),
            "Not enough macro slots"
        );
        let mut needed = 0usize;
        for m in self.pending.values() {
            let data = m.encode()?;
            needed += MacroMemory::allocation(data.len());
        }
        space.require(needed)?;
        Ok(limit)
    }

    pub fn resolve_checked(
        &self,
        l: &mut Link,
        inventory: &Inventory,
        check: impl Fn(&mut Link) -> Result<()>,
    ) -> Result<BTreeMap<String, ResolvedMacro>> {
        let mut out = self.existing.clone();
        if !self.pending.is_empty() {
            let limit = self.capacity(l)?;
            let spec = supported(l)?;
            let slots = inventory.slots.keys().copied().collect::<Vec<_>>();
            let reserved = buttons::reserved(l, spec.tx, &slots)?;
            let mut ids = self.ids.clone();
            let free = (1..=limit)
                .filter(|id| !reserved.contains(id) && !ids.contains(id))
                .take(self.pending.len())
                .collect::<Vec<_>>();
            ensure!(
                free.len() == self.pending.len(),
                "No safe unassigned macro slots"
            );
            for (seq, id) in self.pending.values().zip(free) {
                inventory.recheck(l)?;
                let (bytes, count) = seq.encode_and_count()?;
                let current = l.flash_space()?;
                ensure!(
                    current.limit == limit
                        && current.available >= MacroMemory::allocation(bytes.len()),
                    "Available memory changed"
                );
                check(l)?;
                // Checking the original buttons can read every linked macro.
                // An ID that was free before that scan may now be occupied.
                ensure!(
                    l.macro_ids()?.into_iter().collect::<BTreeSet<_>>() == ids,
                    "Macro slots changed after review"
                );
                inventory.check(l)?;
                let stamp = l.upload_into(id, seq, &bytes, count)?;
                ids.insert(id);
                out.insert(seq.name.clone(), ResolvedMacro { id, stamp });
            }
        }
        Ok(out)
    }
}

/// A one-button assignment may allocate one new macro, never replace a
/// previous one or write unrelated profile data. The ticket is in-memory,
/// tied to the device, assignments, active profile and exact macro events.
#[derive(Debug, PartialEq, Eq)]
pub struct ButtonUpload {
    inventory: Inventory,
    plan: Plan,
    target: buttons::Target,
    before: buttons::UploadTarget,
    binding: crate::bindings::Binding,
}
impl ButtonUpload {
    pub fn review(l: &mut Link, target: buttons::Target, edit: &buttons::Edit) -> Result<Self> {
        let seq = edit.sequence.as_ref().context("No macro selected")?;
        let inventory = inspect(l)?;
        let plan = Plan::review(l, vec![seq.name.clone()], std::slice::from_ref(seq))?;
        ensure!(
            plan.pending.len() == 1,
            "The macro list changed. Read this button again."
        );
        let before = target.upload_target(l, edit.old, &plan.ids)?;
        inventory.check(l)?;
        Ok(Self {
            inventory,
            plan,
            target,
            before,
            binding: edit.binding.clone(),
        })
    }
    pub fn earlier(&self) -> &[u16] {
        self.plan
            .retained
            .values()
            .next()
            .map_or(&[], Vec::as_slice)
    }
    pub fn store(&self, l: &mut Link, target: buttons::Target, edit: &buttons::Edit) -> Result<()> {
        ensure!(
            *self == Self::review(l, target, edit)?,
            "Device, assignment or macro changed. Review it again."
        );
        // The reference scan can visit every key in every bank. Confirm
        // the reviewed live assignment and active bank before allocating.
        let ids = self.plan.resolve_checked(l, &self.inventory, |link| {
            ensure!(
                target.upload_target(link, edit.old, &self.plan.ids)? == self.before,
                "Device, assignment or macro changed. Review it again."
            );
            self.inventory.check_identity(link, self.inventory.active)?;
            ensure!(
                profile_mode(link, supported(link)?)?
                    == (self.inventory.driver, self.inventory.short_mode),
                "Device mode changed"
            );
            Ok(())
        })?;
        let seq = edit.sequence.as_ref().context("No macro selected")?;
        ensure!(
            Plan::review(l, vec![seq.name.clone()], std::slice::from_ref(seq))?.matches(&ids),
            "The upload did not match the approved macro."
        );
        self.inventory.recheck(l)
    }
}
