//! A reviewed transfer writes one persistent slot. It never depends on an
//! application listening to mouse events or reapplying profiles on a timer.
use super::*;
mod export;
#[cfg(any(test, feature = "test-support"))]
pub use export::mouse as simulated_mouse;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OnboardRequest {
    pub slot: u8,
    pub profile: Profile,
    pub macros: Vec<Sequence>,
    pub cycle: bool,
    pub expected: Option<Slot>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OnboardReview {
    pub request: OnboardRequest,
    pub active: u8,
    pub mode: u8,
    pub slots: BTreeMap<u8, String>,
    pub key: Option<Slot>,
    pub missing: Vec<PendingUpload>,
    pid: u16,
}

impl OnboardReview {
    /// The slot stores only the desktop rate for this connection. Keep
    /// live receiver overrides and the in-game policy out of the preview.
    pub fn desktop_rate(&self) -> u16 {
        self.request.profile.rates(self.pid)[0]
    }
}

impl OnboardRequest {
    pub fn prepared(&self) -> Profile {
        let mut p = self.profile.clone();
        if self.cycle {
            for key in [14, 128] {
                p.maps.insert(
                    key,
                    Binding {
                        kind: ActionKind::Profile,
                        value: 4,
                        ..Default::default()
                    },
                );
                p.macro_names.remove(&key);
            }
        }
        p
    }
}

impl Link {
    pub fn review_onboard(&mut self, request: OnboardRequest) -> Result<OnboardReview> {
        ensure!(
            matches!(self.pid, WIRED | DONGLE | DOCK),
            "Unsupported onboard profile protocol"
        );
        let p = request.prepared();
        ensure!(
            p.target == Target::Mouse && (1..=5).contains(&request.slot),
            "Invalid mouse profile destination"
        );
        p.validate(&self.polling_route())?;
        p.device_keys_ready()?;
        self.verify()?;
        let active = self.slot()?;
        let mode = self.onboard_mode()?;
        self.check_polling_link(p.rates(self.pid)[0])?;
        let mut slots = BTreeMap::new();
        for id in self.onboard_ids()? {
            slots.insert(
                id,
                self.onboard_name(id)
                    .with_context(|| format!("Cannot verify the name of slot {id}"))?,
            );
        }
        ensure!(
            slots.contains_key(&active),
            "Active profile is missing from the mouse"
        );
        let destination = if slots.contains_key(&request.slot) {
            request.slot
        } else {
            active
        };
        let key = if slots.contains_key(&request.slot) {
            Some(self.mouse_key(request.slot)?)
        } else {
            None
        };
        let missing = self.review_profile_keys(destination, &p, &request.macros)?;
        ensure!(
            self.slot()? == active,
            "Active profile changed during review"
        );
        Ok(OnboardReview {
            request,
            active,
            mode,
            slots,
            key,
            missing,
            pid: self.pid,
        })
    }

    pub fn store_onboard(
        &mut self,
        approved: &OnboardReview,
        before_write: impl FnOnce(&mut Self) -> Result<()>,
    ) -> Result<()> {
        let r = &approved.request;
        let slot = r.slot;
        let p = r.prepared();
        ensure!(
            self.review_onboard(r.clone())? == *approved,
            "Mouse or macro inventory changed. Review this transfer again."
        );
        let active = approved.active;
        if let Some(name) = approved.slots.get(&slot) {
            ensure!(
                slot == 1
                    || name == &p.name
                    || r.expected
                        .as_ref()
                        .zip(approved.key.as_ref())
                        .is_some_and(|(want, actual)| want.matches(actual)),
                "Slot {slot} belongs to a different profile"
            );
        }
        // A stale confirmation must leave any active lighting session intact.
        before_write(self)?;
        ensure!(self.slot()? == active, "Active profile changed");
        if !approved.slots.contains_key(&slot) {
            self.create_onboard(slot, &p.name, active)?;
        }
        let store = (|| -> Result<()> {
            // Newly allocated slots expose factory assignments only after
            // creation. Check both layers before editing their settings.
            for (key, before, after) in self.key_plan(slot, &p, true)? {
                if key_action(before) != key_action(after) || p.macro_names.contains_key(&key) {
                    self.key(slot, key ^ 256)?;
                }
            }
            self.store_profile_settings(slot, active, &p)?;
            self.store_profile_keys(slot, active, &p, &r.macros, &approved.missing)?;
            ensure!(self.slot()? == active, "Active profile changed");
            self.set_onboard_mode(0)?;
            ensure!(
                self.onboard_ids()?.contains(&slot)
                    && (slot == 1
                        || self.onboard_name(slot)?
                            == approved.slots.get(&slot).unwrap_or(&p.name).as_str()),
                "Stored profile identity changed"
            );
            Ok(())
        })();
        store.with_context(|| {
            format!("Slot {slot} may be partially updated. Check the mouse before retrying")
        })
    }
}
