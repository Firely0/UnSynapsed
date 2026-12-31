//! The dedicated editor reads the live sensor separately from its stage
//! table and can have a host policy active over a different stored rate.
use super::*;
use crate::{
    catalog::scroll::MODES,
    device::Fields,
    ui::automatic::remember::Value::{self, *},
};

fn toggle(v: bool) -> &'static str {
    if v { tr("On") } else { tr("Off") }
}

fn xy([x, y]: [u16; 2]) -> String {
    if x == y {
        x.to_string()
    } else {
        format!("{x} × {y}")
    }
}

fn fields(pid: u16, p: &Profile) -> Vec<Value> {
    let model = route(pid).model;
    let mut values = Vec::new();
    if p.target == Target::Mouse {
        let [hz, fullscreen] = p.rates(pid);
        values.extend([
            Stages(p.stages.clone(), p.active),
            Rate(hz),
            Fullscreen(p.smart, fullscreen, p.games.clone()),
            Dimming(p.options.dim, p.options.percent),
        ]);
        if model.wireless {
            values.extend([Threshold(p.low), Cap(p.eco, p.eco_hz)]);
        }
        if model.wheel {
            values.extend([
                Wheel(p.mode),
                Modes(p.enabled),
                Reel(p.reel),
                Sensitivity(p.sensitivity),
                Acceleration(p.accel),
                Speed(p.speed),
            ]);
        }
    }
    for (&id, &light) in &p.lights {
        if (id == DOCK_ZONE) == (p.target == Target::Dock) {
            values.extend([
                Level(id, light.disabled, light.level),
                Effect(
                    id,
                    Light {
                        level: 0,
                        disabled: false,
                        ..light
                    },
                ),
            ]);
        }
    }
    values.extend([
        Display(p.options.display),
        SleepLighting(p.options.sleep_off),
        Idle(p.options.idle, p.options.minutes),
    ]);
    values
}

fn label(pid: u16, value: &Value) -> String {
    match value {
        Button(..) => tr("Button assignments"),
        Stages(..) => tr("DPI stages"),
        Rate(_) => tr("Polling Rate"),
        Fullscreen(..) => tr("Full-Screen Polling Rate"),
        Threshold(_) => tr("Low battery threshold"),
        Cap(..) => tr("POLLING CAP"),
        Wheel(_) => tr("Scrolling Mode"),
        Modes(_) => tr("Scroll Wheel"),
        Reel(_) => "Smart-Reel",
        Sensitivity(_) => tr("Smart-Reel sensitivity"),
        Acceleration(_) => tr("Scroll Acceleration"),
        Speed(_) => tr("Speed"),
        Level(id, ..) | Effect(id, _) => {
            let title = if matches!(value, Level(..)) {
                tr("Brightness")
            } else {
                tr("Effect")
            };
            let zone = route(pid)
                .model
                .zones
                .iter()
                .find_map(|&(i, name)| (i == *id).then(|| tr(name)))
                .unwrap_or_else(|| tr(if *id == DOCK_ZONE { "Dock" } else { "Lighting" }));
            return format!("{zone} · {title}");
        }
        Display(_) => tr("Display"),
        SleepLighting(_) => tr("Switch off lighting"),
        Idle(..) => tr("Idle"),
        Dimming(..) => tr("Dimming"),
    }
    .to_owned()
}

fn display(value: &Value) -> String {
    match value {
        Button(..) => String::new(),
        Stages(table, active) => table
            .iter()
            .enumerate()
            .map(|(i, &v)| {
                if i == *active {
                    format!("[{}]", xy(v))
                } else {
                    xy(v)
                }
            })
            .collect::<Vec<_>>()
            .join(" · "),
        Rate(hz) => format!("{hz} Hz"),
        Fullscreen(on, hz, _) | Cap(on, hz) => format!("{} · {hz} Hz", toggle(*on)),
        Threshold(v) => format!("{v}%"),
        Wheel(mode) => MODES
            .get(usize::from(*mode))
            .map_or_else(|| mode.to_string(), |s| tr(s).to_owned()),
        Modes(mask) => MODES
            .iter()
            .enumerate()
            .filter(|(i, _)| mask & (1 << i) != 0)
            .map(|(_, s)| tr(s))
            .collect::<Vec<_>>()
            .join(", "),
        Reel(on) | Acceleration(on) | Display(on) | SleepLighting(on) => toggle(*on).into(),
        Sensitivity(v) | Speed(v) => v.to_string(),
        Level(_, off, v) => {
            if *off {
                tr("Off").into()
            } else {
                format!("{v}%")
            }
        }
        Effect(_, v) => {
            let name = FX
                .get(usize::from(v.effect))
                .map_or_else(|| v.effect.to_string(), |s| tr(s).to_owned());
            let color = |[r, g, b]: [u8; 3]| format!("#{r:02X}{g:02X}{b:02X}");
            match v.effect {
                2 if v.random => format!("{name} · {}", tr("Random colors")),
                1 | 2 => format!("{name} · {}", color(v.rgb)),
                4 => format!(
                    "{name} · {} {} · {} {}",
                    tr("Speed"),
                    v.speed,
                    tr("Reverse"),
                    toggle(v.reverse)
                ),
                5 => format!("{name} · {} · {} {}", color(v.rgb), tr("Speed"), v.speed),
                6 => format!("{name} · {} · {}", color(v.rgb), color(v.alt)),
                _ => name,
            }
        }
        Idle(on, minutes) => format!("{} · {}", toggle(*on), trf!("{0} min", minutes)),
        Dimming(on, v) => {
            let level = ["0%", "25%", "50%"]
                .get(*v)
                .copied()
                .unwrap_or_else(|| tr("Unavailable"));
            format!("{} · {level}", toggle(*on))
        }
    }
}

impl Row {
    fn observed(&mut self, app: &App, value: &Value, target: Target) {
        let s = &app.snap;
        // A native dimmer excludes the host fallback from reconnect. Its
        // addressed reading still belongs in the onboard comparison.
        if let Dimming(..) = value
            && let Some((on, level)) = s.native_dim
        {
            self.onboard = Some(display(&Dimming(on, level)));
            return;
        }
        if !value.readable(s, &s.profile, true) {
            if matches!(value, Stages(..)) && !s.dpi.contains(&0) {
                self.device = Some(xy(s.dpi));
            }
            return;
        }
        match value {
            Stages(..) => {
                self.device = Some(xy(s.dpi));
                self.onboard = Some(display(value));
            }
            Rate(_) => {
                self.device = s.hz.or(s.shared_hz).map(|hz| display(&Rate(hz)));
                self.onboard = s.stored_hz.map(|hz| display(&Rate(hz)));
            }
            Level(id, ..) | Effect(id, _) => {
                if let Some(&v) = s.stored_lights.get(id) {
                    self.onboard = Some(display(&if matches!(value, Level(..)) {
                        Level(*id, v.disabled, v.level)
                    } else {
                        Effect(*id, v)
                    }));
                }
                if s.profile.lights.get(id) != s.stored_lights.get(id) {
                    self.app = Some(display(value));
                }
            }
            Display(_) | SleepLighting(_) | Idle(..) | Dimming(..) => {
                if s.rules.contains_key(&target) {
                    self.app = Some(display(value));
                }
            }
            Fullscreen(true, ..) | Cap(true, _) => self.app = Some(display(value)),
            Fullscreen(false, ..) | Cap(false, _) => {}
            _ => self.device = Some(display(value)),
        }
    }
}

impl Report {
    pub(super) fn dedicated(&mut self, app: &App, target: Target) {
        let saved = app
            .library
            .profiles
            .iter()
            .find(|p| p.target == target && Some(&p.name[..]) == app.editing_profile(target));
        let local = saved.map(|p| fields(app.pid, p)).unwrap_or_default();
        let staged = saved.and_then(|p| app.profile_edits.pending_copy(p));
        let draft = staged
            .as_ref()
            .map(|p| fields(app.pid, p))
            .unwrap_or_default();
        let observed = if self.current {
            fields(app.pid, &app.live_profile(target))
        } else {
            vec![]
        };
        let (approved, buttons) = if self.current {
            app.mouse_restore_review(target)
        } else {
            (vec![], 0)
        };
        let mut seen: Vec<&Value> = vec![];
        for key in local.iter().chain(&draft).chain(&observed).chain(&approved) {
            if seen.iter().any(|v| v.same_property(key)) {
                continue;
            }
            seen.push(key);
            let mut row = Row::named(label(app.pid, key));
            let previous = local.iter().find(|v| v.same_property(key));
            let current = observed.iter().find(|v| v.same_property(key));
            row.saved = previous.map(display);
            row.reconnect = approved.iter().find(|v| v.same_property(key)).map(display);
            if let Some(actual) = current {
                row.observed(app, actual, target);
                if row.device.is_some() || row.onboard.is_some() || row.app.is_some() {
                    row.different = previous.is_some_and(|v| match (v, actual) {
                        (Rate(hz), Rate(_)) => app
                            .snap
                            .hz
                            .or(app.snap.shared_hz)
                            .into_iter()
                            .chain(app.snap.stored_hz)
                            .any(|n| n != *hz),
                        (Effect(_, a), Effect(_, b)) if !a.live() => !a.matches_effect(b),
                        (Level(_, true, _), Level(_, true, _)) => false,
                        (Stages(table, active), Stages(..)) => {
                            table.get(*active) != Some(&app.snap.dpi)
                                || row.onboard.is_some() && v != actual
                        }
                        _ => v != actual,
                    });
                }
            }
            if let Some(edit) = draft.iter().find(|v| v.same_property(key))
                && Some(edit) != previous
            {
                row.draft = Some(display(edit));
            }
            self.push(row);
        }
        if target != Target::Mouse {
            return;
        }
        if route(app.pid).model.wireless {
            let mut sleep = Row::named(tr("Sleep after inactivity"));
            let duration = |p: &Profile| trf!("{0} sec", p.sleep);
            sleep.firmware = true;
            sleep.saved = saved.map(duration);
            if self.current
                && app.snap.can_edit(
                    Fields {
                        sleep: true,
                        ..Default::default()
                    },
                    &app.snap.profile,
                )
            {
                sleep.device = Some(duration(&app.snap.profile));
                sleep.different = saved.is_some_and(|p| p.sleep != app.snap.profile.sleep);
            }
            if let Some(editor) = &staged
                && saved.is_none_or(|p| p.sleep != editor.sleep)
            {
                sleep.draft = Some(duration(editor));
            }
            self.push(sleep);
        }
        let mut tracking = Row::named(tr("Smart Tracking"));
        let height = |v: &Tracking| {
            if v.asymmetric {
                format!("{} / {}", v.lift, v.land)
            } else {
                v.lift.to_string()
            }
        };
        tracking.saved = saved
            .filter(|p| p.has_tracking)
            .map(|p| height(&p.tracking));
        if self.current {
            tracking.device = app.snap.tracking.as_ref().map(height);
            tracking.different = tracking
                .saved
                .as_ref()
                .zip(tracking.device.as_ref())
                .is_some_and(|(a, b)| a != b);
        }
        self.push(tracking);
        let mut keys = Row::named(tr("Button assignments"));
        keys.saved = saved
            .filter(|p| !p.maps.is_empty())
            .map(|p| p.maps.len().to_string());
        keys.reconnect = (buttons > 0).then(|| buttons.to_string());
        // The editor discards stale overrides after a slot scan. The
        // saved profile still owns those assignments, including mismatches.
        let profile = saved.unwrap_or(&app.p);
        if self.current && !profile.maps.is_empty() {
            let mut read = 0;
            let mut matches = 0;
            for &key in profile.maps.keys() {
                if app.snap.bindings.contains_key(&key) {
                    read += 1;
                    matches += usize::from(app.matches_assignment(profile, key));
                }
            }
            keys.device =
                (read > 0).then(|| trf!("{0} of {1} checked assignments match", matches, read));
            keys.different = read > matches;
        }
        self.push(keys);
    }
}
