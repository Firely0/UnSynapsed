//! Render the last read-back. A drag previews a single field and queues
//! one operation on release, never the rest of the panel.
use super::*;

pub(super) fn ready(ui: &Ui) -> bool {
    ui.is_enabled()
        && !ui.ctx().input(|i| i.pointer.primary_down())
        && ui.ctx().dragged_id().is_none()
}

pub(super) fn changed(setting: Setting, c: &Controls) -> bool {
    match setting {
        Setting::ColorMode(v) => c.kind.is_some_and(|old| v != old),
        Setting::Power(v) => c.power.is_some_and(|old| v != old),
        Setting::White(v) => c.white.is_some_and(|old| v != old),
        Setting::Chroma(v) => c.chroma.is_some_and(|old| v != old),
        Setting::Temperature(v) => c.temperature.is_some_and(|old| v != old),
        Setting::Effect(old, next) => c.effects == Some(old) && old.current != Some(next),
    }
}

pub(super) fn edit(
    ui: &mut Ui,
    pid: u16,
    c: &Controls,
    draft: &mut Option<Setting>,
) -> Option<Setting> {
    ui.separator();
    if !ui.input(|i| i.focused) {
        *draft = None;
    }
    if let Some(on) = c.power
        && command(ui, if on { tr("Turn off") } else { tr("Turn on") }).clicked()
    {
        *draft = Some(Setting::Power(!on));
    }
    if let (Some(current), Some(range)) = (c.temperature, wifi::kelvin(pid)) {
        let mut v = if let Some(Setting::Temperature(v)) = *draft {
            v
        } else {
            current
        };
        ui.label(tr("Temperature"));
        if amount(ui, "kelvin", &mut v, range, 100, " K", true) {
            *draft = Some(Setting::Temperature(v));
        }
    }
    for (name, value, white) in [("White", c.white, true), ("Chroma", c.chroma, false)] {
        if let Some(current) = value {
            ui.push_id(name, |ui| {
                let mut v = match (*draft, white) {
                    (Some(Setting::White(v)), true) | (Some(Setting::Chroma(v)), false) => v,
                    _ => current,
                };
                ui.label(tr(name));
                let limit = c.limits[usize::from(!white)];
                if amount(ui, "level", &mut v, 0..=limit, 1, "%", limit > 0) {
                    *draft = Some(if white {
                        Setting::White(v)
                    } else {
                        Setting::Chroma(v)
                    });
                }
                if limit < 100 {
                    caption(ui, trf!("Max {0}%", limit));
                }
            });
        }
    }
    if let Some(effects) = c.effects {
        ui.separator();
        overline(ui, tr("QUICK EFFECTS"));
        let prior = match *draft {
            Some(Setting::Effect(old, v)) if old == effects => v,
            _ => effects
                .current
                .unwrap_or(crate::catalog::Value::Effect(8, [0; 3])),
        };
        let mut next = prior;
        super::super::preset::zone(ui, pid, effects.mask, &mut next);
        if prior != next {
            *draft = Some(Setting::Effect(effects, next));
        }
    }
    if ready(ui) {
        draft.take().filter(|&s| changed(s, c))
    } else {
        None
    }
}
