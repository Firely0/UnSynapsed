use super::*;
use crate::catalog::speakers::nommo::{Equalizer, FREQUENCIES, Mode, Program};

pub(super) fn editor(ui: &mut Ui, eq: &mut Equalizer) {
    let key = ui.id().with("speaker-programs");
    let mut programs = ui
        .data(|d| d.get_temp::<[Program; 2]>(key))
        .unwrap_or([Program::Game; 2]);
    let active = match eq.mode {
        Mode::Thx => 0,
        Mode::Dolby(p) => {
            programs[0] = p;
            1
        }
        Mode::Preset(p) => {
            programs[1] = p;
            2
        }
        Mode::Custom => 2,
    };
    if let Some(i) = option_strip(ui, &["THX", "Dolby", tr("Preset")], active) {
        eq.mode = match i {
            0 => Mode::Thx,
            1 => Mode::Dolby(programs[0]),
            _ => Mode::Preset(programs[1]),
        };
    }
    if eq.mode == Mode::Thx {
        return;
    }
    ui.add_space(10.);
    let dolby = matches!(eq.mode, Mode::Dolby(_));
    let options = [Program::Game, Program::Movie, Program::Music];
    let labels = &[tr("Game"), tr("Movie"), tr("Music"), tr("Custom")][..if dolby { 3 } else { 4 }];
    let selected = match eq.mode {
        Mode::Custom => 3,
        Mode::Preset(p) | Mode::Dolby(p) => options
            .iter()
            .position(|&program| program == p)
            .unwrap_or(0),
        Mode::Thx => return,
    };
    if let Some(i) = option_strip(ui, labels, selected) {
        eq.mode = if i == 3 {
            Mode::Custom
        } else if dolby {
            Mode::Dolby(options[i])
        } else {
            Mode::Preset(options[i])
        };
    }
    ui.data_mut(|d| d.insert_temp(key, programs));
    if !dolby {
        let labels = FREQUENCIES.map(|f| {
            if f < 1000 {
                format!("{f}Hz")
            } else {
                format!("{}kHz", f / 1000)
            }
        });
        let fields = labels.each_ref().map(|s| (s.as_str(), -9, 9));
        let old = eq.gains();
        let mut gains = old;
        frequency_chart(ui, &fields, &mut gains);
        if old != gains {
            eq.edit(gains);
        }
        ui.horizontal_wrapped(|ui| {
            caption(ui, tr("Gain (dB)"));
            if small(ui, tr("Reset bands")).clicked() {
                eq.reset();
            }
        });
    }
}
