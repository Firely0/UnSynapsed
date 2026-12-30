use super::*;
use crate::catalog::system::cooling::{Setting, modes};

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
    if let Some(i) = enabled_option_strip_click(ui, &labels, selected, |i| {
        adequate || choices[i].code(false) == 0
    }) {
        v.select(choices[i].code(battery));
    }
    if v.code != initial {
        return;
    }
    let adequate = v.adequate();
    if let Some(levels) = v.levels.as_mut() {
        if current.allows_levels(*levels) {
            ui.add_enabled_ui(adequate, |ui| {
                for (idx, n) in levels.iter_mut().enumerate() {
                    let kind = ["CPU", "GPU"][idx];
                    ui.push_id(kind, |ui| {
                        ui.label(kind);
                        let labels = current
                            .level_names(idx)
                            .iter()
                            .map(|s| tr(s))
                            .collect::<Vec<_>>();
                        if let Some(i) = option_strip(ui, &labels, usize::from(*n)) {
                            *n = i as u8;
                        }
                    });
                }
            });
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
