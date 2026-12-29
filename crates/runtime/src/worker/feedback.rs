//! Check only what this job actually targeted, against this job's fresh
//! snapshot. The checks below do not read hardware or update any policy.
use super::*;
use crate::device::{
    Difference,
    SaveResult::{self, *},
    Unavailable,
    feedback::Applied,
};

pub(super) enum Review {
    Tracking(Tracking),
    Activation([u16; 2], Applied),
    Assignment {
        target: EditTarget,
        preserve: bool,
        applied: Applied,
    },
    Settings {
        area: Area,
        target: Option<EditTarget>,
        fields: Fields,
        profile: Box<Profile>,
        polling: Option<Polling>,
        applied: Applied,
    },
}

// A concrete discrepancy survives an unrelated missing read. No positive
// result masks a failure, and a mixed apply cannot claim a single slot.
fn combine(a: SaveResult, b: SaveResult) -> SaveResult {
    match (a, b) {
        (Different(Difference::Other), Different(_)) => b,
        (Different(_), _) => a,
        (_, Different(_)) => b,
        (Unconfirmed, _) | (_, Unconfirmed) => Unconfirmed,
        (AppOnly, _) => b,
        (_, AppOnly) => a,
        (AppRule, _) | (_, AppRule) => AppRule,
        _ if a == b => a,
        _ => Matched,
    }
}

fn tracking(s: &Snapshot, next: &Tracking) -> SaveResult {
    match &s.tracking {
        Some(value) if *value == next.canonical() => Matched,
        Some(_) => Different(Difference::Other),
        None => Unconfirmed,
    }
}

fn live_dpi(s: &Snapshot, dpi: [u16; 2]) -> SaveResult {
    if s.dpi == dpi {
        Live
    } else {
        Different(Difference::Dpi(dpi, s.dpi))
    }
}

fn stages(s: &Snapshot, p: &Profile, overlay: bool) -> SaveResult {
    let Some(&active) = p.stages.get(p.active) else {
        return Unconfirmed;
    };
    let live = live_dpi(s, active);
    if overlay || !live.verified() {
        return live;
    }
    let actual = &s.profile;
    if s.unavailable
        .iter()
        .any(|f| matches!(f, Unavailable::Stages))
    {
        return Unconfirmed;
    }
    Difference::stages(p, actual.active, &actual.stages).map_or(Stored(s.slot), Different)
}

fn polling(
    s: &Snapshot,
    before: Option<Polling>,
    observed: Option<Polling>,
    requested: u16,
    stored: bool,
    receiver: bool,
) -> SaveResult {
    let (Some(mut before), Some(actual)) = (before, observed) else {
        return Unconfirmed;
    };
    before.hz = actual.hz;
    if before != actual {
        return Unconfirmed;
    }
    // A direct selector reads its own slot. Selector zero on a receiver
    // changes independently of its saved rate. Neither a shared-dock query
    // nor the desktop value in the overlaid profile proves a live rate.
    let bank = stored && receiver;
    let saved = s.stored_hz.filter(|_| bank).map(|hz| (s.slot, hz));
    if actual.hz != requested || saved.is_some_and(|(_, hz)| hz != requested) {
        Different(Difference::Polling {
            requested,
            live: actual.hz,
            stored: saved,
        })
    } else if bank && saved.is_none() {
        Unconfirmed
    } else if stored || !receiver {
        Stored(s.slot)
    } else {
        Live
    }
}

fn rules(s: &Snapshot, f: Fields, p: &Profile) -> SaveResult {
    // Inspect the active policy after the worker has removed stale owners.
    // Inactive game/cap preferences alone do not arm hardware or a rule.
    let have = &s.profile;
    if f.policy
        && (p.smart != have.smart
            || p.smart && (p.game_hz != have.game_hz || p.games != have.games))
        || f.cap
            && (p.eco != have.eco
                || p.eco && (p.eco_hz != have.eco_hz || Some(p.low) != s.cap_threshold))
    {
        Unconfirmed
    } else if f.policy && p.smart || f.cap && p.eco {
        AppRule
    } else {
        AppOnly
    }
}

fn power(s: &Snapshot, f: Fields, p: &Profile) -> SaveResult {
    let mut result = AppOnly;
    if f.sleep {
        result = if s
            .unavailable
            .iter()
            .any(|m| matches!(m, Unavailable::Sleep))
        {
            Unconfirmed
        } else if p.sleep == s.profile.sleep {
            Matched
        } else {
            Different(Difference::Sleep(p.sleep, s.profile.sleep))
        };
    }
    if f.low {
        let threshold = if s
            .unavailable
            .iter()
            .any(|m| matches!(m, Unavailable::Threshold))
        {
            Unconfirmed
        } else if p.low == s.profile.low {
            Matched
        } else {
            Different(Difference::Threshold(p.low, s.profile.low))
        };
        result = combine(result, threshold);
    }
    result
}

fn wheel(s: &Snapshot, f: Fields, p: &Profile, stored: bool) -> SaveResult {
    // The snapshot samples only selector zero. Stored writes have already
    // been verified at the exact slot and the live wheel can legitimately differ.
    if stored {
        return Stored(s.slot);
    }
    if !s.can_edit(f, p) {
        return Unconfirmed;
    }
    let have = &s.profile;
    let smart = p.enabled & 2 != 0;
    if f.mode && p.mode != have.mode
        || f.modes && p.enabled != have.enabled
        || f.reel && (smart && p.reel) != have.reel
        || f.accel && (smart && p.accel) != have.accel
        || f.sensitivity && p.sensitivity != have.sensitivity
        || f.speed && p.speed != have.speed
    {
        Different(Difference::Other)
    } else {
        Live
    }
}

fn lights(
    s: &Snapshot,
    f: Fields,
    p: &Profile,
    target: Option<&EditTarget>,
    local_read: bool,
    native: bool,
) -> SaveResult {
    let mut result = AppOnly;
    let overlay = matches!(target, Some(EditTarget::Overlay(_)));
    let options = &p.options;
    if native {
        result = match s.native_dim {
            Some(dim) if dim == (options.dim, options.percent) => Stored(s.slot),
            Some(_) => Different(Difference::Other),
            None => Unconfirmed,
        };
    }
    let host_dim = f.dim && !native && p.target == Target::Mouse;
    let rule = s.rules.get(&p.target);
    if f.display && rule.is_some_and(|r| r.display) != options.display
        || f.sleep_off && rule.is_some_and(|r| r.sleep_off) != options.sleep_off
        || f.idle
            && rule.filter(|r| r.idle).map(|r| r.minutes) != options.idle.then_some(options.minutes)
        || host_dim
            && rule.filter(|r| r.dim).map(|r| r.percent) != options.dim.then_some(options.percent)
    {
        result = combine(result, Unconfirmed);
    } else if f.display && options.display
        || f.sleep_off && options.sleep_off
        || f.idle && options.idle
        || host_dim && options.dim
    {
        result = combine(result, AppRule);
    }
    for (&id, &want) in &p.lights {
        if target.is_some() && (id >= 32 || f.zones & (1 << id) == 0) {
            continue;
        }
        // Dynamic effects generate frames, not a device effect ID. Static
        // local zones must be checked before LiveEffects overlays the draft.
        let zone = if want.live() {
            AppRule
        } else {
            let (read, matched) = if overlay {
                (s.profile.lights.get(&id).filter(|_| local_read), Live)
            } else {
                (
                    s.stored_lights.get(&id),
                    if id == DOCK_ZONE {
                        Matched
                    } else {
                        Stored(s.slot)
                    },
                )
            };
            match read {
                Some(&actual) => Difference::light(want, actual).map_or(matched, Different),
                None => Unconfirmed,
            }
        };
        result = combine(result, zone);
    }
    result
}

impl Review {
    /// A host-only cap has its own threshold. When the same edit also
    /// writes that threshold or a saved rate, require its own readback.
    pub(super) fn conflicts_with_policy(&self, s: &Snapshot, route: Route, p: &Profile) -> bool {
        let Self::Settings { fields, target, .. } = self else {
            return false;
        };
        fields.low
            && p.eco
            && (s.profile.low != p.low
                || s.unavailable
                    .iter()
                    .any(|u| matches!(u, Unavailable::Threshold)))
            || fields.rate
                && route.receiver_polling()
                && matches!(target, Some(EditTarget::Stored(_)))
                && s.stored_hz != Some(p.hz)
    }

    pub(super) fn pinned(&self) -> Option<&Slot> {
        let target = match self {
            Self::Assignment { target, .. }
            | Self::Settings {
                target: Some(target),
                ..
            } => target,
            _ => return None,
        };
        match target {
            EditTarget::Stored(key) | EditTarget::Overlay(key) => Some(key),
            EditTarget::Live(_) => None,
        }
    }

    pub(super) fn finish(
        self,
        s: &Snapshot,
        route: Route,
        observed: Option<Polling>,
        local_read: bool,
    ) -> SaveResult {
        let (area, target, f, p, before, applied) = match self {
            Self::Tracking(next) => return tracking(s, &next),
            Self::Activation(dpi, applied) => {
                return combine(live_dpi(s, dpi), applied.check_keys(s));
            }
            Self::Assignment {
                target: EditTarget::Stored(_),
                preserve,
                ..
            } => {
                return if preserve { AppOnly } else { Stored(s.slot) };
            }
            Self::Assignment { applied, .. } => return applied.check_keys(s),
            Self::Settings {
                area,
                target,
                fields,
                profile,
                polling,
                applied,
            } => (area, target, fields, profile, polling, applied),
        };
        let stored = matches!(target, Some(EditTarget::Stored(_)));
        let overlay = matches!(target, Some(EditTarget::Overlay(_)));
        let mut result = rules(s, f, &p);
        let mut check = |next| result = combine(result, next);
        if f.dpi {
            check(stages(s, &p, overlay));
        }
        if f.rate {
            check(polling(
                s,
                before,
                observed,
                p.hz,
                stored,
                route.receiver_polling(),
            ));
        }
        if area == Area::All && p.has_tracking {
            check(tracking(s, &p.tracking));
        }
        if route.model.wireless && (f.sleep || f.low) {
            check(power(s, f, &p));
        }
        if route.model.wheel && matches!(area, Area::Wheel | Area::All) {
            check(wheel(s, f, &p, stored));
        }
        if matches!(area, Area::Lights | Area::All) {
            check(lights(
                s,
                f,
                &p,
                target.as_ref(),
                local_read,
                applied.native_dim(),
            ));
        }
        if matches!(area, Area::Keys | Area::All) {
            check(applied.check_keys(s));
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn existing_display_and_idle_rules_do_not_hide_a_zone_save() {
        let zone = Light {
            level: 22,
            effect: 1,
            ..Default::default()
        };
        let p = Profile {
            options: LightOptions {
                display: true,
                sleep_off: true,
                idle: true,
                minutes: 5,
                ..Default::default()
            },
            lights: [(4, zone)].into(),
            ..Default::default()
        };
        let s = Snapshot {
            slot: 1,
            profile: p.clone(),
            stored_lights: p.lights.clone(),
            rules: [(Target::Mouse, p.options.clone())].into(),
            ..Default::default()
        };
        let slot = s.active_key().unwrap();
        let fields = Fields {
            zones: 1 << 4,
            ..Default::default()
        };
        for (target, expected) in [
            (EditTarget::Stored(slot.clone()), Stored(1)),
            (EditTarget::Overlay(slot), Live),
        ] {
            assert_eq!(lights(&s, fields, &p, Some(&target), true, false), expected);
            let sleep = Fields {
                sleep_off: true,
                ..Default::default()
            };
            assert_eq!(lights(&s, sleep, &p, Some(&target), true, false), AppRule);
            let mut stopped = s.clone();
            stopped.rules.get_mut(&Target::Mouse).unwrap().sleep_off = false;
            assert_eq!(
                lights(&stopped, sleep, &p, Some(&target), true, false),
                Unconfirmed
            );
            // A gesture can touch a timer and the zone together.
            let timer = Fields {
                idle: true,
                ..fields
            };
            assert_eq!(lights(&s, timer, &p, Some(&target), true, false), AppRule);
            let mut stale = s.clone();
            stale.rules.get_mut(&Target::Mouse).unwrap().minutes = 1;
            assert_eq!(
                lights(&stale, timer, &p, Some(&target), true, false),
                Unconfirmed
            );
        }
    }
}
