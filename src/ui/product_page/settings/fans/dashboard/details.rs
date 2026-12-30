//! Source and sample age always refer to the host sensor, independently
//! of the accessory’s current setting, tachometer or coolant reading.
use super::*;
use crate::catalog::system::cooling::{Figures, Provider, Summary, profile::Sensor};

fn source(provider: Provider) -> &'static str {
    match provider {
        Provider::LibreHardwareMonitor => "LibreHardwareMonitor (WMI)",
        Provider::WindowsAdapter => "NVIDIA (WDDM)",
        Provider::Coretemp => "coretemp (hwmon)",
        Provider::K10temp => "k10temp (hwmon)",
        Provider::Nvidia => "nvidia (hwmon)",
        Provider::Nouveau => "nouveau (hwmon)",
        Provider::Amdgpu => "amdgpu (hwmon)",
        Provider::AppleSmc => "Apple SMC",
    }
}

fn missing(sensor: Sensor) -> &'static str {
    match sensor {
        Sensor::Cpu if cfg!(windows) => tr(
            "CPU temperature needs a running LibreHardwareMonitor with its WMI sensors enabled. GPU temperature uses Windows.",
        ),
        Sensor::Gpu if cfg!(windows) => {
            tr("GPU temperature requires one NVIDIA adapter with a Windows sensor reading.")
        }
        Sensor::Cpu if cfg!(target_os = "linux") => {
            tr("CPU temperature needs a coretemp or k10temp package sensor.")
        }
        Sensor::Gpu if cfg!(target_os = "linux") => {
            tr("GPU temperature requires one supported hwmon source.")
        }
        _ => tr("Sensor unavailable"),
    }
}

fn row(ui: &mut Ui, label: &str, current: &str, peak: &str) {
    ui.columns(3, |cols| {
        caption(&mut cols[0], label);
        cols[1].label(current);
        cols[2].label(peak);
    });
}

fn readings(ui: &mut Ui, summary: Summary, fahrenheit: bool) {
    ui.columns(3, |cols| {
        caption(&mut cols[1], tr("Now"));
        caption(&mut cols[2], tr("Peak · 2 min"));
    });
    let mut metric = |label: &str, format: &dyn Fn(Figures) -> Option<String>| {
        if let Some(peak) = format(summary.peak) {
            let current = summary
                .current
                .and_then(format)
                .unwrap_or_else(|| "—".into());
            row(ui, label, &current, &peak);
        }
    };
    metric(tr("Temperature"), &|v| {
        Some(temperature(v.temperature, fahrenheit))
    });
    let percent = |n: u16| format!("{:.1}%", f32::from(n) / 10.);
    let clock = |n| format!("{n} MHz");
    metric(tr("Utilization"), &|v| v.load.map(percent));
    metric(tr("Highest core clock"), &|v| v.highest_core_mhz.map(clock));
    metric(tr("Graphics clock"), &|v| v.graphics_mhz.map(clock));
    metric(tr("Memory clock"), &|v| v.memory_mhz.map(clock));
    let power = if summary.provider == Provider::Amdgpu {
        tr("SoC power")
    } else {
        tr("Package power")
    };
    metric(power, &|v| {
        v.milliwatts
            .map(|n| format!("{:.1} W", f64::from(n) / 1000.))
    });
    metric(tr("Relative power"), &|v| v.power_percent.map(percent));
}

fn device(ui: &mut Ui, sensor: Sensor, summary: Option<Summary>, fahrenheit: bool) {
    let (label, color) = if sensor == Sensor::Cpu {
        ("CPU", GREEN)
    } else {
        ("GPU", ICE)
    };
    ui.horizontal_wrapped(|ui| {
        ui.colored_label(color, label);
        if let Some(status) = summary {
            caption(ui, source(status.provider));
            caption(ui, trf!("Sampled {0} s ago", status.age.as_secs()));
        }
    });
    if let Some(summary) = summary {
        readings(ui, summary, fahrenheit);
        if summary.provider == Provider::Amdgpu {
            caption(
                ui,
                tr("AMDGPU readings are for display only. SoC power may include the CPU."),
            );
        }
    }
    if summary.is_none_or(|s| s.current.is_none()) {
        caption(ui, missing(sensor));
    }
}

pub(super) fn show(ui: &mut Ui, pid: u16, history: &TemperatureHistory, fahrenheit: bool) {
    ui.add_space(6.);
    if !history.waiting_for_first_sample() {
        let cpu = history.summary(Sensor::Cpu);
        let gpu = history.summary(Sensor::Gpu);
        if ui.available_width() >= 660. {
            ui.columns(2, |cols| {
                device(&mut cols[0], Sensor::Cpu, cpu, fahrenheit);
                device(&mut cols[1], Sensor::Gpu, gpu, fahrenheit);
            });
        } else {
            device(ui, Sensor::Cpu, cpu, fahrenheit);
            ui.add_space(6.);
            device(ui, Sensor::Gpu, gpu, fahrenheit);
        }
    }
    match pid {
        CORE => caption(
            ui,
            tr(
                "The host GPU may be outside this enclosure. Choose Chassis for the enclosure’s own temperature sensor.",
            ),
        ),
        crate::catalog::hanbo::PID => caption(
            ui,
            tr("Read controls again to refresh the coolant temperature and measured speeds."),
        ),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn stale_readings_render_only_as_peaks_and_keep_their_source_and_units() {
        let ctx = Context::default();
        let summary = Summary {
            provider: Provider::WindowsAdapter,
            age: Duration::from_secs(9),
            current: None,
            peak: Figures {
                temperature: 650,
                memory_mhz: Some(2350),
                power_percent: Some(708),
                ..Default::default()
            },
        };
        for width in [280., 450., 700.] {
            let out = crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
                ui.set_width(width);
                device(ui, Sensor::Gpu, Some(summary), true);
                assert!(ui.min_size().x <= width + 1.);
            });
            let labels = out
                .shapes
                .iter()
                .filter_map(|s| match &s.shape {
                    Shape::Text(t) => Some(t.galley.text()),
                    _ => None,
                })
                .collect::<Vec<_>>();
            for label in [
                "NVIDIA (WDDM)",
                "Sampled 9 s ago",
                "Peak · 2 min",
                "149.0 °F",
                "2350 MHz",
                "70.8%",
            ] {
                assert!(labels.contains(&label), "{label}: {labels:?}");
            }
            assert_eq!(labels.iter().filter(|&&label| label == "—").count(), 3);
            assert!(!labels.iter().any(|label| label.ends_with(" W")));
        }
    }
}
