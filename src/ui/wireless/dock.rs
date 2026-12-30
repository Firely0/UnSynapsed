//! Both generations of Mouse Dock share a connection card. Show observed
//! slots separately from verified routes. Only the latter can open an editor.
use super::*;
use crate::i18n::uppercase;

fn link(ui: &mut Ui, name: &str) -> bool {
    ui.add(
        Label::new(RichText::new(name).strong().underline())
            .sense(Sense::click())
            .wrap(),
    )
    .on_hover_text(tr("Open Device Settings"))
    .clicked()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Child {
    Routed,
    Asleep,
    Conflict(u16),
    Unavailable,
}

impl hardware::Browser {
    // A keyboard paired through a mouse is a logical child. Never offer
    // that keyboard's own dongle unless the physical receiver is present.
    pub(super) fn pairing_receiver(&self, pid: u16) -> Option<u16> {
        let physical = |id| self.connected.contains(&id) && !self.radios.contains_key(&id);
        let host = self.radios.get(&pid).copied().unwrap_or(pid);
        if physical(host) && crate::pairing::is_receiver(host) {
            return Some(host);
        }
        let radio = radio_for(pid);
        let mut candidates = receivers()
            .map(|&(id, _)| id)
            .filter(|&id| physical(id) && radio.is_none_or(|r| r == id || supports(id, r)));
        let first = candidates.next()?;
        if candidates.next().is_none() {
            return Some(first);
        }
        // Multiple compatible receivers can remember the same radio.
        // Require an explicit choice unless there is exactly one match.
        let radio = radio?;
        let mut paired = receivers().map(|&(id, _)| id).filter(|&id| {
            physical(id)
                && self
                    .slots(id)
                    .is_some_and(|list| list.known() && list.devices().any(|d| d.pid == radio))
        });
        let paired_id = paired.next()?;
        paired.next().is_none().then_some(paired_id)
    }

    fn paired_peer(&self, pid: u16) -> Option<(u16, u16, bool)> {
        let radio = radio_for(pid)?;
        let rx = self.pairing_receiver(pid)?;
        let slots = self.slots(rx)?;
        if !slots.known() || self.inventory_failed() || !slots.devices().any(|d| d.pid == radio) {
            return None;
        }
        let peer = slots.devices().find(|d| d.pid != radio)?;
        Some((rx, peer.pid, peer.awake))
    }

    fn slots(&self, receiver: u16) -> Option<Radios> {
        let unit = self.arrivals.get(&receiver)?;
        self.receiver_slots.get(&receiver).copied().filter(|s| {
            self.connected.contains(&receiver)
                && !unit.bluetooth
                && unit.pid == receiver
                && s.receiver == receiver
        })
    }

    // connected includes logical radio children. Only an actual competing
    // endpoint, or another receiver reporting this awake model, is evidence
    // of a duplicate. A dormant original dongle is still a USB endpoint.
    pub(super) fn competing_connection(&self, receiver: u16, pid: u16) -> Option<u16> {
        let products = &crate::catalog::PRODUCTS;
        let model = products.get(&pid)?.model;
        let same = |id| products.get(&id).is_some_and(|p| p.model == model);
        self.connected.iter().copied().find(|&id| {
            id != receiver
                && !self.radios.contains_key(&id)
                && (same(id)
                    || self.slots(id).is_some_and(|slots| {
                        slots.known() && slots.devices().any(|d| d.awake && same(d.pid))
                    }))
        })
    }
}

fn radio_for(pid: u16) -> Option<u16> {
    let devices = &crate::catalog::PRODUCTS;
    let model = devices.get(&pid)?.model;
    MICE.iter()
        .chain(KEYBOARDS)
        .map(|r| r.0)
        .find(|id| devices.get(id).is_some_and(|p| p.model == model))
}

const PRODUCTIVITY: &str =
    "Pro Click Mini and Pro Type Ultra can share either device’s original USB receiver.";
const RECLUSA: &str = "Use the keyboard’s original USB receiver to add a compatible mouse.";

impl App {
    pub(in crate::ui) fn pairing_details(&mut self, ui: &mut Ui, p: &crate::catalog::Product) {
        let Some((rx, other, awake)) = self.hardware.paired_peer(p.pid) else {
            match p.model {
                0x02cd => caption(
                    ui,
                    trf!(
                        "Connect a compatible mouse receiver. Choose “{0}”, then “{1}” to add Joro.",
                        tr("Check receiver"),
                        tr("Scan for keyboard")
                    ),
                ),
                0x0277 | 0x009a => caption(ui, tr(PRODUCTIVITY)),
                0x02f4 => caption(ui, tr(RECLUSA)),
                _ => {}
            }
            return;
        };
        let active = awake
            && self.hardware.competing_connection(rx, other).is_none()
            && (rx == other
                || self.hardware.radios.get(&other) == Some(&rx)
                || crate::routes::paired_route(rx, other)
                    .is_some_and(|r| self.hardware.paired_routes.contains(&r.id)));
        let available = active
            && self.pending.is_none()
            && self.scan.is_none()
            && !self.pair.busy()
            && (Screen::dedicated(other).is_none()
                || self.online
                    && (self.pid == other
                        || crate::routes::paired_route(rx, other)
                            .is_some_and(|r| self.pid == r.id)));
        ui.horizontal_wrapped(|ui| {
            paired_device_thumbnail(ui, &mut self.photos, &self.artwork, other);
            let name = radio_name(other);
            if available {
                if link(ui, name) {
                    self.open_product(other);
                }
            } else {
                ui.label(name);
            }
            caption(
                ui,
                tr(if active {
                    "Connected"
                } else if awake {
                    "Awake"
                } else {
                    "Asleep"
                }),
            );
        });
    }
}

pub(super) fn conflict(ui: &mut Ui, other: u16) {
    caption(
        ui,
        trf!(
            "Another connection for this model was found. To use this receiver, disconnect {0} and rescan USB.",
            notice(crate::catalog::PRODUCTS[&other].connection_id())
        ),
    );
}

impl App {
    fn receiver_children(&self, receiver: u16) -> Result<Vec<(u16, Child)>, &'static str> {
        if !self.hardware.connected.contains(&receiver) {
            return Err(tr("Receiver offline"));
        }
        let slots = self
            .hardware
            .slots(receiver)
            .ok_or_else(|| tr("Could not read paired devices. Check the receiver again."))?;
        if !slots.known() {
            return Err(tr(
                "The receiver reported an unknown pairing. Changes are disabled.",
            ));
        }
        let mut children = Vec::new();
        for device in slots.devices() {
            let pid = device.pid;
            if pid == receiver {
                continue;
            }
            let routed = self.hardware.radios.get(&pid) == Some(&receiver)
                || crate::routes::paired_route(receiver, pid)
                    .is_some_and(|r| self.hardware.paired_routes.contains(&r.id));
            let status = if !device.awake {
                Child::Asleep
            } else if let Some(other) = self.hardware.competing_connection(receiver, pid) {
                Child::Conflict(other)
            } else if routed {
                Child::Routed
            } else {
                Child::Unavailable
            };
            children.push((pid, status));
        }
        if children.is_empty() {
            return Err(tr("No paired devices."));
        }
        Ok(children)
    }

    pub(in crate::ui) fn receiver_summary(&mut self, ui: &mut Ui, receiver: u16) {
        if !self.hardware.connected.contains(&receiver) {
            return;
        }
        match self.receiver_children(receiver) {
            Err(message) => {
                ui.label(message);
            }
            Ok(children) => {
                for (pid, status) in children {
                    let name = format!("Razer {}", radio_name(pid));
                    ui.horizontal_wrapped(|ui| {
                        paired_device_thumbnail(ui, &mut self.photos, &self.artwork, pid);
                        ui.label(&name);
                        caption(
                            ui,
                            match status {
                                Child::Routed => tr("Connected"),
                                Child::Asleep => tr("Asleep"),
                                _ => tr("Awake"),
                            },
                        );
                    });
                    match status {
                        Child::Asleep => caption(ui, tr("Wake the paired device and refresh.")),
                        Child::Conflict(other) => conflict(ui, other),
                        Child::Unavailable => caption(ui, tr("Check the receiver again.")),
                        Child::Routed => {}
                    }
                }
            }
        }
    }

    pub(in crate::ui) fn dock_pairing_page(&mut self, ui: &mut Ui, p: &crate::catalog::Product) {
        self.dock_wireless_card(ui, p.pid);
    }

    pub(in crate::ui) fn dock_wireless_card(&mut self, ui: &mut Ui, receiver: u16) {
        let width = ui.available_width();
        // Leave more of the viewport for the controls, even at high UI scale.
        let (photo, _) = ui.allocate_exact_size(vec2(width, 180.), Sense::hover());
        let center = photo.center();
        for y in 1..8 {
            for x in 1..(width / 22.) as usize {
                let dot = photo.min + vec2(x as f32 * 22., y as f32 * 22.);
                let opacity = (1. - ((dot.x - center.x) / (width / 2.).max(1.)).powi(2)).max(0.);
                ui.painter().circle_filled(
                    dot,
                    0.95,
                    Color32::from_gray(37 + (opacity * 24.) as u8),
                );
            }
        }
        let bounds = Rect::from_center_size(center, vec2(140., 160.));
        if !self.photos.draw(ui, receiver, bounds) {
            self.artwork.draw(ui, "dock", bounds);
        }

        let connected = self.hardware.connected.contains(&receiver);
        let devices = self.receiver_children(receiver);
        let refreshing = self.scan.is_some();
        let enabled = self.pending.is_none() && !self.pair.busy() && !refreshing;
        let card_width = width.min(780.);
        let mut refresh = false;
        let arrival = self.hardware.arrivals.get(&receiver).copied();
        let mut inspect = None;
        let mut utility = false;
        let mut settings = false;
        let mut open = None;

        ui.vertical_centered(|ui| {
            ui.allocate_ui_with_layout(vec2(card_width, 0.), Layout::top_down(Align::Min), |ui| {
                ui.set_width(card_width);
                compact_card(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        let (icon, _) = ui.allocate_exact_size(Vec2::splat(26.), Sense::hover());
                        self.artwork.symbol(ui, "pair", icon.center(), 26.);
                        ui.label(RichText::new(uppercase("HyperPolling Wireless")).size(15.).color(GREEN));
                        let status = if refreshing {
                            tr("Checking the receiver…")
                        } else if self.hardware.inventory_failed() {
                            tr("Unavailable")
                        } else if connected {
                            tr("USB connected")
                        } else {
                            tr("Receiver offline")
                        };
                        header_status(ui, status, connected && !refreshing);
                    });
                    ui.add_space(8.);
                    overline(ui, tr("PAIRED DEVICES"));
                    match &devices {
                        Err(message) => {
                            Frame::new()
                                .fill(ui.visuals().faint_bg_color)
                                .corner_radius(5)
                                .inner_margin(12)
                                .show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    ui.label(if self.hardware.inventory_failed() {
                                        tr("Could not read paired devices. Check the receiver again.")
                                    } else if !connected {
                                        tr("Connect the USB receiver directly.")
                                    } else {
                                        *message
                                    });
                                });
                        }
                        Ok(children) => {
                            for &(pid, status) in children {
                                let name = format!("Razer {}", radio_name(pid));
                                let product = crate::catalog::PRODUCTS.get(&pid).filter(|p| p.variant != "Shared");
                                let dedicated = Screen::dedicated(pid).is_some();
                                let active = self.online
                                    && ((self.pid == pid && self.hardware.radios.get(&pid) == Some(&receiver))
                                        || crate::routes::paired_route(receiver, pid)
                                            .is_some_and(|r| self.pid == r.id));
                                // A reported slot alone does not authorize editor access.
                                let editor = product.filter(|_| status == Child::Routed && (!dedicated || active));
                                let polling = editor.filter(|p| dedicated || p.polling_tab().is_some());
                                let charge = if status != Child::Routed {
                                    None
                                } else if self.hardware.radios.get(&pid) == Some(&receiver) {
                                    self.hardware.catalog_charge(pid)
                                } else {
                                    crate::routes::paired_route(receiver, pid)
                                        .filter(|r| self.hardware.paired_routes.contains(&r.id))
                                        .and_then(|r| self.hardware.route_charge(r.id))
                                };

                                ui.push_id((arrival, pid), |ui| {
                                    Frame::new()
                                        .fill(ui.visuals().faint_bg_color)
                                        .corner_radius(5)
                                        .inner_margin(12)
                                        .show(ui, |ui| {
                                            ui.set_width(ui.available_width());
                                            let mut open_device = false;
                                            let mut open_polling = false;
                                            let mut identity = |ui: &mut Ui| {
                                                paired_device_thumbnail(ui, &mut self.photos, &self.artwork, pid);
                                                if editor.is_some() {
                                                    open_device |= link(ui, &name);
                                                } else {
                                                    ui.label(RichText::new(&name).strong());
                                                }
                                                let label = match status {
                                                    Child::Routed => tr("Connected"),
                                                    Child::Asleep => tr("Asleep"),
                                                    Child::Conflict(_) | Child::Unavailable => tr("Unavailable"),
                                                };
                                                header_status(ui, label, status == Child::Routed);
                                                if let Some((level, charging)) = charge {
                                                    // Reserve exactly the shared gauge's label + icon width.
                                                    let width = text_width(ui, &format!("{level}%"), 14.) + 26.;
                                                    let (bounds, response) = ui.allocate_exact_size(vec2(width, 26.), Sense::hover());
                                                    Self::draw_charge(ui, bounds.right_center() - vec2(7., 0.), Some((level, charging)));
                                                    response.on_hover_text(tr(charging.label().unwrap_or("Battery level")));
                                                }
                                            };
                                            let mut actions = |ui: &mut Ui| {
                                                // Right-to-left layout: Unpair is always the rightmost action.
                                                if ui.add_enabled(enabled, Button::new(tr("Unpair…")))
                                                    .on_hover_text(tr("Review paired devices before removing a pairing"))
                                                    .clicked()
                                                {
                                                    inspect = arrival.map(|unit| (unit, pid));
                                                }
                                                if polling.is_some() {
                                                    open_polling |= command(ui, tr("Configure Polling Rate")).clicked();
                                                }
                                            };
                                            let action_width = text_width(ui, tr("Unpair…"), 14.) + 32.
                                                + if polling.is_some() {
                                                    text_width(ui, tr("Configure Polling Rate"), 14.) + 40.
                                                } else { 0. };
                                            let row_width = ui.available_width();
                                            if status == Child::Routed && row_width >= action_width + 300. {
                                                ui.horizontal_top(|ui| {
                                                    ui.vertical(|ui| {
                                                        ui.set_width((row_width - action_width - ui.spacing().item_spacing.x).max(1.));
                                                        ui.horizontal_wrapped(&mut identity);
                                                    });
                                                    ui.with_layout(Layout::right_to_left(Align::Center).with_main_wrap(true), &mut actions);
                                                });
                                            } else {
                                                ui.horizontal_wrapped(&mut identity);
                                                if status == Child::Routed {
                                                    ui.with_layout(Layout::right_to_left(Align::Center).with_main_wrap(true), &mut actions);
                                                }
                                            }
                                            if open_device {
                                                open = editor.map(|p| (p, false));
                                            } else if open_polling {
                                                open = polling.map(|p| (p, true));
                                            }
                                            match status {
                                                Child::Routed => {}
                                                Child::Asleep => caption(ui, tr("Wake the paired device and refresh.")),
                                                Child::Conflict(other) => conflict(ui, other),
                                                Child::Unavailable => caption(ui, tr("Check the receiver again.")),
                                            }
                                        });
                                });
                                ui.add_space(4.);
                            }
                        }
                    }

                    ui.add_space(6.);
                    ui.separator();
                    ui.add_space(6.);
                    // Receiver-wide actions appear once, even on multi-device docks.
                    ui.horizontal_wrapped(|ui| {
                        utility = primary(ui, tr("Open Pairing Utility"), enabled);
                        ui.add_enabled_ui(enabled, |ui| {
                            refresh |= command(ui, tr("Check connection"))
                                .on_hover_text(tr("Check the receiver for paired devices, including sleeping ones. Unpairing requires confirmation."))
                                .clicked();
                        });
                        if receiver == DOCK {
                            settings = command(ui, tr("Connection settings")).clicked();
                        }
                        if refreshing || (self.pair.checking && self.pair.receiver == receiver) {
                            ui.spinner();
                        }
                    });
                });
            });
        });

        if inspect.is_some() || utility {
            if let Some((unit, pid)) = inspect {
                self.pair.review_device(unit, pid);
            } else {
                self.pair.receiver_for(receiver);
            }
            // Opening the utility is an explicit user action: prefill its
            // review with a fresh read instead of requiring another click.
            // The worker still owns inspection and all pairing/write guards.
            if inspect.is_some() || connected {
                self.discover();
                if connected {
                    self.pair.checking = true;
                    self.send(Job::InspectDock(receiver));
                    if self.pending.is_none() {
                        self.pair.checked(Err(self.msg.clone()));
                    }
                }
            }
        } else if refresh {
            // Discovery already reads receiver slots and battery information.
            // Keep connection refresh in place; only pairing review opens a dialog.
            self.discover();
        } else if settings {
            self.go(Screen::General);
        } else if let Some((p, performance)) = open {
            if !performance {
                self.open_product(p.pid);
            } else if Screen::dedicated(p.pid).is_some() {
                self.go(Screen::Performance);
            } else {
                self.open_performance(p);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{catalog::units::Unit, pairing::DOCK_PRO, worker::Inventory};

    fn receiver(id: u16, data: [u8; 7]) -> Inventory {
        let mut link = unsynapsed_engine::simulation::receiver(id, data);
        let slots = Radios::read(&mut link).unwrap();
        Inventory {
            usb: vec![id],
            arrivals: [(id, Unit::new(id, b"receiver", 1))].into(),
            receiver_slots: [(id, slots)].into(),
            ..Default::default()
        }
    }

    // Draw the dashboard's model-keyed image first, then check that the
    // paired-device UI actually paints that same texture (not a family icon).
    fn model_texture(app: &mut App, ctx: &Context, pid: u16) -> eframe::egui::TextureId {
        let model = crate::catalog::PRODUCTS[&pid].model;
        let frame = crate::ui::offscreen_frame(ctx, RawInput::default(), |ui| {
            let (bounds, _) = ui.allocate_exact_size(Vec2::splat(36.), Sense::hover());
            assert!(
                app.photos.draw(ui, model, bounds),
                "{pid:04X} -> {model:04X}"
            );
        });
        frame
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                Shape::Mesh(mesh) => Some(mesh.texture_id),
                _ => None,
            })
            .expect("bundled model photo was painted")
    }

    #[test]
    fn a_logical_child_never_becomes_a_second_physical_host() {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        let host = 0x025c;
        let guest = 0x00a6;
        app.hardware.connected = vec![host, guest];
        app.hardware.radios.insert(guest, host);
        for selected in [0, host, guest] {
            app.pair.open_for_connected(&app.hardware, selected);
            assert_eq!(app.pair.receiver, host);
        }
        app.hardware.connected.push(DOCK);
        app.pair.open_for_connected(&app.hardware, 0);
        assert_eq!(app.pair.receiver, 0);
        app.pair.open_for_connected(&app.hardware, guest);
        assert_eq!(app.pair.receiver, host);
    }
    #[test]
    fn wired_pairing_utility_uses_only_compatible_physical_receivers() {
        let mut app = App::workspace(&Context::default());
        // Pro Type Ultra is cabled. A Mouse Dock cannot be its host.
        app.hardware.connected = vec![0x277, DOCK];
        assert_eq!(app.hardware.pairing_receiver(0x277), None);
        app.hardware.connected.push(0x9a);
        assert_eq!(app.hardware.pairing_receiver(0x277), Some(0x9a));
        assert_eq!(app.hardware.pairing_receiver(0x009a), Some(0x9a));
        // Joro may be registered with two different physical receivers.
        // With no live route, use the only known binding or leave it open.
        let other = 0x00a6;
        app.hardware.connected = vec![0x2cd, other, DOCK];
        assert_eq!(app.hardware.pairing_receiver(0x2cd), None);
        for id in [other, DOCK] {
            let data = receiver(id, [2, 1, 0, 0xa6, 0, 2, 0xda]);
            app.hardware.receiver_slots.extend(data.receiver_slots);
            app.hardware.arrivals.extend(data.arrivals);
            assert_eq!(
                app.hardware.pairing_receiver(0x2cd),
                (id == other).then_some(other)
            );
        }
        app.hardware.radios.insert(0x02da, other);
        assert_eq!(app.hardware.pairing_receiver(0x02da), Some(other));
    }

    #[test]
    fn joro_and_productivity_cards_show_only_confirmed_peers_without_scanning() {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        for (rx, radio) in [
            (0xa6_u16, 0x02da_u16),
            (0x9a, 0x27b),
            (0x27b, 0x9a),
            (0x2f5, 0xa6),
        ] {
            let [a, b] = rx.to_be_bytes();
            let [x, y] = radio.to_be_bytes();
            let p = &crate::catalog::PRODUCTS[&radio];
            for awake in [true, false] {
                let mut scan = receiver(rx, [2, u8::from(awake), a, b, 1, x, y]);
                scan.radios.insert(radio, rx);
                app.hardware.refresh(Ok(scan), false);
                let text = labels(&ctx, |ui| app.pairing_details(ui, p));
                assert!(
                    text.contains(radio_name(rx)),
                    "{rx:04X}/{radio:04X}: {text}"
                );
                assert!(
                    text.contains(if awake { "Connected" } else { "Asleep" }),
                    "{text}"
                );
                app.hardware.receiver_slots.clear();
                let text = labels(&ctx, |ui| app.pairing_details(ui, p));
                assert!(!text.contains("Asleep") && !text.contains("Connected"));
                assert!(!app.pair.open && app.pending.is_none() && app.scan.is_none());
            }
        }
    }

    #[test]
    fn paired_device_photos_use_catalog_models_for_every_supported_radio() {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        for &(pid, _) in MICE.iter().chain(KEYBOARDS) {
            let expected = model_texture(&mut app, &ctx, pid);
            let frame = crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
                paired_device_thumbnail(ui, &mut app.photos, &app.artwork, pid);
            });
            assert!(
                frame.shapes.iter().any(|s| matches!(&s.shape,
                    Shape::Mesh(mesh) if mesh.texture_id == expected)),
                "paired radio {pid:04X} fell back instead of painting its model photo"
            );
        }
    }

    #[test]
    fn paired_device_photos_remain_visible_on_shared_receivers_when_asleep() {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        Language::English.activate();
        configure_fonts(&ctx);
        let pid = 0xcd; // Basilisk V3 Pro 35K: radio CD, product art CC.
        let expected = model_texture(&mut app, &ctx, pid);
        for (receiver_id, count) in [
            (DOCK_PRO, 1),
            (DOCK, 2),
            (crate::pairing::HYPERPOLLING, 1),
            (0xcf, 2),
        ] {
            for awake in [true, false] {
                let mut data = [count, u8::from(awake), 0, pid as u8, 0, 0, 0];
                if count == 2 {
                    data[5..7].fill(255); // Empty second slot.
                }
                let mut scan = receiver(receiver_id, data);
                if awake {
                    scan.radios.insert(pid, receiver_id);
                }
                app.hardware.refresh(Ok(scan), false);
                assert_eq!(
                    app.receiver_children(receiver_id),
                    Ok(vec![(
                        pid,
                        if awake { Child::Routed } else { Child::Asleep }
                    )])
                );
                for summary in [false, true] {
                    let frame = crate::ui::offscreen_frame(
                        &ctx,
                        RawInput {
                            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(510., 800.))),
                            ..Default::default()
                        },
                        |ui| {
                            if summary {
                                app.receiver_summary(ui, receiver_id);
                            } else {
                                app.dock_wireless_card(ui, receiver_id);
                            }
                        },
                    );
                    assert!(
                        frame.shapes.iter().any(|s| matches!(&s.shape,
                            Shape::Mesh(mesh) if mesh.texture_id == expected)),
                        "receiver {receiver_id:04X}, awake={awake}, summary={summary}"
                    );
                    assert!(!app.pair.open && app.pending.is_none() && app.scan.is_none());
                }
            }
        }
    }

    fn labels(ctx: &Context, draw: impl FnMut(&mut Ui)) -> String {
        let mut input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(880., 900.))),
            ..Default::default()
        };
        input
            .viewports
            .get_mut(&ViewportId::ROOT)
            .unwrap()
            .native_pixels_per_point = Some(1.5);
        crate::ui::offscreen_frame(ctx, input, draw)
            .shapes
            .into_iter()
            .filter_map(|shape| {
                let Shape::Text(text) = shape.shape else {
                    return None;
                };
                Some(text.galley.text().to_owned())
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn pairing_review_warns_before_confirming_a_new_receiver() {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        let (worker, script) = crate::worker::Worker::scripted();
        app.worker = worker;
        app.pair.receiver_for(DOCK);
        app.pair.pairing = Some(PairStage::Scanning);
        let id = app
            .worker
            .submit(Job::Pair(DOCK, crate::pairing::Kind::Mouse))
            .unwrap();
        assert!(script.next_request().is_some());
        app.pair.found = Some((id, vec![0x00b7]));
        let warning = "Pairing may replace the connection to the previous receiver.";
        for &language in Language::ALL {
            language.activate();
            configure_fonts(&ctx);
            labels(&ctx, |_| app.pair_dialog(&ctx));
            let shown = labels(&ctx, |_| app.pair_dialog(&ctx));
            assert!(shown.contains(tr(warning)), "{language:?}");
            assert!(shown.contains(tr("Pair device")), "{language:?}");
            assert_eq!(tr(warning) == warning, language == Language::English);
            assert!(script.next_request().is_none());
        }
        Language::English.activate();
    }

    #[test]
    fn empty_dock_points_to_discovery_only_after_an_explicit_check() {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        let empty = receiver(DOCK_PRO, [2, 0, 255, 255, 0, 255, 255]);
        let slots = empty.receiver_slots[&DOCK_PRO];
        app.hardware.refresh(Ok(empty), false);
        app.pair.receiver_for(DOCK_PRO);
        let render = |app: &mut App| labels(&ctx, |_| app.pair_dialog(&ctx));
        render(&mut app);
        assert!(!render(&mut app).contains("Scan for mouse"));
        app.pair.checking = true;
        app.pair.inspected(&mut app.hardware, Ok(slots));
        let prompt = "Charging alone doesn’t pair the mouse. Choose “{0}”, then press a mouse button near the dock.";
        for &language in Language::ALL {
            language.activate();
            configure_fonts(&ctx);
            let rows = render(&mut app);
            let scan = tr("Scan for mouse");
            assert!(rows.contains(tr("No paired devices.")));
            assert!(rows.lines().any(|s| s == scan));
            assert!(
                rows.contains(&tr(prompt).replace("{0}", scan)),
                "{language:?}"
            );
            assert_eq!(tr(prompt) == prompt, language == Language::English);
            assert!(!rows.contains(tr("Pair device")) && !rows.contains(tr("Unpair…")));
            assert!(app.pair.pairing.is_none() && app.pending.is_none() && app.scan.is_none());
        }
        Language::English.activate();
        app.pair.checking = true;
        app.pair
            .inspected(&mut app.hardware, Err("Timed out".into()));
        let failed = render(&mut app);
        assert!(!failed.contains("Scan for mouse") && !failed.contains("No paired devices."));
        assert!(failed.contains("Copy device report"));
        for (pid, expected) in [(0xa8, "Asleep"), (0x42, "unknown pairing")] {
            let occupied = receiver(DOCK_PRO, [2, 0, 0, pid, 0, 255, 255]);
            app.pair.checked(Ok(occupied.receiver_slots[&DOCK_PRO]));
            let rows = render(&mut app);
            assert!(rows.contains(expected));
            assert!(!rows.contains("Scan for mouse") && !rows.contains("No paired devices."));
            assert_eq!(rows.contains("Unpair…"), pid == 0xa8);
            assert_eq!(rows.contains("Copy device report"), pid == 0x42);
        }

        app.pair.receiver_for(DOCK);
        let both = receiver(DOCK, [2, 0, 255, 255, 0, 255, 255]);
        app.pair.checked(Ok(both.receiver_slots[&DOCK]));
        let rows = render(&mut app);
        assert!(rows.contains("Scan for mouse") && rows.contains("Scan for keyboard"));
        assert!(rows.contains("Scan for the device you want to add."));
        app.pair.radios = None;
        app.pair.pairing = Some(PairStage::Scanning);
        assert!(render(&mut app).contains("Press a button to make it discoverable"));
        app.pair.pairing = Some(PairStage::Confirmed);
        let rows = render(&mut app);
        assert!(rows.contains("Checking the receiver…") && !rows.contains("discoverable"));
        assert!(rows.contains("Stopping the check cannot undo a pairing already sent."));
        app.pair.finished(Ok(0xe8));
        assert!(!render(&mut app).contains("Copy device report"));
        app.pair.unpaired(Err("Timed out".into()));
        assert!(render(&mut app).contains("Copy device report"));
        app.pair.unpaired(Ok(both.receiver_slots[&DOCK]));
        assert!(!render(&mut app).contains("Copy device report"));
    }

    #[test]
    fn overview_separates_compatible_receivers_from_the_live_usb_connection() {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        let overview = |app: &mut App, pid| {
            app.open_product(pid);
            let tabs = crate::catalog::PRODUCTS[&pid].tabs();
            app.open_section(tabs.iter().position(|s| *s == "Overview").unwrap());
            labels(&ctx, |ui| app.product_page(ui))
        };
        let empty = receiver(DOCK_PRO, [1, 0, 255, 255, 0, 0, 0]);
        app.hardware.refresh(Ok(empty), false);
        for &language in Language::ALL {
            language.activate();
            configure_fonts(&ctx);
            let rows = overview(&mut app, 0xa7);
            let models = rows
                .lines()
                .find(|s| s.contains("Mouse Dock Pro (00A4)"))
                .unwrap();
            assert!(models.contains("Mouse Dock V2 Pro") && models.contains("HyperFlux"));
            assert!(!models.contains("HyperPolling Wireless Dongle"));
            assert_eq!(
                models.contains("Compatible receivers"),
                language == Language::English
            );
            if language == Language::German {
                assert!(models.contains("Kompatible Empfänger"));
            }
        }
        Language::English.activate();
        configure_fonts(&ctx);
        assert!(overview(&mut app, 0xa9).contains("Mouse Dock Pro (00A4)"));
        assert!(!app.hardware.connected.contains(&0xa8) && app.hardware.radios.is_empty());
        for (master, child, data) in [
            (DOCK_PRO, 0x00a8, [1, 1, 0, 0xa8, 0, 0, 0]),
            (DOCK, 0x0290, [2, 1, 2, 0x90, 0, 255, 255]),
            (
                crate::pairing::HYPERPOLLING,
                0xb005,
                [1, 1, 0xb0, 5, 0, 0, 0],
            ),
            (
                crate::pairing::HYPERPOLLING,
                0x2d5,
                [1, 1, 2, 0xd5, 0, 0, 0],
            ),
        ] {
            let mut scan = receiver(master, data);
            scan.radios.insert(child, master);
            app.hardware.refresh(Ok(scan), false);
            let rows = overview(&mut app, child);
            let name = crate::catalog::PRODUCTS[&master].name;
            assert!(rows.lines().any(|s| s.contains(name)
                && s.contains(&format!("USB 1532:{master:04X}"))
                && s.contains(&format!("Radio {child:04X}"))));
            assert!(!rows.contains(&format!("USB 1532:{child:04X}")));
        }
        app.hardware.refresh(
            Ok(Inventory {
                usb: vec![0xa8],
                ..Default::default()
            }),
            false,
        );
        assert!(overview(&mut app, 0xa8).contains("USB 1532:00A8"));
        assert!(app.pending.is_none() && app.scan.is_none());
    }

    #[test]
    fn original_dock_keeps_observed_naga_separate_from_control_access() {
        let mut app = App::workspace(&Context::default());
        let awake = receiver(DOCK_PRO, [1, 1, 0, 0xa8, 0, 0, 0]);
        for id in [0xa7, 0xa8, 0xa9] {
            let mut scan = awake.clone();
            scan.usb.push(id);
            app.hardware.refresh(Ok(scan), false);
            assert_eq!(
                app.receiver_children(DOCK_PRO),
                Ok(vec![(0xa8, Child::Conflict(id))])
            );
            assert!(app.hardware.radios.is_empty() && app.pair.radios.is_none());
        }
        let mut scan = awake.clone();
        scan.radios.insert(0xa8, DOCK_PRO);
        app.hardware.refresh(Ok(scan), false);
        assert_eq!(
            app.receiver_children(DOCK_PRO),
            Ok(vec![(0xa8, Child::Routed)])
        );
        app.open_product(0xa8);
        let target = crate::catalog::buttons::Target {
            pid: 0xa8,
            id: 4,
            shift: true,
        };
        app.receive_catalog_button(target, Err("Incorrect layer echo".into()), false, None);
        assert_eq!(app.hardware.message, "Incorrect layer echo");
        app.catalog_memory_received(0xa8, Err("Incorrect layer echo".into()));
        app.open_product(DOCK_PRO);
        assert!(app.product.opened(DOCK_PRO));
        assert_eq!(app.hardware.arrival(0xa8), Some(awake.arrivals[&DOCK_PRO]));
        assert_eq!(
            app.receiver_children(DOCK_PRO),
            Ok(vec![(0xa8, Child::Routed)])
        );
        let asleep = receiver(DOCK_PRO, [1, 0, 0, 0xa8, 0, 0, 0]);
        app.hardware.refresh(Ok(asleep), false);
        assert_eq!(
            app.receiver_children(DOCK_PRO),
            Ok(vec![(0xa8, Child::Asleep)])
        );
        let empty = receiver(DOCK_PRO, [1, 0, 255, 255, 0, 0, 0]);
        app.hardware.refresh(Ok(empty), false);
        assert_eq!(
            app.receiver_children(DOCK_PRO),
            Err(tr("No paired devices."))
        );
        let mut unread = awake;
        unread.receiver_slots.clear();
        app.hardware.refresh(Ok(unread), false);
        assert_eq!(
            app.receiver_children(DOCK_PRO),
            Err(tr(
                "Could not read paired devices. Check the receiver again."
            ))
        );
        app.hardware.refresh(Err("Unplugged".into()), false);
        assert_eq!(app.receiver_children(DOCK_PRO), Err(tr("Receiver offline")));
    }

    #[test]
    fn duplicate_awake_receivers_and_stale_review_never_turn_into_editor_links() {
        let mut app = App::workspace(&Context::default());
        let mut scan = receiver(DOCK_PRO, [1, 1, 0, 0xa8, 0, 0, 0]);
        let second = receiver(DOCK, [2, 1, 0, 0xa8, 0, 255, 255]);
        scan.usb.push(DOCK);
        scan.arrivals.extend(second.arrivals);
        scan.receiver_slots.extend(second.receiver_slots);
        app.hardware.refresh(Ok(scan.clone()), false);
        for (id, other) in [(DOCK, DOCK_PRO), (DOCK_PRO, DOCK)] {
            assert_eq!(
                app.receiver_children(id),
                Ok(vec![(0xa8, Child::Conflict(other))])
            );
        }
        app.pair.receiver_for(DOCK_PRO);
        app.pair.checking = true;
        let slots = scan.receiver_slots[&DOCK_PRO];
        app.pair.inspected(&mut app.hardware, Ok(slots));
        app.pair.remove = Some(0xa8);
        app.pair.retain_review(&app.hardware, Some(&scan));
        assert_eq!(app.pair.radios, Some(slots));
        scan.arrivals
            .insert(DOCK_PRO, Unit::new(DOCK_PRO, b"receiver", 2));
        app.pair.retain_review(&app.hardware, Some(&scan));
        assert!(app.pair.radios.is_none() && app.pair.remove.is_none());
        app.pair.inspected(&mut app.hardware, Ok(slots));
        assert!(app.pair.radios.is_none());
    }

    #[test]
    fn device_review_highlights_only_the_same_child_after_a_fresh_inspection() {
        let mut app = App::workspace(&Context::default());
        let scan = receiver(DOCK, [2, 1, 0, DONGLE as u8, 1, 2, 0xd5]);
        let unit = scan.arrivals[&DOCK];
        let slots = scan.receiver_slots[&DOCK];
        app.hardware.refresh(Ok(scan), false);
        app.pair.review_device(unit, 0x02d5);
        assert!(app.pair.radios.is_none());
        app.pair.checking = true;
        app.pair.inspected(&mut app.hardware, Ok(slots));
        assert_eq!(app.pair.highlight, Some((unit, 0x02d5)));
        assert!(app.pair.remove.is_none() && !app.pair.removing);
        let mouse_only = receiver(DOCK, [2, 1, 0, DONGLE as u8, 0, 255, 255]);
        app.pair.checking = true;
        app.pair
            .inspected(&mut app.hardware, Ok(mouse_only.receiver_slots[&DOCK]));
        assert!(app.pair.highlight.is_none() && app.pair.remove.is_none());

        app.pair.review_device(unit, DONGLE);
        app.pair.checking = true;
        app.hardware
            .arrivals
            .insert(DOCK, Unit::new(DOCK, b"receiver", 2));
        app.pair.inspected(&mut app.hardware, Ok(slots));
        assert!(app.pair.highlight.is_none() && app.pair.radios.is_none());
        assert!(app.pair.remove.is_none() && !app.pair.removing);
    }

    #[test]
    fn sleeping_second_receiver_does_not_mask_a_live_route_or_enable_a_new_one() {
        let mut app = App::workspace(&Context::default());
        let mut scan = receiver(crate::pairing::HYPERPOLLING, [1, 1, 0, 0xab, 0, 0, 0]);
        let mat = receiver(0xcf, [2, 0, 0, 0xab, 1, 2, 0x90]);
        scan.usb.push(0xcf);
        scan.arrivals.extend(mat.arrivals);
        scan.receiver_slots.extend(mat.receiver_slots);
        scan.radios.insert(0xab, crate::pairing::HYPERPOLLING);
        app.hardware.refresh(Ok(scan), false);
        assert_eq!(
            app.receiver_children(crate::pairing::HYPERPOLLING),
            Ok(vec![(0xab, Child::Routed)])
        );
        // A reported awake device without a verified route still gets no link.
        assert_eq!(
            app.receiver_children(0xcf),
            Ok(vec![(0xab, Child::Asleep), (0x290, Child::Unavailable)])
        );
        app.pair.receiver_for(0xcf);
        app.pair.checking = true;
        app.pair
            .inspected(&mut app.hardware, Err("Timed out".into()));
        assert!(app.receiver_children(0xcf).is_err());
        assert!(app.pair.radios.is_none());
        assert_eq!(app.hardware.radios.len(), 1);
    }

    #[test]
    fn ambiguous_dock_card_names_the_other_connection_without_exposing_controls() {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        let mut scan = receiver(DOCK_PRO, [1, 1, 0, 0xa8, 0, 0, 0]);
        scan.usb.push(0xa8);
        app.hardware.refresh(Ok(scan), false);
        for &language in Language::ALL {
            language.activate();
            configure_fonts(&ctx);
            let frame = crate::ui::offscreen_frame(
                &ctx,
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(320., 840.))),
                    ..Default::default()
                },
                |ui| {
                    app.dock_wireless_card(ui, DOCK_PRO);
                    assert!(
                        ui.min_rect().right() <= 321.,
                        "{language:?} · {:?}",
                        ui.min_rect()
                    );
                },
            );
            let shown = |name: &str| {
                frame
                    .shapes
                    .iter()
                    .any(|s| matches!(&s.shape, Shape::Text(t) if t.galley.text().contains(name)))
            };
            assert!(shown("Naga V2 Pro") && shown("1532:00A8"), "{language:?}");
            assert!(!shown(tr("Configure Polling Rate")) && !shown(tr("Unpair…")));
            assert!(!app.pair.open && app.pending.is_none() && app.scan.is_none());
        }
        Language::English.activate();
    }

    #[test]
    fn dock_card_uses_verified_charge_and_one_receiver_refresh() {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        Language::English.activate();
        configure_fonts(&ctx);
        let pid = 0xa8;
        let mut scan = receiver(DOCK_PRO, [1, 1, 0, 0xa8, 0, 0, 0]);
        scan.radios.insert(pid, DOCK_PRO);
        scan.battery
            .insert(pid, (73, crate::catalog::Charge::Known(false)));
        app.hardware.refresh(Ok(scan), false);
        for (awake, expected) in [(true, tr("Connected")), (false, tr("Asleep"))] {
            if !awake {
                let mut asleep = receiver(DOCK_PRO, [1, 0, 0, 0xa8, 0, 0, 0]);
                // Even a stale battery sample must not be attributed to an asleep slot.
                asleep
                    .battery
                    .insert(pid, (73, crate::catalog::Charge::Known(false)));
                app.hardware.refresh(Ok(asleep), false);
            }
            for width in [510., 980.] {
                let frame = crate::ui::offscreen_frame(
                    &ctx,
                    RawInput {
                        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 800.))),
                        ..Default::default()
                    },
                    |ui| app.dock_wireless_card(ui, DOCK_PRO),
                );
                let count = |name: &str| {
                    frame
                        .shapes
                        .iter()
                        .filter(|s| matches!(&s.shape, Shape::Text(t) if t.galley.text() == name))
                        .count()
                };
                assert!(count(expected) > 0);
                assert_eq!(count(tr("Check connection")), 1);
                assert_eq!(count(tr("Open Pairing Utility")), 1);
                assert_eq!(count("73%") > 0, awake);
                assert_eq!(count(tr("Unpair…")) > 0, awake);
                let position = |label: &str| {
                    frame.shapes.iter().find_map(|s| match &s.shape {
                        Shape::Text(t) if t.galley.text() == label => Some(t.pos.x),
                        _ => None,
                    })
                };
                if awake
                    && width >= 980.
                    && let (Some(polling), Some(unpair)) = (
                        position(tr("Configure Polling Rate")),
                        position(tr("Unpair…")),
                    )
                {
                    assert!(unpair > polling);
                }
                assert!(!app.pair.open && app.pending.is_none() && app.scan.is_none());
            }
        }
    }

    #[test]
    fn shared_receiver_tracks_both_categories_without_crossing_docks() {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        let older = DOCK_PRO;
        let mut scan = receiver(DOCK, [2, 1, 0, DONGLE as u8, 1, 2, 0xd5]);
        let other = receiver(older, [1, 1, 0, 0xab, 0, 0, 0]);
        scan.usb.push(older);
        scan.arrivals.extend(other.arrivals);
        scan.receiver_slots.extend(other.receiver_slots);
        scan.radios = [(0x02d5, DOCK), (0x00ab, older)].into();
        scan.paired_routes.insert(DOCK);
        app.hardware.refresh(Ok(scan), false);
        assert_eq!(
            app.receiver_children(DOCK),
            Ok(vec![(DONGLE, Child::Routed), (0x02d5, Child::Routed)])
        );
        assert_eq!(
            app.receiver_children(older),
            Ok(vec![(0x00ab, Child::Routed)])
        );
        for &language in Language::ALL {
            language.activate();
            configure_fonts(&ctx);
            for width in [320., 510., 980.] {
                let _ = crate::ui::offscreen_frame(
                    &ctx,
                    RawInput {
                        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 800.))),
                        ..Default::default()
                    },
                    |ui| {
                        app.dock_wireless_card(ui, DOCK);
                        assert!(
                            ui.min_rect().right() <= width + 1.,
                            "{language:?} at {width} · {:?}",
                            ui.min_rect()
                        );
                    },
                );
                assert!(!app.pair.open && app.pending.is_none() && app.scan.is_none());
            }
        }
        Language::English.activate();
        app.hardware.connected = vec![older];
        assert_eq!(app.receiver_children(DOCK), Err(tr("Receiver offline")));
        app.hardware.radios.insert(0x02d5, older);
        assert_eq!(
            app.receiver_children(older),
            Ok(vec![(0x00ab, Child::Routed)])
        );
    }
}
