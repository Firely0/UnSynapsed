//! A profile may be shared by several transports. Only the selected
//! connection may request levels, and a hub shortcut only navigates.
use super::*;
use crate::catalog::{
    levels::{Flow, binding},
    oled::RECEIVER,
};

impl App {
    pub(super) fn system_levels_visible(&self, p: &Product) -> bool {
        self.hardware.selected == Some(p.pid)
            && self.hardware.connected.contains(&p.pid)
            && !self.catalog_preview(p.pid)
    }

    pub(super) fn has_system_levels(&self, p: &Product, tab: &str) -> bool {
        self.system_levels_visible(p)
            && [Flow::Playback, Flow::Capture]
                .into_iter()
                .any(|flow| binding(p, flow).is_some_and(|b| b.tab == tab))
    }

    pub(super) fn bluetooth_levels(&mut self, ui: &mut Ui) {
        caption(
            ui,
            tr("Use system sound settings for Bluetooth volume and mute."),
        );
        let pane = crate::launcher::properties::Pane::Sound;
        if ui.link(tr(pane.label())).clicked()
            && let Err(e) = pane.open()
        {
            self.hardware.message = trf!("Could not open sound settings. {0}", e);
        }
    }

    pub(super) fn hub_link(&mut self, ui: &mut Ui) -> bool {
        caption(
            ui,
            tr(
                "Connect the OLED Control Hub (0568) and use its OLED tab. Changes here stay in the local profile.",
            ),
        );
        let attached = self.hardware.connected.contains(&RECEIVER)
            && self
                .hardware
                .arrival(RECEIVER)
                .is_some_and(|unit| unit.pid == RECEIVER && !unit.bluetooth);
        if attached
            && let Some(index) = PRODUCTS[&RECEIVER]
                .tabs()
                .iter()
                .position(|tab| *tab == "OLED")
            && primary(
                ui,
                tr("OLED Control Hub"),
                self.pending.is_none() && self.confirmation.is_none(),
            )
        {
            self.open_product(RECEIVER);
            if self.hardware.selected == Some(RECEIVER) && self.product.opened(RECEIVER) {
                self.open_section(index);
            }
            return true;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::units::Unit;

    #[test]
    fn usb_controls_and_system_capture_keep_distinct_cards() {
        use crate::catalog::Control;
        let app = App::workspace(&Context::default());
        for p in PRODUCTS.values().filter(|p| {
            p.controls.contains(&Control::MicrophoneMute)
                || p.controls.contains(&Control::MicrophoneVolume)
        }) {
            let cards = groups(&app, p, "Mic");
            let usb = cards
                .iter()
                .find(|g| g.name == "USB microphone")
                .unwrap_or_else(|| panic!("{:04X}", p.pid));
            assert_eq!(usb.hardware, Some("USB microphone"));
            assert!(usb.fields.is_empty() && usb.model_fields.is_empty());
            if crate::catalog::levels::separate_mic(p.pid) {
                let system = cards.iter().find(|g| g.name == "Microphone").unwrap();
                assert!(system.hardware.is_none());
                assert!(system.fields.iter().any(|f| f.label == "Microphone Volume"));
                assert_eq!(
                    system.fields.iter().any(|f| f.label == "Enabled"),
                    p.pid != 0x529
                );
            }
        }
    }

    #[test]
    fn bluetooth_levels_stay_in_system_settings_and_curves_require_a_device_read() {
        for pid in [0x309, 0x530, 0x534, 0x562, 0x57e, 0x57f, 0x572] {
            let p = &PRODUCTS[&pid];
            assert!(p.bluetooth, "{pid:04X}");
            let ctx = Context::default();
            let mut app = App::workspace(&ctx);
            app.hardware.selected = Some(pid);
            app.hardware.connected = vec![pid];
            let mut form = Form::default();
            let mut curves = 0;
            let mut levels = 0;
            for tab in ["Sound", "Mic"] {
                assert!(!app.has_system_levels(p, tab));
                for g in groups(&app, p, tab) {
                    let level = matches!(g.name, "Volume" | "Microphone");
                    if !(level || pid != 0x572 && g.name.contains("Equalizer")) {
                        continue;
                    }
                    assert_eq!(g.hardware, (!level).then_some(g.name));
                    let frame = crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
                        ui.set_width(410.);
                        app.render_group(ui, p, tab, &g, &mut form, false);
                    });
                    let contains = |needle: &str| {
                        frame.shapes.iter().any(|s|matches!(&s.shape,Shape::Text(t) if t.galley.text().contains(needle)))
                    };
                    if level {
                        assert!(contains(tr(
                            "Use system sound settings for Bluetooth volume and mute."
                        )));
                        levels += 1;
                    } else {
                        assert!(contains(tr(
                            "Editing the local equalizer. Read the device to change its sound."
                        )));
                        assert!(!contains(tr("Write preview to device")));
                        curves += 1;
                    }
                }
            }
            assert_eq!(
                curves,
                if matches!(pid, 0x309 | 0x530 | 0x534) {
                    2
                } else {
                    0
                }
            );
            assert_eq!(levels, if pid == 0x572 { 2 } else { 1 });
            assert!(form.draft.is_empty() && app.pending.is_none());
        }
    }

    #[test]
    fn kraken_display_link_requires_physical_hub_and_never_transfers_edits() {
        for pid in [0x567, 0x572] {
            let cx = Context::default();
            let mut app = App::workspace(&cx);
            let before = app.library.clone();
            app.open_product(pid);
            app.hardware.connected = vec![pid, RECEIVER];
            app.hardware
                .arrivals
                .insert(RECEIVER, Unit::paired(RECEIVER, b"radio"));
            let draw = |app: &mut App, events| {
                crate::ui::offscreen_frame(
                    &cx,
                    RawInput {
                        events,
                        ..Default::default()
                    },
                    |ui| {
                        ui.set_width(380.);
                        app.hub_link(ui);
                    },
                )
            };
            assert!(!draw(&mut app, vec![]).shapes.iter().any(
                |s| matches!(&s.shape,Shape::Text(t) if t.galley.text()==tr("OLED Control Hub"))
            ));
            app.hardware
                .arrivals
                .insert(RECEIVER, Unit::new(RECEIVER, b"usb", 1));
            super::super::tests::click_label(
                &mut |events| draw(&mut app, events),
                tr("OLED Control Hub"),
            );
            assert_eq!(app.hardware.selected, Some(RECEIVER));
            assert_eq!(PRODUCTS[&RECEIVER].tabs()[app.product.section], "OLED");
            assert!(app.pending.is_none() && app.library == before);
        }
    }
}
