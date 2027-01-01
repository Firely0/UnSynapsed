//! Reserve the physical sources of a running filter across device editors.
//! Take a claim before opening playback or changing device mode. The event
//! callbacks never wait for this lock.
use super::{Config, blocking::Keys};
use anyhow::{Result, ensure};
use std::{collections::BTreeSet, sync::Mutex};

type Registry = Mutex<BTreeSet<u8>>;
static SOURCES: Registry = Mutex::new(BTreeSet::new());

pub(super) struct Claim {
    registry: &'static Registry,
    keys: BTreeSet<u8>,
}

impl Claim {
    pub(super) fn foreground(config: &Config) -> Result<Self> {
        Self::acquire(&SOURCES, foreground_sources(config))
    }

    pub(super) fn shortcuts(keys: Keys) -> Result<Self> {
        Self::acquire(&SOURCES, keys.sources())
    }

    fn acquire(registry: &'static Registry, keys: impl IntoIterator<Item = u8>) -> Result<Self> {
        let mut claim = Self {
            registry,
            keys: BTreeSet::new(),
        };
        claim.extend(keys)?;
        Ok(claim)
    }

    // A former selection can still own an outstanding release. Retain those
    // sources until the old callback has drained and the hook is removed.
    fn extend(&mut self, keys: impl IntoIterator<Item = u8>) -> Result<()> {
        let new: BTreeSet<_> = keys
            .into_iter()
            .filter(|key| !self.keys.contains(key))
            .collect();
        let mut reserved = self.registry.lock().unwrap_or_else(|e| e.into_inner());
        ensure!(
            reserved.is_disjoint(&new),
            "Another input session uses one of these keys."
        );
        reserved.extend(&new);
        self.keys.extend(new);
        Ok(())
    }

    #[cfg(windows)]
    pub(super) fn include(&mut self, keys: Keys) -> Result<()> {
        self.extend(keys.sources())
    }
}

impl Drop for Claim {
    fn drop(&mut self) {
        let mut reserved = self.registry.lock().unwrap_or_else(|e| e.into_inner());
        for key in &self.keys {
            reserved.remove(key);
        }
    }
}

pub(super) fn foreground_sources(config: &Config) -> BTreeSet<u8> {
    let mut sources: BTreeSet<_> = config.sources().copied().collect();
    if config.legacy_macros().is_some() {
        sources.extend(crate::input_mode::legacy::USAGES);
    }
    // An Alt source can intercept any of the corresponding chords.
    if sources.contains(&0xe2) || sources.contains(&0xe6) {
        sources.extend([0x2b, 0x3d, 0x2c]);
    }
    #[cfg(any(windows, target_os = "linux"))]
    sources.extend(config.block.keys().sources());
    sources
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conflicting_filters_never_start_in_either_order() -> Result<()> {
        static REGISTRY: Registry = Mutex::new(BTreeSet::new());
        let pairs = Config {
            pairs: vec![[4, 7]],
            ..Default::default()
        };
        let mut mode_changes = 0;
        let mut installs = 0;
        for (usage, keys) in [
            (
                0x2b,
                Keys {
                    tab: true,
                    ..Keys::default()
                },
            ),
            (
                0x3d,
                Keys {
                    close: true,
                    ..Keys::default()
                },
            ),
            (
                0x2c,
                Keys {
                    space: true,
                    ..Keys::default()
                },
            ),
            (
                0x72,
                Keys {
                    copilot: true,
                    ..Keys::default()
                },
            ),
        ] {
            let _unrelated = Claim::acquire(&REGISTRY, foreground_sources(&pairs))?;
            assert!(Claim::acquire(&REGISTRY, [4]).is_err());
            let foreground = Claim::acquire(&REGISTRY, [usage])?;
            let start = |mode_changes: &mut usize| -> Result<Claim> {
                let claim = Claim::acquire(&REGISTRY, keys.sources())?;
                *mode_changes += 1;
                Ok(claim)
            };
            let before = mode_changes;
            assert!(start(&mut mode_changes).is_err());
            assert_eq!(mode_changes, before);
            drop(foreground);
            let blocker = start(&mut mode_changes)?;
            assert_eq!(mode_changes, before + 1);
            if Claim::acquire(&REGISTRY, [usage]).is_ok() {
                installs += 1;
            }
            assert_eq!(installs, 0);
            drop(blocker);
            assert!(Claim::acquire(&REGISTRY, [usage]).is_ok());
        }
        assert!(REGISTRY.lock().unwrap().is_empty());
        Ok(())
    }

    #[test]
    fn changing_shortcuts_keeps_held_keys_and_does_not_steal_other_claims() -> Result<()> {
        static REGISTRY: Registry = Mutex::new(BTreeSet::new());
        let mut tab = Claim::acquire(&REGISTRY, [0x2b])?;
        let f4 = Claim::acquire(&REGISTRY, [0x3d])?;
        assert!(tab.extend([0x2b, 0x3d, 0x2c]).is_err());
        assert!(Claim::acquire(&REGISTRY, [0x2c]).is_ok());
        assert!(Claim::acquire(&REGISTRY, [0x2b]).is_err());
        drop(f4);
        tab.extend([0x3d])?;
        assert!(Claim::acquire(&REGISTRY, [0x2b]).is_err());
        assert!(Claim::acquire(&REGISTRY, [0x3d]).is_err());
        drop(tab);
        assert!(REGISTRY.lock().unwrap().is_empty());
        Ok(())
    }
}
