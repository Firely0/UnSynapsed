//! Recover submitted fan commands and give temporary cooling sessions back
//! to the controller. A lost reply alone cannot establish ownership.
use super::*;

// A missing limit or unknown charger rating doesn't prove that a
// different live speed is invalid. Only a measured violation does.
fn outside_limits(target: u8, range: Option<Limits>, adapter: Option<[u8; 2]>) -> bool {
    range.is_some_and(|limits| !limits.allows(target))
        || adapter
            .and_then(|[a, b]| watts(a).zip(watts(b)))
            .is_some_and(|(actual, required)| actual < required)
}

impl FanWrites {
    fn can_release_manual(&self, old: Setting, manual: Setting) -> bool {
        if manual.pid != old.pid
            || manual.code != old.code
            || !manual.fixed()
            || manual.battery != old.battery
            || manual.max_fan != old.max_fan
            || manual.fans.map(|f| f.id) != old.fans.map(|f| f.id)
        {
            return false;
        }
        // A lost mode reply can leave some or all speeds unsampled.
        // A stable new speed is not ours just because we saw it twice.
        let mut unknown = false;
        for (i, fan) in manual.fans.iter().enumerate() {
            match self.initial[i] {
                Some(speed) if speed != fan.target => return false,
                None if old.fans[i] != *fan => unknown = true,
                _ => (),
            }
        }
        if unknown {
            return manual
                .fans
                .iter()
                .any(|f| f.id != 0 && outside_limits(f.target, manual.limits, manual.adapter));
        }
        manual.fans != old.fans || !old.targets_fit(manual.limits) || !manual.adequate()
    }

    // An individual mode restore could also switch the other fan. Unless
    // the selectors proved independent, require its original manual setting.
    // A speed-only pair also cannot latch if its peer has left manual mode.
    fn check_manual_peers(&self, link: &mut Link, old: Setting, index: usize) -> Result<()> {
        if self.separate {
            return Ok(());
        }
        for j in old.peers(index) {
            let peer = old.fans[j];
            if self.mode[index] || self.target[j] {
                ensure!(read_mode(link, peer.id)? == (old.code, true), CHANGED);
            }
            if self.mode[index] {
                ensure!(read_byte(link, 0x81, peer.id)? == peer.target, CHANGED);
            }
        }
        Ok(())
    }

    // Separate mode selectors can still share an RPM register. Do not
    // rely on one reading when a delayed report can survive a lost SET.
    fn check_speed_restore(link: &mut Link, old: Setting, i: usize, current: u8) -> Result<()> {
        for j in old.peers(i) {
            let other = old.fans[j];
            let shared = other.target == old.fans[i].target;
            for _ in 0..2 {
                let mode = read_mode(link, other.id)?;
                if shared {
                    ensure!(mode == (old.code, true), CHANGED);
                }
                if mode.1 {
                    let speed = read_byte(link, 0x81, other.id)?;
                    // If the peer moved, only different speeds both before
                    // and after the SET provide evidence of a split pair.
                    ensure!(
                        speed == other.target || (!shared && speed != current),
                        CHANGED
                    );
                }
            }
        }
        Ok(())
    }

    // Auto has no speed to compare if a mode reply was lost before
    // apply_targets. Observe all reachable targets before the first
    // release so a change to a later selector can still stop its SET.
    pub(super) fn observe_manual(&mut self, link: &mut Link, current: Setting) {
        if !current.fixed() {
            return;
        }
        for (i, fan) in current.fans.iter().enumerate() {
            if self.mode[i]
                && self.initial[i].is_none()
                && !self.target[i]
                && confirm_mode(link, fan.id, (current.code, false), (current.code, true)).is_ok()
            {
                self.initial[i] = read_byte(link, 0x81, fan.id).ok();
            }
        }
    }

    pub(super) fn owns_target(
        &self,
        link: &mut Link,
        i: usize,
        previous: u8,
        fan: Fan,
    ) -> Result<bool> {
        if previous == 0 && self.initial[i].is_none() {
            // Only a change between automatic presets has no speed
            // to check. Never infer a missing manual speed.
            ensure!(fan.target == 0, CHANGED);
            return Ok(self.mode[i]);
        }
        let before = self.initial[i].unwrap_or(previous);
        let mut observed = read_byte(link, 0x81, fan.id)?;
        if self.target[i] && !self.confirmed[i] && observed == before && before != fan.target {
            settle(200);
            observed = read_byte(link, 0x81, fan.id)?;
        }
        // Positive readback relinquishes the preceding curve sample. A
        // single stale reply must not release a newly chosen manual speed.
        let ours = (self.target[i] && observed == fan.target)
            || (!self.confirmed[i] && observed == before);
        Ok(ours && read_byte(link, 0x81, fan.id)? == observed)
    }
}

// 0D/80 lists fan IDs and 0D/82 reports mode, not who selected it. If
// the first mode reply is lost, a mirrored SET looks exactly like an
// independent edit of the other fan. Never claim that peer from equality.
pub(super) fn return_auto(
    link: &mut Link,
    current: Setting,
    original_code: u8,
    separate: bool,
    mut code_for: impl FnMut(&mut Link, usize, Fan) -> Result<Option<u8>>,
) -> Vec<&'static str> {
    let mut failed = Vec::new();
    let mut submitted = Vec::new();
    let fans = current
        .fans
        .into_iter()
        .enumerate()
        .filter(|(_, f)| f.id != 0);
    let grouped = !separate;
    'release: for (i, fan) in fans.clone() {
        if grouped {
            for (j, peer) in fans.clone().filter(|(j, _)| *j != i) {
                let ready = match code_for(link, j, peer) {
                    Ok(Some(_)) => true,
                    // A mirrored switch on unplug may already have put
                    // this peer in its battery-specific automatic mode.
                    Ok(None) => read_mode(link, peer.id).is_ok_and(|(code, manual)| {
                        !manual && (code == original_code || submitted.contains(&(peer.id, code)))
                    }),
                    Err(_) => false,
                };
                if !ready {
                    failed.push(fan_name(peer.id));
                    break 'release;
                }
            }
        }
        let mut sent = false;
        let result = code_for(link, i, fan).and_then(|code| {
            if let Some(code) = code {
                send_mode(link, fan.id, (code, false), &mut sent)?;
                submitted.push((fan.id, code));
            }
            Ok(())
        });
        if result.is_err() {
            failed.push(fan_name(fan.id));
            // A refused selector must not be changed through a mirror.
            // A lost reply can still require the rest of a latched set.
            if grouped && !sent {
                break;
            }
        }
    }
    if !submitted.is_empty() {
        settle(200);
    }
    for (id, code) in submitted {
        if confirm_mode(link, id, (current.code, current.fixed()), (code, false)).is_err() {
            failed.push(fan_name(id));
        }
    }
    if grouped && !failed.is_empty() {
        // A blocked release can leave the whole group in manual control.
        return fans.map(|(_, f)| fan_name(f.id)).collect();
    }
    failed
}

pub(super) fn auto_warning(failed: &[&str]) -> String {
    format!(
        "Check fan control immediately. Auto could not be confirmed for {}",
        failed.join(", ")
    )
}

// Only an independently selectable fan can be released here. The
// caller rechecks the fan list, peers, mode and speed before the SET.
fn invalid_manual_speed(link: &mut Link, power: Power, old: Setting, id: u8) -> Result<Option<u8>> {
    let sample = |link: &mut Link| {
        ensure!(
            power()? == old.battery && read_mode(link, id)? == (old.code, true),
            CHANGED
        );
        let speed = read_byte(link, 0x81, id)?;
        ensure!(speed > 0, CHANGED);
        Ok((speed, limits(link)?, adapter_rating(link, old.battery)?))
    };
    let (speed, limits, adapter) = sample(link)?;
    Ok(
        (outside_limits(speed, limits, adapter) && sample(link)? == (speed, limits, adapter))
            .then_some(speed),
    )
}

// A failed exchange might have taken effect. Restore only an attributable
// intermediate state on the same controller, source and physical fan.
fn restore_fixed(
    link: &mut Link,
    power: Power,
    from: Setting,
    to: Setting,
    writes: &FanWrites,
    index: usize,
) -> Result<()> {
    let fan = from.fans[index];
    let id = fan.id;
    ensure_power(link, power, from)?;
    ensure!(
        read_ids(link)? == from.fans.map(|x| x.id),
        "Fan list changed"
    );
    let mut now = read_mode(link, id)?;
    if now == (from.code, true) && read_byte(link, 0x81, id)? == fan.target {
        // A timed-out SET may still commit after one stale reply.
        settle(200);
        now = read_mode(link, id)?;
        if now == (from.code, true) && read_byte(link, 0x81, id)? == fan.target {
            return Ok(());
        }
    }
    ensure!(now == (to.code, to.fixed()), "Another mode was selected");
    if to.fixed() {
        ensure!(
            read_byte(link, 0x81, id)? == to.fans[index].target,
            "Fan speed changed"
        );
    }
    // Switching modes invalidates the previous RPM range. Return to
    // automatic control before considering any previous fixed speed.
    if now.0 != from.code {
        // Even a peer already at its original speed would lose Manual
        // if this intermediate Auto switch were mirrored.
        ensure!(writes.separate || from.fans[1].id == 0, CHANGED);
        set_mode(link, id, from.code, false, &mut false)?;
    }
    ensure!(
        limits(link)?.is_some_and(|v| v.allows(fan.target)),
        "Previous speed is outside the new range"
    );
    ensure_power(link, power, from)?;
    writes.check_manual_peers(link, from, index)?;
    ensure!(read_mode(link, id)? == (from.code, to.fixed()), CHANGED);
    let release = |link: &mut Link, previous: u8| -> Result<()> {
        // The Balanced automatic preset can still be used on a weak
        // adapter. Check the power requirements of the actual fallback.
        let mut auto = from;
        auto.set_rpm(0);
        ensure_power(link, power, auto)?;
        ensure!(read_ids(link)? == from.fans.map(|x| x.id), CHANGED);
        // A speed-only edit proves nothing about independent mode
        // selectors. A fallback to Auto must not change a manual peer.
        if !writes.separate {
            for peer in from.fans.into_iter().filter(|p| p.id != 0 && p.id != id) {
                ensure!(read_mode(link, peer.id)? == (from.code, false), CHANGED);
            }
        }
        ensure!(
            read_mode(link, id)? == (from.code, true) && read_byte(link, 0x81, id)? == previous,
            CHANGED
        );
        set_mode(link, id, from.code, false, &mut false)
    };
    if !now.1 || now.0 != from.code {
        let mut sent = false;
        if let Err(error) = set_mode(link, id, from.code, true, &mut sent) {
            // The controller may have entered Manual with a narrower
            // range. Never repeat the switch or send a compensating RPM.
            if sent && let Ok(Some(speed)) = invalid_manual_speed(link, power, from, id) {
                release(link, speed)?;
            }
            return Err(error);
        }
    }
    let previous = read_byte(link, 0x81, id)?;
    ensure!(
        !to.fixed() || previous == to.fans[index].target,
        "Fan speed changed"
    );
    if !to.fixed() {
        // The EC can publish different limits when Manual takes effect.
        // Do not reuse the automatic range for the compensating speed.
        if !limits(link).is_ok_and(|v| v.is_some_and(|l| l.allows(fan.target))) {
            release(link, previous)?;
            bail!("Cannot verify the previous speed range");
        }
        if let Err(error) = ensure_power(link, power, from) {
            release(link, previous)?;
            return Err(error);
        }
        ensure!(
            read_ids(link)? == from.fans.map(|x| x.id)
                && read_mode(link, id)? == (from.code, true)
                && read_byte(link, 0x81, id)? == previous,
            CHANGED
        );
        if previous == fan.target {
            return Ok(());
        }
    }
    if let Err(e) = FanWrites::check_speed_restore(link, from, index, previous) {
        if !to.fixed() && writes.separate {
            release(link, previous)?;
        }
        return Err(e);
    }
    ensure!(
        read_mode(link, id)? == (from.code, true) && read_byte(link, 0x81, id)? == previous,
        CHANGED
    );
    if let Err(e) = set_byte(link, 1, id, fan.target) {
        // The compensating SET can also lose its acknowledgement. Only
        // return to Auto if the unsuccessful intermediate target remains.
        let mut current = read_byte(link, 0x81, id)?;
        if current == previous {
            settle(200);
            current = read_byte(link, 0x81, id)?;
        }
        if read_mode(link, id)? == (from.code, true) {
            if current == fan.target {
                return Ok(());
            }
            if current == previous {
                release(link, previous)?;
            }
        }
        return Err(e);
    }
    Ok(())
}

// A mode change may leave one selector on the previous report.
fn read_after_switch(link: &mut Link, power: Power) -> Result<Setting> {
    read_with(link, power).or_else(|_| {
        settle(200);
        read_with(link, power)
    })
}

// After a lost final RPM reply the first snapshot can still mix
// acknowledged targets with a previous value. Wait once for that last
// sample only. A different target or a confirmed reversion blocks it.
fn read_after_edit(
    link: &mut Link,
    power: Power,
    old: Setting,
    new: Setting,
    writes: &FanWrites,
) -> Result<Setting> {
    let now = read_after_switch(link, power)?;
    if new.fixed()
        && now.fans != new.fans
        && now
            == (Setting {
                fans: now.fans,
                ..old
            })
        && now.fans.iter().enumerate().all(|(i, &fan)| {
            fan.id == 0
                || (writes.target[i]
                    && (fan == new.fans[i] || (!writes.confirmed[i] && fan == old.fans[i])))
        })
    {
        settle(200);
        return read_with(link, power);
    }
    Ok(now)
}

// A controller that latches only a complete pair also needs a complete
// pair on rollback. Return to the original mode in Auto first, then
// require its actual limits and adapter before restoring fixed targets.
fn restore_group(link: &mut Link, power: Power, mut now: Setting, old: Setting) -> Result<()> {
    ensure!(
        now.adapter == old.adapter
            && now.battery == old.battery
            && now.max_fan == old.max_fan
            && now.adequate()
            && !now.battery,
        "Power or fan override changed"
    );
    if now.code != old.code {
        let mut auto = old;
        auto.set_rpm(0);
        apply_fans(link, power, now, auto, &mut FanWrites::default())?;
        now = read_with(link, power)?;
        ensure!(now == auto, "Original automatic fan settings changed");
    }
    ensure!(
        now == Setting {
            fans: now.fans,
            ..old
        } && old.targets_fit(now.limits),
        "Cannot verify the previous speed range"
    );
    let mut writes = FanWrites::default();
    let error = match apply_fans(link, power, now, old, &mut writes) {
        Ok(_) => return Ok(()),
        Err(error) => error,
    };

    // Manual can reset targets or change limits or power. Only consider
    // Auto before the first compensating speed command has been sent.
    if !now.fixed()
        && writes.mode.contains(&true)
        && !writes.target.contains(&true)
        && let Ok(manual) = read_after_switch(link, power)
        && writes.can_release_manual(old, manual)
        && read_with(link, power).is_ok_and(|next| next == manual)
    {
        // A lost reply may precede the first speed sample. Require the
        // confirmed speeds to match again before each Auto SET.
        writes.initial = manual.fans.map(|fan| (fan.id != 0).then_some(fan.target));
        restore_auto(link, power, now, old, writes);
    }
    Err(error)
}

pub(super) fn restore(
    link: &mut Link,
    power: Power,
    old: Setting,
    new: Setting,
    writes: FanWrites,
) -> Vec<&'static str> {
    let touched: [bool; 4] = std::array::from_fn(|i| writes.mode[i] || writes.target[i]);
    if !touched.contains(&true) {
        return Vec::new();
    }
    if old.fixed() {
        if old
            .fans
            .iter()
            .zip(touched)
            .all(|(f, sent)| f.id == 0 || sent)
            && let Ok(now) = read_after_edit(link, power, old, new, &writes)
            && now.code == new.code
            && now.fans == new.fans
        {
            if restore_group(link, power, now, old).is_ok()
                || read_with(link, power).is_ok_and(|s| s == old)
            {
                return Vec::new();
            }
            return old
                .fans
                .into_iter()
                .filter(|f| f.id != 0)
                .map(|f| fan_name(f.id))
                .collect();
        }
        return touched
            .into_iter()
            .enumerate()
            .rev()
            .filter(|&(i, changed)| {
                changed && restore_fixed(link, power, old, new, &writes, i).is_err()
            })
            .map(|(i, _)| fan_name(old.fans[i].id))
            .collect();
    }
    restore_auto(link, power, old, new, writes)
}

fn restore_auto(
    link: &mut Link,
    power: Power,
    old: Setting,
    new: Setting,
    mut writes: FanWrites,
) -> Vec<&'static str> {
    writes.observe_manual(link, new);
    return_auto(link, new, old.code, writes.separate, |link, i, fan| {
        if !writes.mode[i] && !writes.target[i] {
            return Ok(None);
        }
        ensure_power(link, power, old)?;
        ensure!(
            read_ids(link)? == old.fans.map(|f| f.id),
            "Fan list changed"
        );
        let mut now = read_mode(link, fan.id)?;
        if now == (old.code, false) {
            // A lost acknowledgement can coincide with a deferred commit.
            settle(200);
            now = read_mode(link, fan.id)?;
            if now == (old.code, false) {
                return Ok(None);
            }
        }
        ensure!(now == (new.code, new.fixed()), "Another mode was selected");
        ensure!(
            writes.owns_target(link, i, old.fans[i].target, fan)?,
            "Fan speed changed"
        );
        Ok(Some(old.code))
    })
}
