//! Brightness, receiver indicators and effect controls for the shared editor.
use super::*;

pub(super) fn static_color(ui: &mut Ui, rgb: &mut [u8; 3]) {
    if let Some(new) = preset::static_color(ui, Some(*rgb)) {
        *rgb = new;
    }
}

// Bluetooth reports 0–153, while ordinary zones use the full byte range.
// Convert back only after an edit to preserve the exact level on readback.
pub(super) fn brightness(ui: &mut Ui, id: &'static str, level: &mut u8, maximum: u16) {
    let mut percent = ((u16::from(*level) * 100 + maximum / 2) / maximum) as u8;
    let initial = percent;
    card_slider(ui, id, &mut percent, 0..=100, true);
    if percent != initial {
        *level = ((u16::from(percent) * maximum + 50) / 100) as u8;
    }
}

// The controller only acknowledges the level. The caller still requires
// explicit approval before sending it.
pub(super) fn stream_level(ui: &mut Ui, level: &mut Option<u8>, ready: bool) -> bool {
    caption(
        ui,
        tr(
            "Choose a screen brightness. The controller can acknowledge the command, but cannot report its current brightness.",
        ),
    );
    ui.horizontal_wrapped(|ui| {
        for n in 1..=10 {
            ui.selectable_value(level, Some(n), n.to_string());
        }
    });
    primary(ui, tr("Set screen brightness"), ready && level.is_some())
}

pub(super) fn receiver_leds(ui: &mut Ui, modes: &mut [u8; 3]) {
    for (side, mode) in [tr("Left"), tr("Middle"), tr("Right")]
        .into_iter()
        .zip(modes)
    {
        ui.push_id(side, |ui| {
            ui.label(side);
            preset_choices(ui, mode, &[0, 1, 2, 3, 4], |m| {
                tr(Value::receiver_label(m)).into()
            });
        });
    }
}

pub(super) fn pad_level(ui: &mut Ui, c: Control, v: &mut Value) {
    let (mut raw, mixed) = match *v {
        Value::ChargingLevels([x, y]) => (x, x != y),
        Value::Brightness(x) => (x, false),
        _ => unreachable!(),
    };
    let key = ui.id().with(("pad-level", c.label()));
    if raw != 0 && RowGesture::held_start(ui).is_none() {
        ui.data_mut(|d| d.insert_temp(key, raw));
    }
    let mut on = raw != 0 || mixed;
    if field_switch(ui, &mut on, tr("Enabled")).changed() {
        raw = if on {
            ui.data(|d| d.get_temp::<u8>(key)).unwrap_or(255)
        } else {
            0
        };
    }
    if mixed {
        caption(
            ui,
            tr("The two levels differ. Adjust the slider to set both."),
        );
    }
    let mut pc = (u16::from(raw) * 100).div_ceil(255) as u8;
    let was = pc;
    card_slider(ui, "pad-level", &mut pc, 0..=100, true);
    if pc != was {
        raw = (u16::from(pc) * 255 / 100) as u8;
    }
    if !mixed || pc != was || !on {
        *v = match *v {
            Value::ChargingLevels(_) => Value::ChargingLevels([raw; 2]),
            _ => Value::Brightness(raw),
        };
    }
}

pub(super) fn kraken(ui: &mut Ui, id: &mut u8, rgb: &mut [u8; 3]) {
    let before = *id;
    preset_choices(ui, id, &[0, 1, 2, 3], |i| {
        tr(["Off", "Static", "Breathing", "Spectrum"][usize::from(i)]).into()
    });
    if before != *id {
        if matches!(*id, 0 | 3) {
            *rgb = [0; 3];
        } else if *rgb == [0; 3] {
            *rgb = [68, 214, 44];
        }
    }
    if *id == 2 {
        ui.color_edit_button_srgb(rgb);
    }
    if let Some(new) = preset::static_color(ui, (*id == 1).then_some(*rgb)) {
        *id = 1;
        *rgb = new;
    }
}
