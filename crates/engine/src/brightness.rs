//! Global Chroma gestures operate on each endpoint's *own* live level.
//! Keep raw values for toggles, including levels between percentage stops.
//! This state is volatile, scoped by connection, slot and playing scene.
use crate::{
    catalog::{backlight::Action, units::Unit},
    model::Slot,
    pairing::Inventory,
    studio::Program,
};
use anyhow::{Result, bail, ensure};
use std::collections::BTreeMap;

#[derive(Clone, Default, Debug)]
pub struct Turns(Vec<Action>);
impl Turns {
    pub fn push(&mut self, action: Action) -> bool {
        if self.0.len() == 128 {
            return false;
        }
        self.0.push(action);
        true
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    fn step(&self, mut raw: u8, mut last: Option<u8>) -> (u8, Option<u8>) {
        for &action in &self.0 {
            if action == Action::Toggle {
                if raw == 0 {
                    raw = last.take().unwrap_or(255);
                } else {
                    last = Some(raw);
                    raw = 0;
                }
                continue;
            }
            let n = percent(raw);
            let next = if action == Action::Up {
                n.saturating_add(1).min(100)
            } else {
                n.saturating_sub(1)
            };
            if next != n {
                if next == 0 {
                    last = Some(raw)
                } else {
                    last = None
                }
                raw = level(next);
            }
        }
        (raw, last)
    }
}

pub fn level(n: u8) -> u8 {
    ((u16::from(n.min(100)) * 255 + 50) / 100) as u8
}
pub fn percent(raw: u8) -> u8 {
    ((u16::from(raw) * 100 + 127) / 255) as u8
}

type Channel = (u16, Option<u8>, u8);
type Remembered = (Option<u64>, u8, Origin);

/// A dial burst can outlive a USB reconnect or a replacement of the
/// profile at the very same number. Keep this evidence in memory only.
#[derive(Clone, Copy, Default)]
pub struct Origin {
    unit: Option<Unit>,
    bank: Option<[u8; 16]>,
    dock: Option<Inventory>,
}
impl Origin {
    fn same(self, other: Self) -> bool {
        self.unit == other.unit
            && self.bank == other.bank
            && match (self.dock, other.dock) {
                (None, None) => true,
                (Some(a), Some(b)) => a.same_pairing(&b),
                _ => false,
            }
    }
}
#[derive(Default)]
pub struct Memory(BTreeMap<Channel, Remembered>);
#[derive(Clone, Copy)]
pub struct Scope<'a> {
    pub pid: u16,
    pub slot: Option<u8>,
    pub turns: &'a Turns,
    pub origin: Origin,
}

impl Scope<'_> {
    pub(crate) fn observe(&mut self, bank: Option<&Slot>, dock: Option<Inventory>) -> Result<()> {
        let id = bank.map(|k| k.id);
        let identity = bank.and_then(Slot::stable_identity);
        ensure!(
            self.slot.is_none_or(|expected| id == Some(expected))
                && self
                    .origin
                    .bank
                    .is_none_or(|expected| identity == Some(expected)),
            "Lighting profile changed"
        );
        ensure!(
            self.origin
                .dock
                .is_none_or(|expected| dock.is_some_and(|d| expected.same_pairing(&d))),
            "Receiver pairings changed. Check the receiver again."
        );
        self.slot = id;
        self.origin.bank = identity;
        self.origin.dock = dock;
        Ok(())
    }
}
impl Memory {
    pub fn retain(&mut self, ids: &[u16]) {
        self.0.retain(|&(id, _, _), _| ids.contains(&id));
    }
    pub fn forget(&mut self, pid: u16) {
        self.0.retain(|&(id, _, _), _| id != pid);
    }
    // Stage all values before the first write. On failure, try to restore
    // only the values this operation can still prove it owns.
    pub fn adjust(
        &mut self,
        scope: Scope<'_>,
        scene: Option<u64>,
        levels: &[(u8, u8)],
        mut update: impl FnMut(u8, u8, u8) -> Result<()>,
    ) -> Result<Vec<(u8, u8)>> {
        // A playback edit may need to undo an in-memory program change
        // even when rendering failed before any hardware transfer.
        self.adjust_channels(scope, scene, levels, |id, old, next, _| {
            (update(id, old, next), true)
        })
    }

    /// Each live channel uses a single brightness SET. On failure only
    /// an attempted, possibly accepted SET can authorize rollback of that
    /// channel. Earlier successful channels still need independent checks.
    pub(crate) fn adjust_live(
        &mut self,
        scope: Scope<'_>,
        levels: &[(u8, u8)],
        mut update: impl FnMut(u8, u8, u8, bool) -> Result<()>,
    ) -> Result<Vec<(u8, u8)>> {
        self.adjust_channels(scope, None, levels, |id, old, next, undo| {
            let (result, _, possible) =
                crate::link::track_edit(scope.pid, || update(id, old, next, undo));
            (result, possible)
        })
    }

    fn adjust_channels(
        &mut self,
        scope: Scope<'_>,
        scene: Option<u64>,
        levels: &[(u8, u8)],
        mut update: impl FnMut(u8, u8, u8, bool) -> (Result<()>, bool),
    ) -> Result<Vec<(u8, u8)>> {
        ensure!(
            !levels.is_empty() && !scope.turns.is_empty(),
            "No lighting targets"
        );
        let mut changes = Vec::new();
        let mut cache = Vec::new();
        for &(id, before) in levels {
            let key = (scope.pid, scope.slot, id);
            ensure!(
                !cache.iter().any(|(k, _)| *k == key),
                "Duplicate brightness channel"
            );
            let old = self
                .0
                .get(&key)
                .filter(|(token, _, owner)| *token == scene && owner.same(scope.origin))
                .map(|t| t.1);
            let (next, remember) = scope.turns.step(before, old);
            changes.push((id, before, next));
            cache.push((key, remember));
        }
        let mut restore = changes.len();
        let result = (|| {
            for (i, &(id, old, next)) in changes.iter().enumerate() {
                if old != next
                    && let (Err(error), possible) = update(id, old, next, false)
                {
                    restore = i + usize::from(possible);
                    return Err(error);
                }
            }
            // An idle blackout or an unchanged frame can leave the whole
            // edit in memory. Check before committing it for a future wake.
            crate::link::start_shortcut_write(scope.pid)
        })();
        if let Err(error) = result {
            let mut failed = 0;
            for &(id, old, next) in changes[..restore].iter().rev() {
                if old != next && update(id, next, old, true).0.is_err() {
                    failed += 1;
                }
            }
            if failed != 0 {
                bail!("{error:#}. Could not verify {failed} previous brightness levels.")
            }
            return Err(error);
        }
        for (key, value) in cache {
            if let Some(v) = value {
                self.0.insert(key, (scene, v, scope.origin));
            } else {
                self.0.remove(&key);
            }
        }
        Ok(changes.into_iter().map(|(id, _, raw)| (id, raw)).collect())
    }

    pub fn program(
        &mut self,
        scope: Scope<'_>,
        token: u64,
        channel: u8,
        before: u8,
        mut show: impl FnMut(u8) -> Result<()>,
    ) -> Result<u8> {
        // Program changes are for this playback only. Stop still restores
        // the original colors and the exact raw level read before playback.
        let values = self.adjust(
            scope,
            Some(token),
            &[(channel, level(before))],
            |_, _, raw| show(percent(raw)),
        )?;
        Ok(percent(values[0].1))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Action::*;
    #[test]
    fn a_reused_profile_number_or_arrival_cannot_inherit_an_old_toggle() -> Result<()> {
        let mut turns = Turns::default();
        turns.push(Toggle);
        let unit = Unit::new(809, b"keyboard", 1);
        let original = Origin {
            unit: Some(unit),
            bank: Some([3; 16]),
            dock: None,
        };
        let s = Scope {
            pid: 809,
            slot: Some(2),
            turns: &turns,
            origin: original,
        };
        for (origin, expected) in [
            (original, 87),
            (
                Origin {
                    bank: Some([5; 16]),
                    ..original
                },
                255,
            ),
            (
                Origin {
                    unit: Some(Unit::new(809, b"keyboard", 2)),
                    ..original
                },
                255,
            ),
            (
                Origin {
                    bank: None,
                    ..original
                },
                255,
            ),
        ] {
            let mut memory = Memory::default();
            let off = memory.adjust(s, None, &[(6, 87)], |_, _, _| Ok(()))?;
            let levels = memory.adjust(Scope { origin, ..s }, None, &off, |_, _, _| Ok(()))?;
            assert_eq!(levels, [(6, expected)]);
        }
        Ok(())
    }
    #[test]
    fn dial_events_move_one_point_and_restore_exact_levels() {
        let mut turns = Turns::default();
        turns.push(Up);
        assert_eq!(percent(turns.step(level(10), None).0), 11);
        turns.push(Down);
        assert_eq!(percent(turns.step(level(10), None).0), 10);
        let mut t = Turns::default();
        t.push(Toggle);
        let mut m = Memory::default();
        let s = Scope {
            pid: 809,
            slot: Some(2),
            turns: &t,
            origin: Default::default(),
        };
        let set = |_: u8, _: u8, _: u8| Ok(());
        let before = [(6, 25), (4, 139)];
        let off = m.adjust(s, None, &before, set).unwrap();
        assert_eq!(off, [(6, 0), (4, 0)]);
        assert_eq!(
            m.adjust(Scope { slot: Some(1), ..s }, None, &off, set)
                .unwrap(),
            [(6, 255), (4, 255)]
        );
        assert_eq!(m.adjust(s, None, &off, set).unwrap(), before);
        m.adjust(s, None, &before, set).unwrap();
        m.retain(&[]);
        assert_eq!(m.adjust(s, None, &off, set).unwrap(), [(6, 255), (4, 255)]);
        for _ in 1..128 {
            assert!(t.push(Up));
        }
        assert!(!t.push(Down));
        assert_eq!(t.step(0, None).0, 255)
    }
    #[test]
    fn an_expired_dial_reverts_the_program_without_sending_a_recovery_frame() {
        let mut turns = Turns::default();
        turns.push(Toggle);
        let scope = Scope {
            pid: 809,
            slot: None,
            turns: &turns,
            origin: Default::default(),
        };
        let mut memory = Memory::default();
        let mut displayed = vec![];
        let mut program = 45;
        let result = crate::link::with_shortcut_write(
            scope.pid,
            || bail!("resumed"),
            || {
                memory.program(scope, 7, 5, program, |level| {
                    program = level;
                    crate::link::start_shortcut_write(scope.pid)?;
                    displayed.push(level);
                    Ok(())
                })
            },
        );
        assert!(result.is_err());
        assert_eq!(program, 45);
        assert!(displayed.is_empty());
        assert!(memory.0.is_empty());
    }

    #[test]
    fn failed_zone_restores_first_and_does_not_commit_toggle() {
        let mut m = Memory::default();
        let mut t = Turns::default();
        t.push(Toggle);
        let s = Scope {
            pid: 2,
            slot: None,
            turns: &t,
            origin: Default::default(),
        };
        let mut raw = [7, 13];
        let r = m.adjust(s, None, &[(0, 7), (1, 13)], |id, old, next| {
            if id == 1 && next == 0 {
                bail!("external change")
            }
            let n = &mut raw[usize::from(id)];
            ensure!(*n == old || *n == next, "lost");
            *n = next;
            Ok(())
        });
        assert!(r.is_err());
        assert_eq!(raw, [7, 13]);
        assert!(m.0.is_empty());
    }
}

impl Program {
    pub fn brightness(&self) -> Result<u8> {
        match self {
            Self::Preset(l) => Ok(l.brightness()),
            Self::Layers(t) => Ok(t.level),
            Self::Catalog(_) | Self::Zones(_) => bail!("Profile brightness is per zone"),
        }
    }
    pub fn set_brightness(&mut self, n: u8) -> Result<()> {
        match self {
            Self::Preset(l) => {
                l.level = n;
                l.disabled = false;
            }
            Self::Layers(t) => t.level = n,
            Self::Catalog(_) | Self::Zones(_) => bail!("Profile brightness is per zone"),
        }
        Ok(())
    }
}

/// A burst captures its original endpoints. Redetection may remove a target,
/// never add a newly connected device to an already accepted gesture.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Targets {
    pub dedicated: Option<(u16, u8, Unit)>,
    pub products: BTreeMap<u16, (Unit, Option<u8>)>,
    pub identities: BTreeMap<u16, Slot>,
    pub dock: Option<Inventory>,
}
impl Targets {
    pub fn is_empty(&self) -> bool {
        self.dedicated.is_none() && self.products.is_empty()
    }
}

pub struct Request {
    pub targets: Targets,
    pub turns: Turns,
}
impl Request {
    pub fn scope(&self, pid: u16, unit: Unit, slot: Option<u8>) -> Scope<'_> {
        let key = self
            .targets
            .identities
            .get(&pid)
            .filter(|key| Some(key.id) == slot);
        Scope {
            pid,
            slot,
            turns: &self.turns,
            origin: Origin {
                unit: Some(unit),
                bank: key.and_then(Slot::stable_identity),
                dock: self.targets.dock.filter(|d| d.receiver == pid),
            },
        }
    }
}
#[derive(Default)]
pub struct Report {
    pub applied: Vec<(String, u8)>,
    pub errors: Vec<String>,
    pub refresh: Vec<u16>,
}

impl Report {
    pub fn record(&mut self, name: &str, result: Result<u8>) {
        match result {
            Ok(n) => self.applied.push((name.to_owned(), n)),
            Err(e) => self.errors.push(format!("{name} · {e:#}")),
        }
    }
    pub fn message(&self) -> String {
        let done = self
            .applied
            .iter()
            .map(|(name, n)| format!("{name} {n}%"))
            .collect::<Vec<_>>()
            .join(" · ");
        if self.errors.is_empty() {
            format!("Global brightness · {done}")
        } else {
            format!(
                "Brightness changed on {} outputs. {}",
                self.applied.len(),
                self.errors.join(" · ")
            )
        }
    }
}
