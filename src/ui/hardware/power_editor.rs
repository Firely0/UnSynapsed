//! Power controls keep the raw device reading until the user changes the displayed value.
use super::*;

pub(super) fn smart_dimming(ui: &mut Ui, pid: u16, on: &mut bool, level: &mut u8) {
    let before = usize::from(*level / 25);
    let mut selected = before;
    dimming_fields(
        ui,
        on,
        &mut selected,
        crate::catalog::smart_dimming::unofficial_native(pid)
            .then_some(FeatureDisclosure::UNOFFICIAL_NATIVE_BETA),
        true,
        |ui| {
            caption(
                ui,
                tr("Auto-dim mouse lighting during use in wireless mode to conserve battery."),
            )
        },
    );
    if selected != before {
        *level = selected as u8 * 25;
    }
}

pub(super) fn silence_timeout(
    ui: &mut Ui,
    pid: u16,
    seconds: &mut u16,
    header: Option<CardHeaderSwitch>,
) {
    if power::zero_disables(pid) {
        let key = ui.make_persistent_id(("silence", pid));
        let mut on = *seconds != 0;
        if on {
            ui.data_mut(|d| d.insert_temp(key, *seconds));
        }
        if master_switch(ui, header, &mut on, tr("Enabled")).changed() {
            *seconds = if on {
                ui.data(|d| d.get_temp::<u16>(key))
                    .filter(|&s| s != 0 && power::valid_silence_timeout(pid, s))
                    .unwrap_or(900)
            } else {
                0
            };
        }
        if !on {
            return;
        }
    }
    if let Some(presets) = power::silence_presets(pid) {
        preset_choices(ui, seconds, presets, |timeout| {
            trf!("{0} min", timeout / 60)
        });
    } else {
        ui.label(tr("Enter power saving mode after (minutes)"));
        let mut n = (*seconds / 60).clamp(15, 60) as u8;
        let initial = n;
        power_minutes_fields(ui, "sleep-min", &mut n, 15..=60, 1);
        if n != initial {
            *seconds = u16::from(n) * 60;
        }
    }
}

pub(super) fn timer(ui: &mut Ui, which: crate::catalog::timers::Field, seconds: &mut u16) {
    use crate::catalog::timers::{Field, PRESETS, Range};
    let (Field::DimTime(range) | Field::SleepTime(range)) = which else {
        return;
    };
    match range {
        Range::Presets => {
            let choices = PRESETS.map(|choice| u16::from(choice) * 60);
            preset_choices(ui, seconds, &choices, |time| trf!("{0} min", time / 60));
        }
        Range::Minutes(min, max) => {
            let mut n = (*seconds / 60).clamp(u16::from(min), u16::from(max)) as u8;
            let initial = n;
            power_minutes_fields(
                ui,
                if which.dim() {
                    "dim-after-min"
                } else {
                    "sleep-after-min"
                },
                &mut n,
                min..=max,
                1,
            );
            if n != initial {
                *seconds = u16::from(n) * 60;
            }
        }
    }
}

pub(super) fn mouse_sleep(ui: &mut Ui, pid: u16, seconds: &mut u16) {
    if power::short_timeouts(pid) {
        preset_choices(ui, seconds, &power::SHORT_TIMEOUTS, |time| {
            if time < 60 {
                trf!("{0} sec", time)
            } else {
                trf!("{0} min", time / 60)
            }
        });
    } else if power::valid_timeout(pid, *seconds) {
        sleep_minutes_fields(ui, seconds, true);
    } else {
        nonstandard_sleep(ui, seconds);
    }
}

fn nonstandard_sleep(ui: &mut Ui, seconds: &mut u16) {
    // Show exactly what the timer returned. Do not snap it to the
    // nearest minute on render or make that minute unselectable.
    let reading = if seconds.is_multiple_of(60) {
        trf!("{0} min", *seconds / 60)
    } else {
        trf!("{0} min {1} sec", *seconds / 60, *seconds % 60)
    };
    if !(60..=900).contains(seconds) {
        ui.label(trf!("Device reading · {0}", reading));
        caption(
            ui,
            tr("This reading is outside the 1–15 minute range. The actual sleep time is unknown."),
        );
    } else {
        ui.label(reading);
    }
    caption(
        ui,
        tr("If you change this timer, UnSynapsed can’t restore the exact value shown."),
    );
    ui.horizontal_wrapped(|ui| {
        for minutes in 1..=15 {
            ui.selectable_value(seconds, minutes * 60, trf!("{0} min", minutes));
        }
    });
}

pub(super) fn threshold(ui: &mut Ui, pid: u16, level: &mut u8) {
    if let Some((min, max, step)) = power::threshold_grid(pid) {
        let mut percent = power::threshold_percent_for(pid, *level).clamp(min, max);
        if threshold_percent_fields(ui, &mut percent, min, max, step)
            && let Some(raw) = power::threshold_raw(pid, percent.into())
        {
            *level = raw;
        }
    } else {
        let mut percent = power::threshold_percent(*level);
        let before = percent;
        let range = power::threshold_percent(12)..=power::threshold_percent(63);
        if power_percent_fields(ui, "legacy-threshold", &mut percent, range, 1) && percent != before
        {
            *level = legacy_threshold_raw(percent);
        }
    }
}
