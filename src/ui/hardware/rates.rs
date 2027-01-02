//! The active desktop rate, queued selection and loaded profile preview
//! can all differ from the device's current full-screen polling rate.
use super::*;
use crate::catalog::polling::{Rule, Status};

pub(super) struct Rates {
    pid: u16,
    receiver: Option<u16>,
    shared_dock: bool,
    header_saved: Option<(u8, u16)>,
    limit: u16,
    ready: bool,
    active: Option<(Status, Rule)>,
    manual: Vec<(Control, u16)>,
    clicked: Option<(Control, u16, u16)>,
}

impl Rates {
    // Capture the current rule and queued values before borrowing the rows
    // mutably. Every rate control in this frame has the same rule owner.
    pub(super) fn new(
        app: &App,
        pid: u16,
        limit: u16,
        ready: bool,
        header_saved: Option<(u8, u16)>,
    ) -> Self {
        let active = app.active_rate(pid);
        let owns_rule = active.is_none_or(|s| app.editing_rate_owner(s));
        let manual = app
            .hardware
            .display_rows()
            .iter()
            .filter_map(|(c, old, _)| {
                if let Ok(Value::Polling(hz)) = old {
                    Some((*c, app.shown_manual_rate(pid, *c, *hz)))
                } else {
                    None
                }
            })
            .collect();
        Self {
            pid,
            receiver: app.hardware.radios.get(&pid).copied(),
            shared_dock: app.hardware.shared_dock,
            header_saved,
            limit,
            ready: ready && owns_rule,
            active: active.map(|s| (s, app.shown_rule(s))),
            manual,
            clicked: None,
        }
    }

    pub(super) fn threshold_warning(&self, hardware: &Browser) -> Option<&'static str> {
        power::threshold_polling(
            self.pid,
            self.receiver
                .map(|rx| (rx, rx == crate::model::DOCK && self.shared_dock)),
            hardware
                .display_rows()
                .iter()
                .filter_map(|(c, result, _)| result.as_ref().ok().map(|v| (*c, v))),
        )
        .err()
    }

    pub(super) fn hint(&self, ui: &mut Ui, c: Control) {
        let Some(note) =
            crate::catalog::polling::mouse_hint(self.pid, self.receiver, self.shared_dock, c)
        else {
            return;
        };
        // Do not repeat the verified slot rate already in this card's header.
        let prefix = c
            .saved_polling()
            .filter(|saved| Some(*saved) == self.header_saved)
            .map(|(slot, hz)| format!("Slot {slot} saved rate {hz} Hz."));
        let remaining = prefix
            .as_deref()
            .and_then(|prefix| note.strip_prefix(prefix))
            .unwrap_or(&note)
            .trim();
        if !remaining.is_empty() {
            caption(ui, notice(remaining));
        }
    }

    // Return only an explicit profile save. Loading a preview has no
    // effect on the desktop rate until the user chooses to apply it.
    pub(super) fn show(&mut self, ui: &mut Ui, row: &live::Row, old_hz: u16) -> Option<Value> {
        let pid = self.pid;
        let c = row.control;
        let stored = row.stored;
        let rates = c.rates_for(pid);
        let available = self.ready
            && rates.iter().any(|&hz| hz <= self.limit)
            && self
                .active
                .is_none_or(|(s, _)| s.rate.is_some() && c.switchable_polling(pid));
        let desktop = self.active.map_or(old_hz, |(s, _)| s.rule.desktop);
        let selected = self
            .active
            .map(|(_, shown)| shown.desktop)
            .unwrap_or_else(|| {
                self.manual
                    .iter()
                    .find(|(control, _)| *control == c)
                    .map_or(old_hz, |(_, hz)| *hz)
            });
        let preview_id = ui
            .id()
            .with(("preview-rate", desktop, self.active.map(|(s, _)| s.slot)));
        let mut loaded = ui
            .data(|d| d.get_temp::<u16>(preview_id))
            .filter(|&hz| stored == Some(Value::Polling(hz)) && hz != desktop);
        let mut clicked = None;
        let mut save = None;
        ui.add_enabled_ui(available, |ui| {
            if row.menu {
                let value = Value::Polling(loaded.unwrap_or(selected));
                match profile_menu(
                    ui,
                    pid,
                    c,
                    value,
                    stored,
                    Some(Value::Polling(desktop)),
                    (row.show_name, false),
                ) {
                    Choice::Load => {
                        if let Some(Value::Polling(hz)) = stored {
                            loaded = Some(hz);
                        }
                    }
                    Choice::Device => loaded = None,
                    Choice::Save if available => save = Some(value),
                    _ => {}
                }
            }
            clicked = rate_choices(ui, rates, self.limit, Some(loaded.unwrap_or(selected)));
            if let Some(hz) = loaded {
                caption(ui, trf!("Desktop rate · {0} Hz", desktop));
                ui.horizontal_wrapped(|ui| {
                    if command(ui, tr("Write preview to device")).clicked() {
                        clicked = Some(hz);
                    }
                    if small(ui, tr("Revert")).clicked() {
                        loaded = None;
                    }
                });
            } else if desktop > self.limit || !rates.contains(&desktop) {
                caption(
                    ui,
                    trf!("On device · {0}", reading(pid, c, Value::Polling(desktop))),
                );
            }
        });
        if let Some(hz) = row.unavailable {
            live::unavailable_rate_caption(ui, hz);
        } else if let Some(Value::Polling(hz)) = stored
            && hz != desktop
            && loaded.is_none()
            && selected == desktop
        {
            let label = if self.active.is_some() {
                trf!("Desktop rate · {0} Hz", desktop)
            } else {
                trf!("On device · {0}", reading(pid, c, Value::Polling(desktop)))
            };
            caption(ui, label);
            caption(ui, trf!("Saved in this profile · {0} Hz", hz));
            if ui
                .add_enabled(
                    available,
                    Button::new(trf!("Apply saved {0}", reading(pid, c, Value::Polling(hz)))),
                )
                .clicked()
            {
                clicked = Some(hz);
            }
        }
        if let Some(hz) = clicked.filter(|_| available) {
            loaded = None;
            self.clicked = Some((c, old_hz, hz));
        }
        ui.data_mut(|d| {
            if let Some(hz) = loaded {
                d.insert_temp(preview_id, hz);
            } else {
                d.remove::<u16>(preview_id);
            }
        });
        if rates.iter().any(|hz| *hz > self.limit) {
            caption(ui, trf!("Up to {0} Hz on this connection.", self.limit));
        }
        self.hint(ui, c);
        save
    }

    pub(super) fn queue_click(self, app: &mut App, ctx: &Context) -> bool {
        let Some((control, old, next)) = self.clicked else {
            return false;
        };
        if let Some((status, rule)) = self.active {
            app.queue_active_rate(
                control,
                status,
                Rule {
                    desktop: next,
                    ..rule
                },
                true,
            );
        } else {
            app.queue_manual_rate(self.pid, control, old, next);
        }
        ctx.request_repaint_after(polling_edit::DELAY);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::units::Unit;
    use crate::ui::test_input::{drag, frame, label};

    #[test]
    fn loading_and_reverting_a_rate_never_queues_the_preview() {
        let ctx = Context::default();
        let (mut app, script) = App::scripted(&ctx);
        let pid = 0xaa;
        let p = &PRODUCTS[&pid];
        let control = *p.controls.iter().find(|c| c.polling_control()).unwrap();
        let profiles = app.library.products.entry(p.model).or_default();
        profiles.settings.insert(
            profiles.selected.clone(),
            [(pid, [(setting_key(control), Value::Polling(500))].into())].into(),
        );
        app.open_product(pid);
        app.hardware.select(pid);
        app.hardware.connected.push(pid);
        app.hardware
            .arrivals
            .insert(pid, Unit::new(pid, b"test", 1));
        app.hardware
            .received(pid, Ok(vec![(control, Ok(Value::Polling(1000)))]));
        let readings = app.hardware.readings.clone();
        let library = app.library.clone();
        let card = Id::new("polling");
        let draw = |app: &mut App, events, load| {
            frame(&ctx, 640., events, |ui| {
                begin_card_profiles(ui, card);
                app.product_controls(ui, pid, Some((control.tab_for(pid), "Polling Rate")));
                if load {
                    let entries = ui.data(|d| d.get_temp::<CardProfiles>(card)).unwrap();
                    let entry = &entries.entries[0];
                    assert!(
                        entry
                            .actions
                            .iter()
                            .any(|(_, action)| *action == Choice::Load)
                    );
                    let frame = ui.ctx().cumulative_frame_nr();
                    ui.data_mut(|d| d.insert_temp(entry.id, (Choice::Load, entry.snapshot, frame)));
                }
                end_card_profiles(ui, card, pos2(620., 20.), "");
            })
        };
        for action in ["Revert", "Write preview to device"] {
            draw(&mut app, vec![], true);
            let at = label(&draw(&mut app, vec![], false), tr(action));
            assert!(!app.rate_queued(pid));
            for event in drag(at, at, PointerButton::Primary) {
                draw(&mut app, vec![event], false);
            }
            assert_eq!(app.rate_queued(pid), action != "Revert");
            assert_eq!(app.hardware.readings, readings);
            assert_eq!(app.library, library);
            assert!(script.next_request().is_none());
        }
    }
}
