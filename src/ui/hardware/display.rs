use super::*;
use crate::catalog::display::{
    COLORS, CORNERS, FAST, Field, GAMES, Gaming, INPUTS, LAYOUTS, Panel,
};

fn choose(ui: &mut Ui, label: &str, v: &mut u8, items: &[&str]) {
    ui.label(label);
    let names: Vec<&str> = items.iter().map(|text| tr(text)).collect();
    if let Some(index) = option_strip(ui, &names, usize::from(*v)) {
        *v = index as u8;
    }
}
fn level(ui: &mut Ui, n: &mut u8, label: &str) {
    ui.label(label);
    amount(ui, label, n, 0..=100, 1, "%", true);
}

pub(super) fn editor(
    ui: &mut Ui,
    pid: u16,
    f: Field,
    v: &mut Panel,
    header: Option<CardHeaderSwitch>,
) {
    match v {
        Panel::Gaming(g) => {
            let key = ui.id().with("custom-gaming");
            let last = *g;
            let start = RowGesture::held_start(ui);
            if last.preset == 5 && start.is_none() {
                ui.data_mut(|d| d.insert_temp(key, last));
            }
            choose(ui, tr("Preset"), &mut g.preset, &GAMES);
            if g.preset != last.preset {
                *g = if g.preset == 5 {
                    ui.data_mut(|d| d.get_temp::<Gaming>(key))
                        .unwrap_or(Gaming { preset: 5, ..last })
                } else {
                    Gaming::preset(pid, g.preset)
                };
            }
            let prev = *g;
            level(ui, &mut g.brightness, tr("Screen Brightness"));
            level(ui, &mut g.contrast, tr("Screen Contrast"));
            choose(
                ui,
                tr("Overdrive"),
                &mut g.overdrive,
                &["Off", "Weak", "Strong"],
            );
            choose(ui, tr("Gamma"), &mut g.gamma, &["1.4", "1.8", "2.2"]);
            if pid == FAST {
                choose(
                    ui,
                    tr("Color Gamut"),
                    &mut g.gamut,
                    &["Native", "DCI-P3", "Rec. 709"],
                );
            }
            if prev != *g {
                g.preset = 5;
                // Dragging back to the original level also restores its preset.
                if let Some(Value::Panel(Panel::Gaming(original))) = start
                    && *g
                        == (Gaming {
                            preset: 5,
                            ..original
                        })
                {
                    *g = original;
                }
            }
        }
        Panel::Color { preset, gain } => {
            let key = ui.id().with("custom-gains");
            let was = *preset;
            if was == 5 {
                ui.data_mut(|d| d.insert_temp(key, *gain));
            }
            choose(ui, tr("Preset"), preset, &COLORS);
            if was != *preset {
                *gain = if *preset == 5 {
                    ui.data_mut(|d| d.get_temp(key)).unwrap_or([50; 3])
                } else {
                    [50; 3]
                };
            }
            if *preset == 5 {
                for (level_name, n) in [tr("Red"), tr("Green"), tr("Blue")]
                    .into_iter()
                    .zip(gain.iter_mut())
                {
                    level(ui, n, level_name);
                }
            }
        }
        Panel::Input(n) => choose(ui, tr("Input Source"), n, &INPUTS),
        Panel::Counter(n) => {
            let mut enabled = *n > 0;
            master_switch(ui, header, &mut enabled, tr("Show refresh rate"));
            if enabled {
                let mut index = n.saturating_sub(1);
                choose(ui, tr("Position"), &mut index, &CORNERS);
                *n = index + 1;
            } else {
                *n = 0;
            }
        }
        Panel::Enabled(on) => {
            master_switch(
                ui,
                header,
                on,
                match f {
                    Field::Hdr => tr("Automatic HDR"),
                    Field::Adaptive => tr("Enable Adaptive Sync"),
                    _ => tr("Enable THX Cinema"),
                },
            );
        }
        Panel::Dual {
            mode,
            input,
            size,
            position,
        } => {
            choose(ui, tr("Mode"), mode, &LAYOUTS);
            if *mode != 0 {
                let mut src = input.saturating_sub(1);
                choose(ui, tr("Input Source"), &mut src, &INPUTS[1..]);
                *input = src + 1;
                if *mode == 1 {
                    choose(
                        ui,
                        tr("Size"),
                        size,
                        &[tr("Small"), tr("Medium"), tr("Large")],
                    );
                    choose(ui, tr("Position"), position, &CORNERS);
                } else {
                    *size = 0;
                    *position = 3;
                }
            }
        }
    }
}
