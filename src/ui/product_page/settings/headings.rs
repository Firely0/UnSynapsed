//! Select the heading and reserve its switch before the body lays out fields.
//! The body paints that same reservation using the matching preference or
//! device control. A saved master and a device toggle can share a card.
use super::*;
use crate::catalog::Control;

pub(super) struct Header {
    pub field: Option<&'static str>,
    pub local: Option<CardHeaderSwitch>,
    pub native: Option<(Control, CardHeaderSwitch)>,
}

// The role is independent of how many subordinate toggles exist. Only a
// unique explicit master (Enabled or the card title) moves into the header.
fn explicit_master_field(g: &Group) -> Option<&'static str> {
    let mut masters = g.fields.iter().filter(|f| {
        f.kind == "toggle" && (f.label == "Enabled" || f.label.eq_ignore_ascii_case(g.name))
    });
    let field = *masters.next()?;
    masters.next().is_none().then_some(field.label.as_str())
}

pub(super) fn local_header_field(g: &Group) -> Option<&'static str> {
    // Model-only connections can retain a saved sensitivity mode without
    // exposing a live stage table. Use the same dynamic header as native DPI.
    if g.hardware.is_none() && g.name == "Sensitivity" {
        return g.fields.iter().find_map(|&f| {
            (f.kind == "toggle" && f.label == "Sensitivity Stages").then_some(f.label.as_str())
        });
    }
    // Mixer brightness is a verified hardware range, but its accompanying
    // Enabled preference belongs to the local profile. Keep those routes
    // independent while placing the explicit local switch in the header.
    let mixer_lighting = matches!(
        (g.name, g.hardware),
        ("Fader Base", Some("Fader Base")) | ("Bleep Button", Some("Bleep Button"))
    );
    if (g.hardware.is_some() && g.name != "Volume" && !mixer_lighting)
        || matches!(
            g.name,
            "Smart Dimming" | "Switch Off Lighting" | "Effects" | "Audio Enhancement"
        )
    {
        return None;
    }
    explicit_master_field(g)
}

fn title(p: &Product, section: &str, g: &Group) -> &'static str {
    match g.name {
        "Wireless Power Saving"
            if panels::for_tab(p.model, section)
                .iter()
                .any(|panel| panel.title == "Power Saving") =>
        {
            "Power Saving"
        }
        "Low Power Mode" if p.model == 0x62 => "Low Battery Effects",
        "Screen Saver" if section == "OLED" => "Screen Timeout Options",
        _ => g.name,
    }
}

impl App {
    fn polling_card_heading(&self, ui: &mut Ui, p: &Product, section: &str, title: &str) {
        let saved = self
            .polling_header_saved(p.pid, section)
            .map(|(slot, hz)| notice(format!("Slot {slot} saved rate {hz} Hz.")));
        let active = self.active_rate(p.pid).filter(|status| {
            p.switching()
                && !self.polling_preview(p.pid)
                && !self.polling_profile_pending(p.pid)
                && !self.hardware.pending_read(p.pid)
                && self.hardware.connected.contains(&p.pid)
                && self.editing_rate_owner(*status)
                && !status.idle()
                && status.rate.is_some()
        });
        if let Some(status) = active
            && let Some(hz) = status.rate
        {
            let label = trf!("{0} Hz now", hz);
            crate::ui::style::heading_with_live_status(
                ui,
                tr(title),
                saved.as_deref(),
                &label,
                &hardware::rate_status(&status),
            );
        } else if let Some(saved) = saved {
            crate::ui::style::heading_with_status(ui, tr(title), &saved);
        } else {
            heading(ui, tr(title));
        }
    }

    pub(super) fn group_header(
        &self,
        ui: &mut Ui,
        p: &Product,
        section: &str,
        g: &Group,
        form: &Form,
        has_zones: bool,
    ) -> Header {
        let title = title(p, section, g);
        let special_brightness = crate::studio::quick::separate_brightness(p.pid);
        let inline_lighting_heading = section == "Lighting"
            && ((g.name == "Smart Dimming"
                && (g.hardware.is_some()
                    || (adaptive::panel(p.pid, g)
                        && g.fields
                            .iter()
                            .any(|f| f.label == "Enabled" && f.kind == "toggle"))))
                || (g.name == "Brightness"
                    && crate::catalog::scenes::candidate(p.pid)
                    && !power_sources::panel(p.pid, g.name)
                    && !special_brightness
                    && lighting::combined(p.pid, g, has_zones)));
        let field_header = local_header_field(g).filter(|_| {
            g.name != "Brightness" || (!power_sources::panel(p.pid, g.name) && !special_brightness)
        });
        let mut header = Header {
            field: field_header,
            local: None,
            native: None,
        };
        if inline_lighting_heading {
            return header;
        }
        // Spatial uses a shared calibration preference even on the Demo card,
        // which has no model-level Enabled field of its own.
        let spatial_header = headphones::spatial_master(p, section, g.name);
        let software = (section == crate::catalog::scenes::adaptive::display_tab(p.pid)
            && g.name == "Switch Off Lighting"
            && adaptive::panel(p.pid, g))
            || (section == "Sound" && g.hardware.is_none() && headphones::monitored(p, g.name))
            || speakers::handles(p, g.name)
            || (crate::game_input::typing::supported(p.pid)
                && g.name == crate::game_input::typing::TITLE);
        let software_effects = section == "Lighting"
            && g.name == "Effects"
            && (if crate::studio::quick::handles(p.pid) {
                self.port_software_selected(p, form)
            } else {
                self.linked_frame_program(p, form).is_some()
            });
        if software_effects || software {
            if section == "Sound" && headphones::monitored(p, g.name) && field_header.is_some() {
                header.local = Some(CardHeaderSwitch::reserve(ui, tr(title), None));
                crate::ui::style::FeatureDisclosure::software_with_origin(true, false).show(ui);
            } else {
                crate::ui::style::software_heading(ui, tr(title));
            }
        } else if spatial_header || field_header.is_some() {
            let alternate = (g.name == "Sensitivity" && field_header == Some("Sensitivity Stages"))
                .then(|| tr("Sensitivity Stages"));
            header.local = Some(CardHeaderSwitch::reserve(ui, tr(title), alternate));
        } else if let Some(control) = g
            .hardware
            .and_then(|group| hardware::header_control(p, section, group))
            && (g.fields.iter().all(|f| {
                f.kind != "toggle"
                    || (f.label != "Enabled" && !f.label.eq_ignore_ascii_case(g.name))
            }) || matches!(g.name, "Sensitivity" | "Smart Tracking"))
        {
            let alternate = match g.name {
                "Sensitivity" => Some(tr("Sensitivity Stages")),
                "Smart Tracking" => Some(tr("Asymmetric Cut-Off")),
                "Focus" => Some(tr("Auto Focus")),
                "Exposure" => Some(tr("Auto Exposure")),
                _ => None,
            };
            header.native = Some((control, CardHeaderSwitch::reserve(ui, tr(title), alternate)));
        } else if g.hardware == Some("Polling Rate") {
            self.polling_card_heading(ui, p, section, title);
        } else if section == "Power"
            && matches!(g.name, "Dim Lighting" | "Wireless Power Saving")
            && g.hardware.is_some()
            && self.hardware.selected == Some(p.pid)
            && self
                .hardware
                .display_rows()
                .iter()
                .any(|(c, result, next)| {
                    c.tab_for(p.pid) == section
                        && hardware::control_group(*c) == g.name
                        && matches!(result, Ok(crate::catalog::Value::Toggle(_)))
                        && matches!(next, Some(crate::catalog::Value::Toggle(_)))
                })
        {
            hardware::idle_power_heading(ui, tr(title));
        } else {
            heading(ui, tr(title));
        }
        header
    }
}
