//! Merge independently compiled profiles into one focused player. A usage
//! can have only one owner, even on platforms with no device identity on
//! ordinary desktop events. Never resolve a conflict by picking a winner.
use super::*;

impl Config {
    pub fn with_mouse(mut self, mut other: Config) -> Result<Self> {
        ensure!(
            other.pairs.is_empty() && other.travel.is_none(),
            "Mouse profile cannot claim keyboard rules"
        );
        self.prepare_merge(&mut other)?;
        self.live_dpi = other.live_dpi;
        self.live_buttons = other.live_buttons.take();
        self.append_sources(other);
        Ok(self)
    }

    pub fn with_keyboard(mut self, mut other: Config) -> Result<Self> {
        ensure!(
            self.travel.is_none() && other.travel.is_none(),
            "Test analogue assignments on the device page"
        );
        ensure!(
            other.live_dpi.is_none() && other.live_buttons.is_none(),
            "Choose a matching device profile"
        );
        self.prepare_merge(&mut other)?;
        #[cfg(target_os = "linux")]
        {
            // A single keyboard may use its connection as a fallback. Once
            // another one joins, every switch needs an explicit owner.
            for profile in [&mut self, &mut other] {
                if let Some(pid) = profile.keyboard {
                    for &key in profile.pairs.iter().flatten() {
                        profile.owners.entry(key).or_insert(pid);
                    }
                    for key in linux::wayland::Mask::sources(profile.block.keys()) {
                        profile.owners.entry(key).or_insert(pid);
                    }
                }
            }
            self.keyboard = self.keyboard.or(other.keyboard);
        }
        if !other.pairs.is_empty() {
            ensure!(
                self.pairs.is_empty()
                    || (self.gaming_only == other.gaming_only
                        && self.local_gaming == other.local_gaming),
                "These key pairs use different Gaming Mode rules. Choose one device for the pairs."
            );
            self.gaming_only = other.gaming_only;
            self.local_gaming = other.local_gaming;
            self.pairs.append(&mut other.pairs);
            Pairs(self.pairs.clone()).validate()?;
        }
        #[cfg(any(windows, target_os = "linux"))]
        if other.block != Block::default() {
            ensure!(
                self.block == Block::default()
                    || self.fullscreen_shortcuts == other.fullscreen_shortcuts,
                "Use the same fullscreen rule for Gaming Mode shortcuts on both devices."
            );
            self.block.0 |= other.block.0;
            self.fullscreen_shortcuts = other.fullscreen_shortcuts;
        }
        self.append_sources(other);
        Ok(self)
    }

    fn claimed(&self) -> BTreeSet<u8> {
        let keys = claims::foreground_sources(self);
        #[cfg(target_os = "linux")]
        if device_scoped() {
            return keys
                .into_iter()
                .chain(linux::wayland::Mask::sources(self.block.keys()))
                .collect();
        }
        keys
    }

    fn prepare_merge(&mut self, other: &mut Self) -> Result<()> {
        ensure!(
            !self.requires_physical_buttons() && !other.requires_physical_buttons(),
            "Open Buttons on this mouse in Customize."
        );
        // An empty profile can still have useful diagnostics. Do not give
        // the link ownership of that device or suspend its desktop playback.
        for profile in [&mut *self, &mut *other] {
            if profile.empty() {
                profile.assignments.profiles.clear();
            }
        }
        ensure!(
            !other
                .assignments
                .profiles
                .iter()
                .any(|(pid, _)| self.includes(*pid)),
            "Choose one input profile per device."
        );
        ensure!(
            other.connections.iter().all(|(pid, source)| {
                !self.connections.contains_key(pid)
                    && !self.connections.values().any(|own| own == source)
            }),
            "Choose one input profile per device."
        );
        if let Some(&key) = self.claimed().intersection(&other.claimed()).next() {
            anyhow::bail!(
                "Both devices use {}. Choose one source for this key.",
                key_name(key)
            );
        }
        Ok(())
    }

    fn append_sources(&mut self, mut other: Self) {
        self.owners.append(&mut other.owners);
        self.connections.append(&mut other.connections);
        self.assignments.append(other.assignments);
    }

    pub(super) fn layered_sources(&self) -> BTreeMap<usize, u16> {
        let mut sources = BTreeMap::new();
        for rows in self.assignments.routes() {
            for (key, outputs) in rows {
                for target in outputs.iter().flatten() {
                    if let Output::Program(i) = target
                        && self.assignments.layered_actions.contains(i)
                    {
                        sources.insert(*i, self.owners.get(key).copied().unwrap_or_default());
                    }
                }
            }
        }
        sources
    }
}

impl Table {
    // Rebase every program before merging another device or another map.
    pub(super) fn append(&mut self, mut table: Self) {
        self.legacy_macros = self.legacy_macros.or(table.legacy_macros);
        let offset = self.actions.append(std::mem::take(&mut table.actions));
        for rows in table.routes_mut() {
            for v in rows.values_mut().flatten().flatten() {
                if let Output::Program(index) = v {
                    *index += offset;
                }
            }
        }
        for (key, mut indices) in table.interrupts {
            for i in &mut indices {
                *i += offset;
            }
            self.interrupts.insert(key, indices);
        }
        self.layered_actions.extend(
            table
                .layered_actions
                .into_iter()
                .map(|index| index + offset),
        );
        self.profiles.append(&mut table.profiles);
        self.routing.append(&mut table.routing);
        self.banks.append(&mut table.banks);
        self.labels.append(&mut table.labels);
        self.label_models.append(&mut table.label_models);
        self.skipped.append(&mut table.skipped);
        self.skipped_devices.append(&mut table.skipped_devices);
    }
}
