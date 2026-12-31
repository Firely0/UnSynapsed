//! The engine also serves the CLI. Keep its units, codes and stable setting
//! names there. Only translate the fixed labels in a displayed control value.
use super::*;
use crate::catalog::{display::Panel, dsp::Setting, vent::Reading};

pub(super) fn adapter(s: &str) -> String {
    s.split(", ").map(notice).collect::<Vec<_>>().join(", ")
}

fn performance(s: &str) -> String {
    s.split(" · ")
        .map(|part| {
            if let Some((cpu, gpu)) = part
                .strip_prefix("CPU ")
                .and_then(|v| v.split_once(" / GPU "))
            {
                return format!("CPU {} / GPU {}", tr(cpu), tr(gpu));
            }
            if part.starts_with("Adapter ") {
                return adapter(part);
            }
            part.split(" / ")
                .map(notice)
                .collect::<Vec<_>>()
                .join(" / ")
        })
        .collect::<Vec<_>>()
        .join(" · ")
}

pub(in crate::ui) fn rate_status(status: &crate::catalog::polling::Status) -> String {
    let prefix = if status.slot != 0 {
        format!("{} · ", trf!("Slot {0}", status.slot))
    } else {
        String::new()
    };
    let rule = status.rule;
    let state = if status.idle() {
        tr("Idle · select two different rates to resume switching").to_owned()
    } else if let Some(hz) = status.rate {
        trf!("{0} Hz now", hz)
    } else {
        tr("Paused").to_owned()
    };
    format!(
        "{prefix}{} / {} Hz · {state}",
        rule.desktop, rule.fullscreen
    )
}

// Fan and lighting reviews have a heading (which may contain the user's
// profile name) followed by per-zone values and complete warning lines.
pub(in crate::ui) fn review(text: String) -> String {
    if Language::current() == Language::English {
        return text;
    }
    text.split('\n')
        .enumerate()
        .map(|(i, line)| {
            if i > 0
                && let Some((name, values)) = line.split_once(" · ")
            {
                let values = values
                    .split(" → ")
                    .map(|v| {
                        let translated = notice(v);
                        if translated != v {
                            translated
                        } else {
                            v.split(" · ").map(label).collect::<Vec<_>>().join(" · ")
                        }
                    })
                    .collect::<Vec<_>>()
                    .join(" → ");
                return format!("{} · {values}", notice(name));
            }
            notice(line)
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn label(part: &str) -> String {
    if let Some((effect, colors)) = part.split_once(" #") {
        format!("{} #{colors}", tr(effect))
    } else {
        tr(part).to_owned()
    }
}

pub(in crate::ui) fn control_value(value: Value) -> String {
    if Language::current() == Language::English {
        return value.display();
    }
    match value {
        Value::Battery(level, crate::catalog::Charge::Known(true)) => {
            trf!("{0}% • charging", level)
        }
        Value::Battery(level, charge) => charge.label().map_or_else(
            || format!("{level}%"),
            |label| format!("{level}% • {}", tr(label)),
        ),
        Value::EarbudLevels(levels) => {
            Value::earbud_display(levels, [tr("Left"), tr("Right"), tr("Unavailable")])
        }
        Value::Vent(Reading::PadUnknown(bytes)) => {
            let [a, b, c] = bytes.map(|byte| format!("{byte:02X}"));
            trf!(
                "Power on · fan setting unavailable (0D/90 {0} {1} {2})",
                a,
                b,
                c
            )
        }
        Value::PerformanceMode(s) => performance(&s.display()),
        Value::SystemFans(rpm) => rpm
            .iter()
            .enumerate()
            .filter(|(_, rpm)| **rpm != u16::MAX)
            .map(|(i, rpm)| {
                format!(
                    "{}  {}",
                    tr(crate::catalog::system::cooling::fan_name(i as u8 + 1)),
                    trf!("{0} RPM", rpm)
                )
            })
            .collect::<Vec<_>>()
            .join("   ·   "),
        Value::WheelModes(m) => {
            let s = m.label();
            if let Some((active, disabled)) = s
                .strip_suffix(" disabled")
                .and_then(|s| s.split_once(" · "))
            {
                let disabled = disabled.split(", ").map(tr).collect::<Vec<_>>().join(", ");
                trf!("{0} · {1} disabled", tr(active), disabled)
            } else {
                tr(&s).to_owned()
            }
        }
        // Each of these is a list of built-in labels with optional numeric
        // values. Never split a user-provided name at a middle dot.
        Value::Panel(Panel::Dual { .. } | Panel::Color { .. })
        | Value::Preset(_)
        | Value::ReceiverLeds(_)
        | Value::NommoEq(_)
        | Value::SoundbarEq(_)
        | Value::HeadphoneEq(_)
        | Value::BandEq(_)
        | Value::MicEq(_)
        | Value::BluetoothEq(_)
        | Value::Processor(Setting::Reverb { .. } | Setting::Suppression { .. }) => value
            .display()
            .split(" · ")
            .map(label)
            .collect::<Vec<_>>()
            .join(" · "),
        _ => notice(value.display()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn translated_review_keeps_custom_names_and_per_zone_changes() {
        Language::Japanese.activate();
        let msg=review("Change fan settings for Save · Profile?\nFan 2 · 2100 RPM\nLogo · Off → Static #00AA33".into());
        let mut rows = msg.lines();
        assert_eq!(
            rows.next().unwrap(),
            trf!("Change fan settings for {0}?", "Save · Profile")
        );
        assert_eq!(
            rows.next().unwrap(),
            format!("{} · {}", trf!("Fan {0}", 2), trf!("{0} RPM", 2100))
        );
        assert_eq!(
            rows.next().unwrap(),
            format!(
                "{} · {} → {}",
                tr("Logo"),
                tr("Off"),
                trf!("Static #{0}", "00AA33")
            )
        );
        let rate = crate::catalog::polling::Status {
            slot: 2,
            rate: Some(8000),
            live_selector: true,
            rule: crate::catalog::polling::Rule {
                pid: 1,
                desktop: 1000,
                fullscreen: 8000,
            },
        };
        assert_eq!(
            rate_status(&rate),
            format!(
                "{} · 1000 / 8000 Hz · {}",
                trf!("Slot {0}", 2),
                trf!("{0} Hz now", 8000)
            )
        );
        let mut idle = rate;
        idle.rule.desktop = idle.rule.fullscreen;
        let mut paused = idle;
        paused.rate = None;
        assert!(
            rate_status(&idle)
                .ends_with(tr("Idle · select two different rates to resume switching"))
        );
        assert!(rate_status(&paused).ends_with(tr("Paused")));
        Language::English.activate();
        for status in [rate, idle, paused] {
            assert_eq!(rate_status(&status), status.label());
        }
    }

    #[test]
    fn compound_readings_translate_labels_and_retain_codes_and_numbers() {
        Language::Japanese.activate();
        assert_eq!(
            control_value(Value::ReceiverLeds([0, 1, 3])),
            [tr("Off"), tr("Battery"), tr("Polling rate")].join(" · ")
        );
        assert_eq!(
            control_value(Value::Battery(86, crate::catalog::Charge::Known(true))),
            trf!("{0}% • charging", 86)
        );
        assert_eq!(
            control_value(Value::EarbudLevels([None, Some(0)])),
            format!("{} {} · {} 0%", tr("Left"), tr("Unavailable"), tr("Right"))
        );
        let raw = control_value(Value::Vent(Reading::PadUnknown([0xA2, 0x06, 0x0D])));
        assert!(raw.contains("0D/90 A2 06 0D") && !raw.contains("Power on"));
        let mode =
            performance("Balanced · CPU High / GPU Low · AC · Adapter 200 W, 280 W recommended");
        for label in ["Balanced", "High", "Low", "AC"] {
            assert!(mode.contains(tr(label)));
        }
        assert!(mode.contains(&trf!("Adapter {0} W", 200)));
        assert!(mode.contains(&trf!("{0} W recommended", 280)));
        Language::English.activate();
    }
}
