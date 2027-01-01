//! Manual local profiles share bank zero with the currently selected slot.
//! Track only this connection's verified overrides, never a stored mapping.
use super::*;
use crate::catalog::sensitivity::LiveDpi;

pub struct LocalState {
    slot: Slot,
    keys: BTreeMap<u16, [u8; 7]>,
    dpi: LiveDpi,
    /// Zones temporarily owned by this profile, independent of its slot.
    pub lighting: Option<u32>,
}

impl LocalState {
    pub fn on_slot(&self, key: &Slot) -> bool {
        self.slot == *key
    }
    pub fn read_lights(&self, link: &mut Link, snap: &mut Snapshot) -> Result<()> {
        ensure!(
            snap.active_key().as_ref() == Some(&self.slot),
            "The active profile changed"
        );
        // Keep the stored baseline separate. Unreadable live effects never
        // fall back to mirroring the colors of the underlying onboard bank.
        for &(id, name) in route(link.pid).model.zones {
            match link.read_light_raw(id, 0) {
                Ok((v, _)) => {
                    snap.profile.lights.insert(id, v);
                }
                Err(e) => {
                    snap.profile.lights.remove(&id);
                    snap.unavailable
                        .push(Unavailable::Zone(name, e.to_string()));
                }
            }
        }
        ensure!(
            link.slot()? == self.slot.id && link.mouse_key(self.slot.id)? == self.slot,
            "The active profile changed while reading local lighting"
        );
        Ok(())
    }
    pub fn change_dpi(&mut self, link: &mut Link, key: &Slot, dpi: [u16; 2]) -> Result<()> {
        ensure!(self.on_slot(key), "The active local profile changed");
        let mut check = link.prepare_apply(Area::Keys, &Profile::default())?;
        check.pin_live(link, key)?;
        let mut change = LiveDpi::apply_for(link, key.id, Some(key), dpi)?;
        check.verify(link)?;
        change.inherit(&self.dpi);
        self.dpi = change;
        Ok(())
    }

    pub fn assigned(&mut self, key: u16, report: [u8; 7]) {
        self.keys.insert(key, report);
    }

    /// Returning to the same stored slot does not generate a slot change.
    pub fn release(&self, link: &mut Link, slot: &Slot) -> Result<()> {
        if self.slot == *slot {
            let empty = Profile::default();
            let mut check = link.prepare_apply(Area::Keys, &empty)?;
            check.pin_live(link, slot)?;
            Self::switch(link, &check, slot, &empty, Some(self), None)?;
        }
        Ok(())
    }

    pub fn switch(
        link: &mut Link,
        check: &ApplyCheck,
        slot: &Slot,
        profile: &Profile,
        previous: Option<&Self>,
        dpi: Option<[u16; 2]>,
    ) -> Result<(Option<Self>, feedback::Applied)> {
        ensure!(
            check.destination() == 0
                && check.area == Area::Keys
                && profile.local_names().next().is_none(),
            "Expected resolved live assignments"
        );
        check.verify(link)?;
        let previous = previous.filter(|s| s.slot == *slot);
        let mut plan = link.key_plan(0, profile, false)?;
        let keys = plan
            .iter()
            .filter(|&&(k, old, next)| {
                profile.maps[&k].kind != ActionKind::SavedSetting
                    && (key_action(old) != key_action(next)
                        || previous.is_some_and(|s| s.keys.contains_key(&k)))
            })
            .map(|&(key, _, next)| (key, next))
            .collect();

        // If a new profile omits a button, restore the stored action only
        // while the live value is ours. Leave other edits and absent plates alone.
        if let Some(prev) =
            previous.filter(|s| s.keys.keys().any(|k| !profile.maps.contains_key(k)))
        {
            let ids = link.keys()?;
            let mut reset = Profile::default();
            for &key in prev.keys.keys() {
                if !profile.maps.contains_key(&key) && ids.contains(&(key as u8)) {
                    reset
                        .maps
                        .insert(key, Binding::new(ActionKind::SavedSetting));
                }
            }
            plan.extend(
                link.key_plan(0, &reset, false)?
                    .into_iter()
                    .filter(|(key, old, _)| key_action(*old) == key_action(prev.keys[key])),
            );
        }
        check.verify(link)?;
        let change = match dpi {
            Some(pair) => Some(LiveDpi::apply_for(link, slot.id, Some(slot), pair)?),
            None => previous
                .context("No active local profile")?
                .dpi
                .release(link)?,
        };
        let mut applied = feedback::Applied::default();
        if dpi.is_some() {
            applied.live_keys(&plan);
        }
        if let Err(error) = link.commit_keys(check, 0, plan) {
            if let Some(change) = change
                && let Err(restore) = check.verify(link).and_then(|()| change.restore(link))
            {
                bail!("{error:#}. Could not verify DPI restoration. {restore:#}");
            }
            return Err(error);
        }
        let active = change.filter(|_| dpi.is_some()).map(|mut dpi| {
            if let Some(prev) = previous {
                dpi.inherit(&prev.dpi);
            }
            Self {
                slot: slot.clone(),
                keys,
                dpi,
                lighting: None,
            }
        });
        Ok((active, applied))
    }
}
