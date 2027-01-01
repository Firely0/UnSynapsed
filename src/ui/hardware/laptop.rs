use super::*;
use crate::catalog::system::{
    Logo, Optimizer,
    panel::{Field, Path, Setting},
};

pub(super) fn panel(ui: &mut Ui, field: Field, setting: &mut Setting) {
    if let Some(values) = setting.choices() {
        preset_choices(ui, setting, &values, |v| tr(v.label()).into());
        if matches!(field, Field::Resolution | Field::Gpu) {
            caption(ui, tr("Switches across all profiles after a restart."));
        } else if matches!(field, Field::LocalDimming | Field::Startup) {
            caption(ui, tr(field.warning()));
        }
    } else if matches!(
        *setting,
        Setting::SingleResolution | Setting::LocalDimming(None) | Setting::StartupUnavailable
    ) {
        caption(ui, tr(setting.label()));
    } else if matches!(
        *setting,
        Setting::Gpu {
            path: Path::Driver,
            ..
        }
    ) {
        caption(
            ui,
            tr(
                "The graphics driver manages this display. Use Manage Display Mode in NVIDIA Control Panel when available.",
            ),
        );
    } else {
        caption(
            ui,
            tr("This configuration does not report a switchable pair of graphics modes."),
        );
    }
}

pub(super) fn logo(ui: &mut Ui, mode: &mut Logo) {
    preset_choices(ui, mode, &[Logo::Static, Logo::Breathing, Logo::Off], |v| {
        tr(v.name()).into()
    });
}

pub(super) fn optimizer(
    ui: &mut Ui,
    pid: u16,
    rule: &mut Optimizer,
    header: Option<CardHeaderSwitch>,
) {
    if rule.battery_warning {
        ui.colored_label(
            ui.visuals().warn_fg_color,
            tr("The laptop reports a battery compatibility warning. Check with Razer Support."),
        );
    }
    if rule.missing_override(pid) {
        caption(
            ui,
            format!("{} · {}", tr("Charge Limit"), notice(rule.display())),
        );
        caption(
            ui,
            tr(
                "Read the charge settings again before editing. The one-time charge status is unavailable.",
            ),
        );
        return;
    }
    if master_switch(ui, header, &mut rule.enabled, tr("Enabled")).changed()
        && !rule.enabled
        && let Some(full) = rule.full.as_mut()
    {
        *full = false;
    }
    ui.add_enabled_ui(rule.enabled, |ui| {
        ui.label(tr("Charge Limit"));
        amount(ui, "limit", &mut rule.limit, 50..=80, 5, "%", true);
        if let Some(once) = rule.full.as_mut() {
            check_option(ui, once, tr("Allow One Full Charge"));
            caption(
                ui,
                tr("After one full charge, the charge limit takes effect again."),
            );
        }
    });
    caption(ui, tr("Applies across profiles."));
}

pub(super) fn vapor_sleep(ui: &mut Ui, mode: &mut u8, minutes: &mut u8) {
    let mut on = *mode != 0;
    if check_option(ui, &mut on, tr("Keep lighting on during sleep")).changed() {
        *mode = u8::from(on);
        *minutes = 0;
    }
    if on {
        let mut timed = *mode == 2;
        if check_option(ui, &mut timed, tr("Switch off after")).changed() {
            *mode = if timed { 2 } else { 1 };
            *minutes = if timed { 10 } else { 0 };
        }
        if timed {
            amount(ui, "lights-off", minutes, 1..=60, 1, " min", true);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::test_input::{drag, frame, label};

    #[test]
    fn turning_off_the_charge_limit_clears_only_the_one_time_override() {
        let ctx = Context::default();
        let mut rule = Optimizer {
            enabled: true,
            limit: 65,
            full: Some(true),
            battery_warning: true,
        };
        let draw = |rule: &mut Optimizer, events| {
            frame(&ctx, 540., events, |ui| optimizer(ui, 0x2c5, rule, None))
        };
        let pos = label(&draw(&mut rule, vec![]), tr("Enabled"));
        for event in drag(pos, pos, PointerButton::Primary) {
            draw(&mut rule, vec![event]);
        }
        assert!(!rule.enabled);
        assert_eq!(rule.full, Some(false));
        assert_eq!(rule.limit, 65);
        assert!(rule.battery_warning);
    }

    #[test]
    fn unreadable_one_time_override_keeps_the_limit_read_only_on_supported_blades() {
        let ctx = Context::default();
        let original = Optimizer {
            enabled: true,
            limit: 70,
            full: None,
            battery_warning: false,
        };
        for (pid, editable) in [(0x2c5, false), (0xcf, true)] {
            let mut rule = original;
            let output = frame(&ctx, 540., vec![], |ui| optimizer(ui, pid, &mut rule, None));
            assert_eq!(rule, original);
            let shows = |name: &str| {
                output
                    .shapes
                    .iter()
                    .any(|shape| matches!(&shape.shape, Shape::Text(t) if t.galley.text() == name))
            };
            assert_eq!(shows(tr("Enabled")), editable);
            assert!(!shows(tr("Allow One Full Charge")));
        }
    }
}
