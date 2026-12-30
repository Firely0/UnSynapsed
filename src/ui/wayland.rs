//! Share USB source identity and labels between the recorder and the
//! optional device-specific shortcut session. Never persist an arrival.
use super::*;
mod entry;
mod setup;
use crate::catalog::{
    PRODUCTS,
    onboard::local::physical::{keyboard, record::Sources},
    units::{Scope, Unit},
};
pub(super) use setup::{Setup, input_row, permission};

pub(super) fn input_choice(
    ui: &mut Ui,
    label: &str,
    selected: &mut Option<Unit>,
    choices: &[(Unit, String)],
) {
    let shown = selected.map_or(tr("None"), |unit| {
        choices
            .iter()
            .find(|(u, _)| *u == unit)
            .map_or(tr("Device unavailable"), |(_, name)| name.as_str())
    });
    ui.label(label);
    ComboBox::from_id_salt(("wayland-input", label))
        .width(218.)
        .truncate()
        .selected_text(shown)
        .show_ui(ui, |ui| {
            ui.selectable_value(selected, None, tr("None"));
            for (unit, name) in choices {
                ui.selectable_value(selected, Some(*unit), name);
            }
        })
        .response
        .on_hover_text(shown);
}

pub(super) fn receiver_notice(ui: &mut Ui, sources: impl IntoIterator<Item = Option<Unit>>) {
    if sources.into_iter().flatten().any(Sources::receiver) {
        caption(
            ui,
            tr("Any device on this receiver can send the selected inputs."),
        );
    }
}
impl App {
    pub(super) fn usb_input_available(&self, unit: &Unit, mouse: bool) -> bool {
        if !self.hardware.inventory_current || !Sources::eligible(*unit, mouse) {
            return false;
        }
        if unit.pid == crate::pairing::HYPERPOLLING {
            return self.hardware.arrivals.get(&unit.pid) == Some(unit)
                && self
                    .hardware
                    .receiver_slots
                    .get(&unit.pid)
                    .is_some_and(|slots| {
                        slots.receiver == unit.pid
                            && slots.known()
                            && slots.hyperpolling_mode()
                                == Some(if mouse {
                                    crate::pairing::Kind::Mouse
                                } else {
                                    crate::pairing::Kind::Keyboard
                                })
                            && slots.devices().any(|d| d.awake)
                    });
        }
        // A bundled receiver can expose the other input class only
        // while the reviewed radio actually routes an awake child.
        !crate::pairing::original::host(unit.pid)
            || crate::pairing::keyboard(unit.pid) != mouse
            || self.hardware.radios.iter().any(|(&pid, &host)| {
                host == unit.pid
                    && crate::pairing::keyboard(pid) != mouse
                    && self.hardware.arrival(pid) == Some(*unit)
            })
    }

    pub(super) fn usb_inputs(&self, mouse: bool) -> Vec<(Unit, String)> {
        if !self.hardware.inventory_current {
            return Vec::new();
        }
        // Radio children sharing a dock are not separate USB event devices.
        // Disambiguate twins in the same order as their device tabs.
        let units = self
            .hardware
            .arrivals
            .values()
            .chain(&self.hardware.units)
            .copied()
            .filter(|unit| self.usb_input_available(unit, mouse))
            .collect::<Vec<_>>();
        units
            .iter()
            .enumerate()
            .map(|(i, &unit)| {
                let name = PRODUCTS[&unit.pid].name;
                let same = |u: &&Unit| u.pid == unit.pid;
                let suffix = if units.iter().filter(same).count() > 1 {
                    format!(" ({})", units[..=i].iter().filter(same).count())
                } else {
                    String::new()
                };
                (unit, format!("{name}{suffix}  ·  {:04X}", unit.pid))
            })
            .collect()
    }

    pub(super) fn wayland_keyboard_choice(&self, ui: &mut Ui) {
        let mut choices = self.usb_inputs(false);
        choices.retain(|(u, _)| keyboard::eligible(*u));
        if !choices.is_empty() {
            ui.collapsing(tr("Wayland keyboard interface"), |ui| {
                keyboard_choice(ui, &choices)
            });
        }
    }
}

fn keyboard_choice(ui: &mut Ui, choices: &[(Unit, String)]) {
    use std::sync::{Arc, OnceLock};
    type Check = Arc<OnceLock<Option<keyboard::Detection>>>;
    let id = ui.make_persistent_id("typing-keyboard");
    let mut choice = ui
        .data(|d| d.get_temp::<Unit>(id))
        .filter(|u| choices.iter().any(|(x, _)| x == u));
    if let [(unit, label)] = choices {
        ui.label(label);
        choice = Some(*unit);
    } else {
        input_choice(ui, tr("Keyboard"), &mut choice, choices);
    }
    let Some(unit) = choice else {
        ui.data_mut(|d| d.remove::<Unit>(id));
        return;
    };
    if choices.len() > 1 {
        ui.data_mut(|d| d.insert_temp(id, unit));
    }
    let key = id.with(unit);
    let checking = ui.data(|d| d.get_temp::<Check>(key));
    if checking.as_ref().is_some_and(|c| c.get().is_none()) {
        caption(ui, tr("Checking USB devices…"));
    } else if keyboard::identified(unit) {
        caption(
            ui,
            tr(
                "New game mappings and shortcut blocks will use this interface until you disconnect the keyboard or exit UnSynapsed.",
            ),
        );
        if small(ui, tr("Reset")).clicked() {
            keyboard::forget(unit);
            ui.data_mut(|d| d.remove::<Check>(key));
        }
    } else {
        caption(
            ui,
            tr(
                "If two keyboard interfaces match, hold Left Shift on this keyboard and click Identify. Keep holding until the check finishes.",
            ),
        );
        if small(ui, tr("Identify")).clicked() {
            let result = Check::default();
            let output = result.clone();
            let ctx = ui.ctx().clone();
            if std::thread::Builder::new()
                .name("identify-keyboard".into())
                .spawn(move || {
                    let outcome = Scope::Device(unit).run(|| keyboard::identify(unit));
                    let _ = output.set(outcome.ok());
                    ctx.request_repaint();
                })
                .is_err()
            {
                let _ = result.set(None);
            }
            ui.data_mut(|d| d.insert_temp(key, result));
            ui.ctx().request_repaint();
        } else if let Some(result) = checking.as_ref().and_then(|c| c.get()) {
            if matches!(result, Some(keyboard::Detection::Single)) {
                caption(ui, tr("Found one typing interface. No selection needed."));
            } else {
                caption(
                    ui,
                    tr(
                        "Could not identify one typing interface. Check input permissions and try again with only Left Shift held.",
                    ),
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn hyperpolling_offers_only_the_installed_input_class_on_wayland() {
        use crate::pairing::{HYPERPOLLING, Inventory};
        let mut app = App::workspace(&Context::default());
        let unit = Unit::new(HYPERPOLLING, b"HyperPolling", 1);
        app.hardware.inventory_current = true;
        app.hardware.arrivals.insert(unit.pid, unit);
        assert!(app.usb_inputs(true).is_empty() && app.usb_inputs(false).is_empty());
        for (kind, active, hi, lo) in [(true, 1, 0, 0xe8), (false, 1, 2, 0xd2), (false, 0, 2, 0xd2)]
        {
            let mut link =
                unsynapsed_engine::simulation::receiver(unit.pid, [1, active, hi, lo, 0, 0, 0]);
            app.hardware
                .receiver_slots
                .insert(unit.pid, Inventory::read(&mut link).unwrap());
            assert_eq!(app.usb_inputs(kind).len(), active as usize);
            assert!(app.usb_inputs(!kind).is_empty());
            assert_eq!(app.usb_input_available(&unit, kind), active != 0);
            assert!(!app.usb_input_available(&unit, !kind));
        }
        app.hardware.arrivals.clear();
        assert!(app.usb_inputs(true).is_empty() && app.usb_inputs(false).is_empty());
    }

    #[test]
    fn a_bundled_mouse_stops_offering_keyboard_input_when_the_child_leaves() {
        let mut app = App::workspace(&Context::default());
        let unit = Unit::new(0x00b8, b"dongle", 1);
        app.hardware.inventory_current = true;
        app.hardware.arrivals.insert(unit.pid, unit);
        app.hardware.radios.insert(0x02da, unit.pid);
        app.hardware.connected.extend([unit.pid, 0x02da]);
        assert!(app.usb_input_available(&unit, false));
        app.hardware.radios.clear();
        assert!(!app.usb_input_available(&unit, false));
        assert!(app.usb_input_available(&unit, true));
        app.hardware.inventory_current = false;
        assert!(!app.usb_input_available(&unit, true));
    }

    #[test]
    fn keyboard_check_names_the_right_device_and_never_picks_between_twins() {
        let units = [
            (Unit::new(0x228, b"one", 1), "Keyboard (1)".to_string()),
            (Unit::new(0x228, b"two", 2), "Keyboard (2)".to_string()),
        ];
        for &lang in Language::ALL {
            lang.activate();
            let ctx = Context::default();
            configure(&ctx);
            let screen = |choices: &[(Unit, String)]| {
                crate::ui::offscreen_frame(
                    &ctx,
                    RawInput {
                        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(310., 330.))),
                        ..Default::default()
                    },
                    |ui| keyboard_choice(ui, choices),
                )
                .shapes
                .into_iter()
                .filter_map(|s| match s.shape {
                    Shape::Text(t) => {
                        assert!(t.visual_bounding_rect().right() <= 312., "{lang:?}");
                        Some(t.galley.text().to_owned())
                    }
                    _ => None,
                })
                .collect::<Vec<_>>()
            };
            assert!(!screen(&units).iter().any(|s| s == tr("Identify")));
            let one = screen(&units[..1]);
            assert!(one.contains(&units[0].1));
            assert!(one.iter().any(|s| s == tr("Identify")));
            assert!(!screen(&units).iter().any(|s| s == tr("Identify")));
        }
    }
}
