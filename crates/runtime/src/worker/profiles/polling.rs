//! Only a confirmed edit or linked profile may arm automatic rate changes.
//! A shared receiver can keep the same selector and Hz when the underlying
//! bank is replaced, or when another controller takes driver mode.
use super::*;

pub(in crate::worker) struct RatePolicy {
    pub(in crate::worker) profile: Profile,
    key: Slot,
    mode: u8,
}

const CHANGED: &str = "Polling profile changed. Refresh the mouse.";

impl RatePolicy {
    pub(super) fn standalone(key: Slot, profile: Profile) -> Self {
        Self {
            profile,
            key,
            mode: 0,
        }
    }

    pub(super) fn standalone_owner(&self) -> bool {
        self.mode == 0
    }

    #[cfg(test)]
    pub(in crate::worker) fn default_bank(profile: Profile) -> Self {
        Self::standalone(Slot::named(1, "Default"), profile)
    }

    pub(in crate::worker) fn matches(&self, snapshot: &Snapshot) -> bool {
        snapshot.active_key().as_ref() == Some(&self.key)
    }

    fn verify(&self, link: &mut Link) -> Result<()> {
        ensure!(
            self.key.identifies_bank()
                && link.onboard_mode()? == self.mode
                && link.mouse_key(self.key.id)? == self.key
                && link.slot()? == self.key.id,
            CHANGED
        );
        Ok(())
    }

    pub(in crate::worker) fn set(
        &self,
        link: &mut Link,
        before: Polling,
        hz: u16,
    ) -> Result<Polling> {
        link.set_rate_guarded(before, hz, |l| self.verify(l))
    }

    // Prepare only an actual software rule, or a final return from a cap.
    // Ordinary manual edits must not depend on reading the device mode.
    pub(in crate::worker) fn edit(
        link: &mut Link,
        previous: Option<&Self>,
        seen: Option<&Slot>,
        before: Option<Polling>,
        fields: Fields,
        p: &Profile,
    ) -> Result<Option<Self>> {
        if previous.is_none() && !(fields.policy && p.smart || fields.cap && p.eco) {
            return Ok(None);
        }
        let before = before.context(CHANGED)?;
        let key = seen
            .filter(|k| k.identifies_bank())
            .context(CHANGED)?
            .clone();
        let mode = link.onboard_mode()?;
        ensure!(
            previous.is_none_or(|prev| prev.key == key && prev.mode == mode),
            CHANGED
        );
        ensure!(
            link.mouse_key(key.id)? == key && link.slot()? == key.id,
            CHANGED
        );
        let mut profile = previous.map_or_else(
            || Profile {
                hz: before.hz,
                ..Profile::default()
            },
            |old| old.profile.clone(),
        );
        if fields.rate {
            profile.hz = p.hz;
        }
        if fields.policy {
            profile.games.clone_from(&p.games);
            profile.game_hz = p.game_hz;
            profile.smart = p.smart;
        }
        if fields.low || fields.cap {
            profile.low = p.low;
        }
        if fields.cap {
            profile.eco = p.eco;
            profile.eco_hz = p.eco_hz;
        }
        Ok(
            (profile.smart || profile.eco || (!fields.rate && before.hz != profile.hz))
                .then_some(Self { profile, key, mode }),
        )
    }
}

// Choose and verify the incoming profile's live rate before publishing the
// snapshot. Retain the last known owner until the first possible SET.
pub(super) fn activate_rate(
    link: &mut Link,
    incoming: &RatePolicy,
    snap: &Snapshot,
    foreground: Option<(bool, String)>,
    previous: &mut Option<RatePolicy>,
) -> Result<Polling> {
    let rule = &incoming.profile;
    let focus = if rule.smart {
        foreground.or_else(|| {
            (rule.eco
                && snap.charging.active() == Some(false)
                && snap.battery.is_some_and(|n| n <= rule.low))
            .then(|| (false, String::new()))
        })
    } else {
        Some((false, String::new()))
    };
    let target =
        focus.and_then(|(full, app)| rule.desired(snap.battery, snap.charging, full, &app));
    link.verify()?;
    incoming.verify(link)?;
    let current = Polling::from_snapshot(link.polling_route(), snap)
        .context("Live polling rate cannot be changed on this connection")?;
    ensure!(
        incoming.matches(snap) && link.observe_polling(incoming.key.id)?.live() == Some(current),
        CHANGED
    );
    // Unknown focus keeps the confirmed rate. The normal tick can apply
    // the target when focus detection recovers.
    if let Some(target) = target.filter(|hz| *hz != current.hz) {
        link.set_rate_guarded(current, target, |l| {
            incoming.verify(l)?;
            // An unconfirmed SET might have taken effect. No retry or
            // restoration of the outgoing rule is safe after this point.
            *previous = None;
            Ok(())
        })
    } else {
        incoming.verify(link)?;
        Ok(current)
    }
}
