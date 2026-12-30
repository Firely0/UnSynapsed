//! Explicit handoff to a device or to linked speakers. A stored profile
//! must never be able to request pairing or disconnect Command mode.
use super::*;
use crate::catalog::{
    Control, Value,
    ble::pod::Destination,
    onboard::pod::{Gesture, PID},
};

const REVIEW: &str = "Review Source click";
const SUGGEST: &str = "One Source click can select the next connected playback device. Save the assignment and enable local playback to use it.";

impl App {
    fn unassigned_source(&self) -> Option<usize> {
        if self.product.pid != Some(PID) {
            return None;
        }
        let p = &PRODUCTS[&PID];
        let (index, button) = p.layout().buttons.iter().enumerate().find(|(_, b)| {
            matches!(
                inputs::route(p, b),
                Some(inputs::Route::Pod(Gesture::Source))
            )
        })?;
        // Even a saved copy of the blank editor's initial key is an
        // explicit choice. Never infer "unassigned" from the caption.
        if let Some(profiles) = self.library.products.get(&p.model)
            && profiles.entries.get(&profiles.selected)?[0].contains_key(&button.id)
        {
            return None;
        }
        Some(index)
    }

    pub(in crate::ui) fn suggest_pod_cycle(&self, current: &Binding) -> bool {
        self.product.layer == 0
            && self.product.draft == Assignment::default()
            && *current == self.product.draft.binding
            && self
                .product
                .editing
                .is_some_and(|index| self.unassigned_source() == Some(index))
    }

    fn pod_source_review(&mut self, ui: &mut Ui) {
        let Some(index) = self.unassigned_source() else {
            return;
        };
        ui.separator();
        caption(ui, tr(SUGGEST));
        let ready = !self.product.assigning()
            && !self.playback.contains_key(&PID)
            && self.pending.is_none()
            && self.product.pod_confirm.is_none();
        if primary(ui, tr(REVIEW), ready) {
            self.edit_product_button(index);
            if self.suggest_pod_cycle(&self.product.draft.binding) {
                // Use the ordinary Audio Function review. This can read
                // the output list, but never saves or switches an endpoint.
                self.start_extra(assignment::Extra::Audio);
            }
        }
    }

    pub(super) fn pod_modes(&mut self, ui: &mut Ui) {
        let speaker = self.hardware.connected.iter().any(|id| {
            PRODUCTS
                .get(id)
                .is_some_and(|device| device.family == "Speaker")
        });
        let live = self.hardware.connected.contains(&PID);
        let read =
            self.hardware.readings.iter().any(|(c, v, _)| {
                *c == Control::PodBattery && matches!(v, Ok(Value::ChargeLevel(_)))
            });
        let busy = self.playback.contains_key(&PID);
        let ready = self.pending.is_none() && live && read && !busy && !self.catalog_preview(PID);
        // Keep the connection action and both destinations in one compact
        // panel. The shared frame stays aligned even when translations wrap.
        compact_card(ui, |ui| {
            if !live || !read || busy {
                ui.horizontal_wrapped(|ui| {
                    if busy {
                        caption(ui, tr("Stop local playback before leaving Command mode."));
                    } else if !live {
                        self.bluetooth_scan_button(ui);
                    } else if primary(ui, tr("Read Control Pod"), self.pending.is_none()) {
                        self.send(Job::Inspect(PID));
                    }
                });
                ui.separator();
            }
            let actions = [Destination::Pairing, Destination::Audio];
            let columns = if ui.available_width() >= 830. { 2 } else { 1 };
            ui.columns(columns, |slots| {
                for (i, a) in actions.into_iter().enumerate() {
                    let ui = &mut slots[i % columns];
                    if i > 0 && columns == 1 {
                        ui.separator();
                    }
                    heading(ui, tr(a.title()));
                    ui.label(match a {
                        Destination::Pairing => tr("Pair the Pod with a computer or phone."),
                        Destination::Audio => tr("Control linked speakers directly from the Pod."),
                    });
                    ui.add_space(4.);
                    ui.horizontal_wrapped(|ui| {
                        let available = ready && (a == Destination::Pairing || speaker);
                        if primary(ui, &crate::i18n::uppercase(tr(a.action())), available) {
                            self.product.pod_confirm = Some(a);
                        }
                        if ui.link(tr("Guide")).clicked() {
                            self.open_tutorial(guides::Topic::Pod);
                        }
                    });
                    ui.add_space(4.);
                    caption(ui, tr(a.hint()));
                    if a == Destination::Audio && !speaker {
                        caption(ui, tr("Connect a supported speaker to switch here. Link the speaker to your Pod first."));
                    }
                }
            });
            self.pod_source_review(ui);
        });
        let Some(a) = self.product.pod_confirm else {
            return;
        };
        let mut send = false;
        let mut close = false;
        let dialog = Modal::new(Id::new("pod-switch"))
            .frame(Frame::popup(ui.style()).inner_margin(20))
            .show(ui.ctx(), |ui| {
                ui.set_width((ui.ctx().content_rect().width() - 84.).clamp(246., 430.));
                heading(ui, tr(a.title()));
                ui.label(tr("This leaves Command mode and can disconnect the Pod from this PC."));
                ui.add_space(8.);
                ui.label(match a {
                    Destination::Pairing => {
                        tr("Connect the new device from its Bluetooth settings while the indicator flashes magenta. A solid magenta light confirms pairing.")
                    }
                    Destination::Audio => tr("Use the Pod with a linked speaker. Triple-press the Source button to return to Command mode."),
                });
                ui.add_space(14.);
                ui.horizontal_wrapped(|ui| {
                    send = primary(ui, a.action(), ready && (a == Destination::Pairing || speaker));
                    close = command(ui, tr("Cancel")).clicked();
                });
            });
        if send || close || dialog.should_close() {
            self.product.pod_confirm = None;
        }
        if send {
            self.send(Job::Pod(
                a,
                std::time::Instant::now() + std::time::Duration::from_secs(9),
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::levels::outputs::{List, Output};
    use unsynapsed_engine::simulation::with_library_root;

    fn card(app: &mut App, ctx: &Context, events: Vec<Event>) -> FullOutput {
        crate::ui::offscreen_frame(
            ctx,
            RawInput {
                events,
                ..Default::default()
            },
            |ui| {
                ui.set_width(530.);
                app.pod_source_review(ui);
            },
        )
    }

    #[test]
    fn source_review_targets_only_the_empty_primary_single_click() {
        let p = &PRODUCTS[&PID];
        let mut app = Box::new(App::workspace(&Context::default()));
        assert!(app.unassigned_source().is_none());
        app.product.select(p);
        let source = app.unassigned_source().unwrap();
        assert_eq!(p.layout().buttons[source].id, "ControlPodSourceClick");
        for (index, input) in p.layout().buttons.iter().enumerate() {
            app.product.start_assignment(index);
            assert_eq!(
                app.suggest_pod_cycle(&Binding::default()),
                index == source,
                "{}",
                input.id
            );
        }
        app.product.start_assignment(source);
        app.product.layer = 1;
        assert!(!app.suggest_pod_cycle(&Binding::default()));
        app.product.layer = 0;
        app.product.draft.binding.value = 105;
        assert!(!app.suggest_pod_cycle(&app.product.draft.binding));
        app.product.draft = Assignment::default();
        for kind in [ActionKind::Disabled, ActionKind::Shortcut] {
            let profiles = app.library.products.entry(PID).or_default();
            profiles.entries.get_mut(&profiles.selected).unwrap()[0].insert(
                "ControlPodSourceClick".into(),
                Assignment {
                    binding: Binding {
                        kind,
                        ..Default::default()
                    },
                    name: None,
                },
            );
            assert!(app.unassigned_source().is_none());
            assert!(!app.suggest_pod_cycle(&Binding::default()));
        }
    }

    #[test]
    fn a_source_suggestion_reads_only_on_request_and_never_saves_or_switches_on_its_own() {
        let dir = tempfile::tempdir().unwrap();
        with_library_root(dir.path(), || {
            let ctx = Context::default();
            let mut app = Box::new(App::workspace(&ctx));
            app.test_desktop(&dir);
            let (worker, script) = Worker::scripted();
            app.worker = worker;
            let p = &PRODUCTS[&PID];
            app.product.select(p);
            app.page = Screen::Product;
            let before = app.library.clone();
            let out = card(&mut app, &ctx, vec![]);
            let pos = out
                .shapes
                .iter()
                .find_map(|s| match &s.shape {
                    Shape::Text(t) if t.galley.text() == tr(REVIEW) => {
                        Some(t.pos + t.galley.size() * 0.5)
                    }
                    _ => None,
                })
                .unwrap();
            assert!(script.next_request().is_none());
            for pressed in [true, false] {
                card(
                    &mut app,
                    &ctx,
                    vec![
                        Event::PointerMoved(pos),
                        Event::PointerButton {
                            pos,
                            button: PointerButton::Primary,
                            pressed,
                            modifiers: Modifiers::NONE,
                        },
                    ],
                );
            }
            assert_eq!(app.shortcuts.panel(), Some(assignment::Extra::Audio));
            let Some((id, Job::Speakers(None), None)) = script.next_request() else {
                panic!("expected an output list read")
            };
            let outputs = List {
                active: [1; 32],
                available: ["Monitor", "USB headset"]
                    .into_iter()
                    .enumerate()
                    .map(|(i, name)| Output {
                        key: [i as u8 + 1; 32],
                        pid: None,
                        label: name.into(),
                        blade: None,
                    })
                    .collect(),
            };
            script.deliver(Some(id), Reply::Speakers(false, Ok(outputs)));
            app.replies();
            let frame = crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
                ui.set_width(202.);
                assert!(
                    app.assignment_actions(ui, true, PID, &Binding::default(), false)
                        .is_none()
                );
            });
            let labels = frame
                .shapes
                .iter()
                .filter_map(|s| match &s.shape {
                    Shape::Text(t) => Some(t.galley.text()),
                    _ => None,
                })
                .collect::<Vec<_>>();
            assert!(labels.contains(&tr("Cycle down")), "{labels:?}");
            assert!(
                labels.contains(&trf!("Next playback device · {0}", "USB headset").as_str()),
                "{labels:?}"
            );
            assert!(!app.shortcuts.proposed());
            assert!(!app.shortcuts.pending_content());
            assert!(app.global_links().is_empty());
            assert_eq!(app.library, before);
            assert!(script.next_request().is_none());
        });
    }
}
