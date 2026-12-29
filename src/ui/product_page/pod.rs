//! Explicit handoff to a device or to linked speakers. A stored profile
//! must never be able to request pairing or disconnect Command mode.
use super::*;
use crate::catalog::{Control, Value, ble::pod::Destination, onboard::pod::PID};

impl App {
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
