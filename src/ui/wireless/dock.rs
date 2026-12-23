//! Both generations of Mouse Dock share a connection card. Only show live,
//! unambiguous routes. The pairing utility checks all slots, including sleepers.
use super::*;

fn link(ui: &mut Ui, name: &str) -> bool {
    ui.add(
        Label::new(RichText::new(name).underline())
            .sense(Sense::click())
            .wrap(),
    )
    .clicked()
}

impl App {
    fn dock_children(&self, receiver: u16) -> Vec<u16> {
        if !self.hardware.connected.contains(&receiver) {
            return Vec::new();
        }
        MICE.iter()
            .chain(KEYBOARDS)
            .map(|&(pid, _)| pid)
            .filter(|&pid| {
                supports(receiver, pid)
                    && (self.hardware.radios.get(&pid) == Some(&receiver)
                        || ROUTES.iter().any(|r| {
                            r.pid == receiver
                                && r.paired() == Some(pid)
                                && self.hardware.paired_routes.contains(&r.id)
                        }))
            })
            .collect()
    }

    pub(in crate::ui) fn dock_pairing_page(&mut self, ui: &mut Ui, p: &crate::catalog::Product) {
        self.dock_wireless_card(ui, p.pid);
    }

    pub(in crate::ui) fn dock_wireless_card(&mut self, ui: &mut Ui, receiver: u16) {
        let width = ui.available_width();
        let (photo, _) = ui.allocate_exact_size(vec2(width, 275.), Sense::hover());
        let center = photo.center();
        for y in 1..12 {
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
        let bounds = Rect::from_center_size(center, vec2(190., 220.));
        if !self.photos.draw(ui, receiver, bounds) {
            self.artwork.draw(ui, "dock", bounds);
        }
        let connected = self.hardware.connected.contains(&receiver);
        let devices = self.dock_children(receiver);
        let enabled = self.pending.is_none() && !self.pair.busy();
        let card_width = width.min(620.);
        let mut inspect = false;
        let mut utility = false;
        let mut settings = false;
        let mut open = None;
        ui.vertical_centered(|ui| {
            ui.allocate_ui_with_layout(vec2(card_width, 0.), Layout::top_down(Align::Min), |ui| {
                ui.set_width(card_width);
                card(ui, |ui| {
                    let at = ui.max_rect().right_top() + vec2(-2., 0.);
                    help(ui, at, tr("Check the receiver for paired devices, including sleeping ones. Unpairing requires confirmation."));
                    heading(ui, "HyperPolling Wireless");
                    let mut details = |ui: &mut Ui| {
                        if !connected {
                            ui.label(tr("Receiver offline"));
                        } else if devices.is_empty() {
                            ui.label(tr("No active wireless connection detected."));
                        }
                        for &pid in &devices {
                            let name = format!("Razer {}", radio_name(pid));
                            let product = crate::catalog::PRODUCTS.get(&pid).filter(|p| p.variant != "Shared");
                            // A dedicated editor can be on a different USB route.
                            let dedicated = Screen::dedicated(pid).is_some();
                            let active = self.online && (self.pid == pid || (self.pid == receiver
                                && route(self.pid).paired() == Some(pid)));
                            if let Some(p) = product.filter(|_| !dedicated || active) {
                                ui.push_id(pid, |ui| {
                                    if link(ui, &name) {
                                        open = Some((p, false));
                                    }
                                    if (dedicated || p.polling_tab().is_some()) && link(ui, tr("Configure Polling Rate")) {
                                        open = Some((p, true));
                                    }
                                });
                            } else {
                                ui.label(name);
                            }
                        }
                        if receiver == DOCK {
                            settings = link(ui, tr("Connection settings"));
                        }
                    };
                    let mut actions = |ui: &mut Ui| {
                        ui.add_enabled_ui(enabled, |ui| {
                            inspect |= link(ui, tr("Check connection"));
                            utility = link(ui, tr("Open Pairing Utility"));
                            if !devices.is_empty() {
                                inspect |= command(ui, tr("Unpair…")).on_hover_text(tr("Review paired devices before removing a pairing")).clicked();
                            }
                        });
                    };
                    ui.horizontal_top(|ui| {
                        if ui.available_width() >= 320. {
                            let (icon, _) = ui.allocate_exact_size(Vec2::splat(42.), Sense::hover());
                            self.artwork.symbol(ui, "pair", icon.center(), 40.);
                        }
                        let available = ui.available_width();
                        if available >= 410. {
                            ui.vertical(|ui| {
                                ui.set_width(available - 180.);
                                details(ui);
                            });
                            ui.vertical(&mut actions);
                        } else {
                            ui.vertical(|ui| {
                                details(ui);
                                ui.add_space(6.);
                                actions(ui);
                            });
                        }
                    });
                });
            });
        });
        if inspect || utility {
            self.pair.receiver_for(receiver);
            if inspect {
                self.discover();
                if connected {
                    self.pair.checking = true;
                    self.send(Job::InspectDock(receiver));
                    if self.pending.is_none() {
                        self.pair.checking = false;
                        self.pair.message = self.msg.clone();
                    }
                }
            }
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
    #[test]
    fn shared_receiver_tracks_both_categories_without_crossing_docks() {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        let older = crate::pairing::DOCK_PRO;
        app.hardware.connected = vec![older, DOCK];
        app.hardware.radios = [(0x02d5, DOCK), (0x00ab, older)].into();
        app.hardware.paired_routes.insert(DOCK);
        assert_eq!(app.dock_children(DOCK), [DONGLE, 0x02d5]);
        assert_eq!(app.dock_children(older), [0x00ab]);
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
        assert!(app.dock_children(DOCK).is_empty());
        app.hardware.radios.insert(0x02d5, older);
        assert_eq!(app.dock_children(older), [0x00ab]);
    }
}
