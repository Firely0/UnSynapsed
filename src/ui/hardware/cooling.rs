use super::*;
use crate::catalog::system::cooling::{Mode, Setting, modes, saver_warning};

/// `now` is the pair on the laptop and `saved` the one in the profile.
/// Returns true after a click, which edits one side of `pair`.
pub(in crate::ui) fn presets(
    ui: &mut Ui,
    mode: &Mode,
    now: Option<[u8; 2]>,
    saved: Option<[u8; 2]>,
    pair: &mut [u8; 2],
) -> bool {
    let mut clicked = false;
    if mode.standard_levels([2, 2]) && !mode.allows_levels([2, 2]) {
        caption(ui, tr("Only one processor can use High at a time."));
    }
    for (idx, kind) in ["CPU", "GPU"].into_iter().enumerate() {
        ui.push_id(kind, |ui| {
            ui.label(kind);
            let items = mode
                .level_names(idx)
                .iter()
                .enumerate()
                .map(|(i, name)| {
                    let mut next = *pair;
                    next[idx] = i as u8;
                    Segment {
                        enabled: mode.allows_levels(next),
                        ..Segment::new(tr(name))
                    }
                })
                .collect::<Vec<_>>();
            let level = |pair: Option<[u8; 2]>| pair.map(|v| usize::from(v[idx]));
            if let Some(i) = state_strip(ui, &items, level(now), level(saved)) {
                pair[idx] = i as u8;
                clicked = true;
            }
        });
    }
    clicked
}

pub(super) fn editor(ui: &mut Ui, pid: u16, v: &mut Setting) {
    let current = modes(pid)
        .iter()
        .find(|m| m.code(v.battery) == v.code && m.shown(v.battery));
    let Some(current) = current else {
        ui.label(tr("Refresh to check the current power source."));
        return;
    };
    caption(
        ui,
        if v.battery {
            tr("On Battery")
        } else {
            tr("Plugged In")
        },
    );
    if current.pad {
        ui.label(tr(
            "HyperBoost is controlled by the active cooling pad policy.",
        ));
        if let Some(mode) = modes(pid).iter().find(|m| m.name == "Balanced")
            && command(ui, tr("Balanced")).clicked()
        {
            v.select(mode.code(v.battery));
        }
        return;
    }
    if let Some(reason) = v.fan_warning() {
        caption(ui, tr(reason));
        return;
    }
    if let Some(reason) = v.adapter_warning() {
        ui.label(trf!(
            "{0}. Only Balanced with automatic cooling is available.",
            readout::adapter(&reason)
        ));
    }
    let initial = v.code;
    let battery = v.battery;
    let choices = modes(pid)
        .iter()
        .filter(|m| m.shown(battery) && !m.pad)
        .collect::<Vec<_>>();
    let labels = choices.iter().map(|m| tr(m.name)).collect::<Vec<_>>();
    let selected = choices
        .iter()
        .position(|m| v.code == m.code(battery))
        .unwrap_or(choices.len());
    let adequate = v.adequate();
    let warning = saver_warning(pid, Some(*v));
    if let Some(i) = enabled_option_strip_click(ui, &labels, selected, |i| {
        let code = choices[i].code(false);
        (adequate || code == 0) && (code != 3 || warning.is_none())
    }) {
        v.select(choices[i].code(battery));
    }
    if battery && let Some(reason) = warning {
        caption(ui, tr(reason));
    }
    if v.code != initial {
        return;
    }
    let adequate = v.adequate();
    if let Some(levels) = v.levels.as_mut() {
        if current.standard_levels(*levels) {
            let now = Some(*levels);
            ui.add_enabled_ui(adequate, |ui| presets(ui, current, now, None, levels));
        } else {
            caption(
                ui,
                tr(
                    "A custom power override is active. Return to standard CPU and GPU levels before changing individual presets.",
                ),
            );
        }
    }
    if v.battery || !current.fixed || !adequate {
        if v.fixed() && ui.button(tr("Return to automatic fan control")).clicked() {
            v.set_rpm(0);
        }
        return;
    }
    ui.add_space(8.);
    ui.label(tr("FAN CONTROL"));
    let labels = [tr("Auto (Default)"), tr("Fixed Fan Speed")];
    let count = if v.limits.is_some() { 2 } else { 1 };
    if let Some(i) =
        enabled_option_strip_click(ui, &labels[..count], usize::from(v.fixed()), |_| true)
    {
        if i == 0 {
            v.set_rpm(0);
        } else if let Some(range) = v.limits
            && !v.fixed()
        {
            v.set_rpm(range.default);
        }
    }
    if let Some(l) = v.limits {
        if let Some(target) = v.target()
            && l.allows(target)
        {
            let mut rpm = u16::from(target) * 100;
            if amount(
                ui,
                "fan-rpm",
                &mut rpm,
                u16::from(l.min) * 100..=u16::from(l.max) * 100,
                100,
                " RPM",
                true,
            ) {
                v.set_rpm((rpm / 100) as u8);
            }
        } else if v.fixed() {
            caption(
                ui,
                tr("Use Auto to reset individual fan targets before choosing a shared speed."),
            );
        } else {
            caption(
                ui,
                trf!(
                    "{0}–{1} RPM for this mode",
                    u16::from(l.min) * 100,
                    u16::from(l.max) * 100
                ),
            );
        }
        if l != current.reference {
            caption(
                ui,
                tr("Using the speed limits reported by this cooling assembly."),
            );
        }
    } else {
        caption(
            ui,
            tr(
                "The controller did not supply a usable speed range. Only automatic control is available.",
            ),
        );
    }
}
