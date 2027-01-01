//! Audio source selection, headset listening modes and sidetone controls.
use super::*;
use crate::catalog::listening::{Field, Mode};

fn bluetooth_switch(ui: &mut Ui, mode: &mut Mode) {
    if *mode == Mode::Bluetooth {
        caption(
            ui,
            tr("Bluetooth is active. Use the source control on your device to switch back."),
        );
    } else {
        let button = command(ui, tr("SWITCH TO BLUETOOTH MODE"));
        let width = ui.available_width().clamp(200., 366.);
        Popup::from_toggle_button_response(&button)
            .width(width)
            .close_behavior(PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| {
                ui.set_width(width - 18.);
                heading(ui, tr("Switch to Bluetooth mode?"));
                ui.label(tr("The device will leave your current audio connection. Customization may be unavailable until you switch back."));
                ui.add_space(10.);
                ui.horizontal_wrapped(|ui| {
                    if primary(ui, tr("SWITCH"), true) {
                        *mode = Mode::Bluetooth;
                        ui.close();
                    }
                    if command(ui, tr("Cancel")).clicked() {
                        ui.close();
                    }
                });
            });
        caption(
            ui,
            tr("Use the source control on your device to return to USB or 2.4 GHz."),
        );
    }
}

fn nommo_source(ui: &mut Ui, mode: &mut Mode) {
    let choices = Field::NommoSource.choices();
    let labels = choices
        .iter()
        .map(|choice| tr(choice.label()))
        .collect::<Vec<_>>();
    let selected = choices
        .iter()
        .position(|choice| *choice == *mode)
        .unwrap_or(choices.len());
    if let Some(next) = option_strip(ui, &labels, selected) {
        *mode = choices[next];
    }
}

pub(super) fn listening(ui: &mut Ui, f: Field, mode: &mut Mode) {
    match f {
        Field::BluetoothSwitch => return bluetooth_switch(ui, mode),
        Field::NommoSource => return nommo_source(ui, mode),
        _ => {}
    }
    for &m in f.choices() {
        radio_value(ui, mode, m, tr(m.label()));
    }
    if f == Field::Source {
        caption(
            ui,
            tr("Changes the active input immediately. Profiles leave the input unchanged."),
        );
    }
    if *mode == Mode::Smart {
        crate::ui::style::FeatureDisclosure::software_with_origin(true, false).show(ui);
        caption(
            ui,
            tr(
                "While UnSynapsed is running, switch to low latency when a linked game opens and back to extended range when it closes.",
            ),
        );
    }
}

pub(super) fn cancellation(
    ui: &mut Ui,
    pid: u16,
    state: &mut u8,
    level: &mut u8,
    header: Option<CardHeaderSwitch>,
) {
    use crate::catalog::noise::{AMBIENT, ANC, adjustable};
    let key = ui.make_persistent_id(("cancellation", pid));
    let (mut mode, mut strength) = ui
        .data(|d| d.get_temp::<(u8, u8)>(key))
        .unwrap_or((ANC, 10));
    if *state != 0 {
        mode = *state;
    }
    if adjustable(pid) && *state == ANC {
        strength = *level;
    }
    let mut on = *state != 0;
    master_switch(ui, header, &mut on, tr("Enabled"));
    ui.add_enabled_ui(on, |ui| {
        preset_choices(ui, &mut mode, &[ANC, AMBIENT], |value| {
            if value == ANC {
                "ANC".into()
            } else {
                tr("Ambient").into()
            }
        });
    });
    *state = if on { mode } else { 0 };
    if adjustable(pid) {
        if *state == ANC {
            card_slider(ui, "anc-level", &mut strength, 1..=10, true);
        }
        *level = if *state == ANC { strength } else { 0 };
    }
    ui.data_mut(|d| d.insert_temp(key, (mode, strength)));
}

pub(super) fn sidetone(ui: &mut Ui, pid: u16, n: &mut u8, header: Option<CardHeaderSwitch>) {
    use crate::catalog::sidetone;
    if crate::catalog::nxp::known(pid) {
        preset_choices(ui, n, &[0, 1, 2, 3, 4], |step| {
            format!("{}%", sidetone::display(pid, step))
        });
        return;
    }
    let avnera = sidetone::avnera_steps(pid).is_some();
    if pid == crate::catalog::kraken::INLINE || avnera {
        let memory = ui.id().with(("inline-sidetone", pid));
        if *n > 0 && RowGesture::held_start(ui).is_none() {
            ui.data_mut(|d| d.insert_temp(memory, *n));
        }
        let mut on = *n > 0;
        if master_switch(ui, header, &mut on, tr("Enabled")).changed() {
            *n = if on {
                ui.data(|d| d.get_temp::<u8>(memory))
                    .unwrap_or(if avnera { 4 } else { 8 })
            } else {
                0
            };
        }
    }
    let mut v = sidetone::display(pid, *n);
    let before = v;
    let max = if sidetone::percentage(pid) { 100 } else { 15 };
    card_slider(ui, "monitor-volume", &mut v, 0..=max, true);
    if before != v
        && let Some(value) = sidetone::raw(pid, v)
    {
        *n = value;
    }
    if avnera {
        caption(
            ui,
            tr(
                "This sets the headset level. Sidetone may require a voice app using the microphone.",
            ),
        );
    }
}

pub(super) fn headset(ui: &mut Ui, s: crate::catalog::headset::Setting, raw: &mut u16) {
    if s == crate::catalog::headset::Setting::Cycle {
        caption(
            ui,
            tr("Keep the active mode enabled while choosing the functions to cycle through."),
        );
        for (i, &(_, label)) in s.options().iter().enumerate() {
            let mut enabled = *raw & (1 << i) != 0;
            let last = enabled && raw.count_ones() == 1;
            if ui
                .add_enabled_ui(!last, |ui| check_option(ui, &mut enabled, tr(label)))
                .inner
                .changed()
            {
                *raw ^= 1 << i;
            }
        }
    } else {
        for &(option, label) in s.options() {
            radio_value(ui, raw, option, tr(label));
        }
    }
}

pub(super) fn seiren(ui: &mut Ui, s: crate::catalog::seiren::Field, index: &mut u8) {
    if let Some(i) = option_strip(
        ui,
        &s.options().iter().map(|v| tr(v)).collect::<Vec<_>>(),
        usize::from(*index),
    ) {
        *index = i as u8;
    }
    if s == crate::catalog::seiren::Field::Tap && *index == 1 {
        caption(
            ui,
            tr("Double-tap to cycle the lighting effect. Hold to switch the dial function."),
        );
    }
}

#[test]
fn bluetooth_switch_waits_for_confirmation() {
    use crate::ui::test_input::{drag, frame, label};

    let ctx = Context::default();
    let mut mode = Mode::Usb;
    let draw = |mode: &mut Mode, events| {
        frame(&ctx, 540., events, |ui| {
            listening(ui, Field::BluetoothSwitch, mode)
        })
    };
    let click = |mode: &mut Mode, text: &str| {
        let pos = label(&draw(mode, vec![]), tr(text));
        for event in drag(pos, pos, PointerButton::Primary) {
            draw(mode, vec![event]);
        }
    };
    for (action, expected) in [("Cancel", Mode::Usb), ("SWITCH", Mode::Bluetooth)] {
        click(&mut mode, "SWITCH TO BLUETOOTH MODE");
        assert_eq!(mode, Mode::Usb);
        click(&mut mode, action);
        assert_eq!(mode, expected);
    }
}
