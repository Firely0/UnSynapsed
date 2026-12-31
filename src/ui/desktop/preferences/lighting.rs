//! Settings is a device overview, not another hardware editor. Maintain
//! the global and physical-connection opt-out using the existing operations.
//! Model IDs are only for artwork; scoped arrivals authorize live actions.
use super::*;
use crate::catalog::{Product, units::Unit};
use crate::studio::Output;
use crate::ui::units::{Destination, DeviceLightingRequest, LightingPreference};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Row {
    pid: u16,
    workspace: Option<Unit>,
    number: Option<usize>,
    local: bool,
}

// Use catalog families for presentation only. Never identify or collapse a
// physical device by its section, name or model.
fn supports_lighting(p: &Product) -> bool {
    // A few screens and streaming effects have their own editors and
    // never advertise a conventional brightness or effect control.
    use crate::catalog::{emote, scenes, switchblade};
    p.variant != "Shared"
        && (p.dedicated()
            || p.controls.iter().any(|c| c.device_lighting())
            || scenes::candidate(p.pid)
            || scenes::game_candidate(p.pid)
            || p.pid == emote::PID
            || switchblade::supported(p.pid))
}

impl App {
    fn lighting_rows(&self) -> Vec<Row> {
        let current = self.devices.current;
        let mut rows = Vec::new();
        if self.inventory_available() {
            for pid in desktop::device_pids(&self.hardware) {
                rows.push(Row {
                    pid,
                    workspace: current.map(|(unit, _)| unit),
                    number: current.map(|(_, number)| number),
                    local: true,
                });
            }
        }
        // Numbered devices must remain separate, even if their model and
        // connection PID are identical. Never collapse these into one tile.
        for card in &self.devices.cards {
            if current.is_some_and(|(unit, _)| unit == card.unit) {
                continue;
            }
            rows.push(Row {
                pid: card.pid,
                workspace: Some(card.unit),
                number: Some(card.number),
                local: false,
            });
        }
        if current.is_some() {
            rows.extend(self.devices.primary.iter().map(|&pid| Row {
                pid,
                workspace: None,
                number: None,
                local: false,
            }));
        }
        rows.retain(|row| PRODUCTS.get(&row.pid).is_some_and(supports_lighting));
        rows.sort_by_key(|row| desktop::DeviceCategory::of(row.pid));
        rows
    }

    fn lighting_row_connection(&self, row: Row) -> Option<(u16, Unit)> {
        if !row.local || !self.inventory_available() {
            return None;
        }
        let pid = self
            .hardware
            .dock_route(row.pid)
            .map_or(row.pid, |route| route.pid);
        let unit = self.hardware.arrival(pid)?;
        // A paired mouse can have a different logical PID. A numbered
        // workspace still owns only its actual receiver's arrival.
        if row.workspace.is_some_and(|expected| expected != unit) {
            return None;
        }
        Some((pid, unit))
    }

    fn lighting_row_policy_unit(&self, row: Row) -> Option<Unit> {
        let unit = if row.local {
            self.lighting_row_connection(row).map(|(_, unit)| unit)
        } else if let Some(unit) = row.workspace {
            self.devices.card(unit, row.pid).map(|_| unit)
        } else {
            self.devices.primary_lighting.get(&row.pid).copied()
        }?;
        (!unit.bluetooth).then_some(unit)
    }

    fn lighting_row_paused(&self, row: Row) -> bool {
        self.hardware.lighting_disabled
            || self
                .lighting_row_policy_unit(row)
                .is_some_and(|unit| self.hardware.lighting_excluded.contains(&unit.folder()))
    }

    fn open_lighting_row(&mut self, row: Row) {
        if !row.local {
            let dest = row
                .workspace
                .map_or(Destination::Primary(Some(row.pid)), |unit| {
                    Destination::Device(unit, row.pid)
                });
            self.change_device(dest);
            return;
        }
        let Some((pid, _)) = self.lighting_row_connection(row) else {
            return;
        };
        let Some(p) = PRODUCTS.get(&row.pid) else {
            return;
        };
        self.open_product(row.pid);
        if p.dedicated() {
            // Do not redirect the currently open dedicated editor to an
            // unrelated mouse or receiver after clicking a picture.
            if route(self.pid).pid == pid {
                if self.page == Screen::Customize {
                    self.go(Screen::Lighting);
                } else if self.page == Screen::Pairing && row.pid == DOCK {
                    self.go(Screen::DockLighting);
                }
            }
        } else if self.page == Screen::Product && self.product.opened(row.pid) {
            let tab = p.tabs();
            let index = tab.iter().position(|&name| name == "Lighting").or_else(|| {
                p.controls
                    .iter()
                    .find(|c| c.device_lighting())
                    .and_then(|c| tab.iter().position(|&name| name == c.tab_for(row.pid)))
            });
            if let Some(index) = index {
                self.open_section(index);
            }
        }
    }

    fn lighting_row_playing(&self, row: Row) -> bool {
        if self.lighting_row_paused(row)
            || self.devices.lighting_request == Some((LightingPreference::Management, false))
        {
            return false;
        }
        let Some((pid, _)) = self.lighting_row_connection(row) else {
            return false;
        };
        #[cfg(windows)]
        if crate::catalog::dynamic_lighting::blocked(&self.hardware.owners, pid).is_some()
            || crate::catalog::dynamic_lighting::blocked(&self.hardware.owners, row.pid).is_some()
        {
            return false;
        }
        let target = Output::model(PRODUCTS[&row.pid].model);
        self.scene_on_connection(target, pid)
    }

    fn lighting_row_status(&self, row: Row, playing: bool) -> (&'static str, bool) {
        // An unreachable local arrival or another workspace must not be
        // described as a verified running session.
        if row.local && self.lighting_row_connection(row).is_none() {
            return (tr("Unknown"), false);
        }
        #[cfg(windows)]
        if let Some((pid, _)) = self.lighting_row_connection(row) {
            use crate::catalog::dynamic_lighting::Owner;
            let owners = [
                self.hardware.owners.get(&pid),
                self.hardware.owners.get(&row.pid),
            ];
            if owners.contains(&Some(&Owner::Unverified)) {
                return (tr("Unknown"), false);
            }
            if owners.contains(&Some(&Owner::Windows)) {
                return (tr("Windows Dynamic Lighting"), false);
            }
        }
        if self.lighting_row_paused(row) {
            (tr("Paused"), false)
        } else if playing {
            (tr("Running"), true)
        } else if row.local {
            (tr("Connected"), false)
        } else {
            (tr("Unknown"), false)
        }
    }

    fn lighting_connection_label(&self, row: Row, p: &Product) -> String {
        if row.local {
            if let Some(dock) = self.hardware.dock_route(row.pid) {
                return trf!("via {0}", dock.name);
            }
            if let Some(receiver) = self
                .hardware
                .radios
                .get(&row.pid)
                .and_then(|id| PRODUCTS.get(id))
            {
                return trf!("via {0}", receiver.name);
            }
        }
        if p.family == "Hue" || crate::catalog::room_lights::supported(p.pid) {
            "Wi-Fi".into()
        } else if p.bluetooth {
            "Bluetooth".into()
        } else if p.variant == "Receiver" || p.mouse_receiver() {
            tr("USB receiver").into()
        } else if p.variant == "Main" || p.variant == "Wired" {
            "USB".into()
        } else {
            tr(p.variant).into()
        }
    }

    fn lighting_row_identity(&mut self, ui: &mut Ui, row: Row, p: &Product, playing: bool) {
        ui.horizontal(|ui| {
            let (bounds, _) = ui.allocate_exact_size(Vec2::splat(42.), Sense::hover());
            if !self.photos.draw(ui, p.model, bounds) {
                self.artwork
                    .device_symbol(ui, p.family, bounds.center(), 29.);
            }
            ui.vertical(|ui| {
                let name = row
                    .number
                    .map_or_else(|| p.name.to_owned(), |n| format!("{} ({n})", p.name));
                let details = if row.local {
                    self.hardware.connection_info(p)
                } else {
                    notice(p.connection_id())
                };
                ui.add(Label::new(RichText::new(name).strong()).wrap())
                    .on_hover_text(details);
                let connection = self.lighting_connection_label(row, p);
                let (status, active) = self.lighting_row_status(row, playing);
                ui.horizontal_wrapped(|ui| {
                    caption(ui, format!("{connection} ·"));
                    if active {
                        ui.colored_label(GREEN, status);
                    } else {
                        caption(ui, status);
                    }
                });
            });
        });
    }

    fn lighting_row_actions(&mut self, ui: &mut Ui, row: Row, playing: bool) {
        let ready = self.scene_ready();
        if let Some(unit) = self.lighting_row_policy_unit(row) {
            let mut enabled = !self.hardware.lighting_excluded.contains(&unit.folder());
            if ui
                .add_enabled(
                    ready && !self.hardware.lighting_disabled,
                    Checkbox::new(&mut enabled, tr("Manage device lighting")),
                )
                .changed()
            {
                self.devices.device_lighting_request =
                    Some(DeviceLightingRequest::Change(unit, enabled));
            }
        }
        if ui
            .add_enabled(
                ready && (!row.local || self.lighting_row_connection(row).is_some()),
                Button::new(tr("Open device")),
            )
            .clicked()
        {
            self.open_lighting_row(row);
        }
        if let Some(unit) = self.lighting_row_policy_unit(row) {
            let pid = self
                .lighting_row_connection(row)
                .map_or(row.pid, |(pid, _)| pid);
            if crate::catalog::scenes::reset_candidate(pid)
                && ui
                    .add_enabled(ready, Button::new(tr("Reset Lighting")))
                    .clicked()
            {
                self.devices.device_lighting_request =
                    Some(DeviceLightingRequest::Reset(pid, unit));
            }
        }
        if playing
            && ui
                .add_enabled(self.scene_ready(), Button::new(tr("Stop")))
                .clicked()
            && self.lighting_row_playing(row)
        {
            self.stop_playing_on(Output::model(PRODUCTS[&row.pid].model));
        }
    }

    pub(super) fn lighting_device_settings(&mut self, ui: &mut Ui) {
        compact_card(ui, |ui| {
            let rows = self.lighting_rows();
            ui.horizontal_wrapped(|ui| {
                heading(ui, tr("Devices"));
                caption(ui, rows.len().to_string());
                if ui
                    .add_enabled(
                        self.scan.is_none() && self.pending.is_none() && !self.writes.in_progress(),
                        Button::new(tr("Refresh")),
                    )
                    .clicked()
                {
                    self.discover();
                }
                if command(ui, tr("Chroma Studio")).clicked() {
                    self.go(Screen::GamerRoom);
                }
            });
            caption(
                ui,
                tr("Devices sharing a receiver use the same lighting preference."),
            );
            if self.devices.device_lighting_unsaved {
                ui.horizontal_wrapped(|ui| {
                    caption(ui, tr(LightingPreference::Management.failure()));
                    if ui.button(tr("Retry save")).clicked() {
                        self.devices.device_lighting_request = Some(DeviceLightingRequest::Retry);
                    }
                });
            }
            if self.scan.is_some() {
                ui.horizontal(|ui| {
                    ui.spinner();
                    caption(ui, tr("Checking USB devices…"));
                });
            }
            if rows.is_empty() {
                caption(ui, tr("No lighting targets"));
            }
            let mut category = None;
            for row in rows {
                let p = &PRODUCTS[&row.pid];
                let next = desktop::DeviceCategory::of(p.pid);
                if category != Some(next) {
                    ui.add_space(3.);
                    ui.label(RichText::new(next.label()).strong());
                    category = Some(next);
                }
                let connection = self.lighting_row_connection(row);
                let playing = self.lighting_row_playing(row);
                ui.push_id(
                    (
                        "lighting-device",
                        row.workspace,
                        row.pid,
                        connection,
                        self.lighting_row_policy_unit(row),
                        self.lighting_row_paused(row),
                        self.studio.playback_scope(),
                    ),
                    |ui| {
                        Frame::new()
                            .fill(BG)
                            .corner_radius(5)
                            .inner_margin(8)
                            .show(ui, |ui| {
                                let width = ui.available_width();
                                ui.set_width(width);
                                let action_width = text_width(ui, tr("Open device"), 14.)
                                    + 35.
                                    + if self.lighting_row_policy_unit(row).is_some() {
                                        text_width(ui, tr("Manage device lighting"), 14.) + 35.
                                    } else {
                                        0.
                                    }
                                    + if self.lighting_row_policy_unit(row).is_some()
                                        && crate::catalog::scenes::reset_candidate(
                                            connection.map_or(row.pid, |(pid, _)| pid),
                                        )
                                    {
                                        text_width(ui, tr("Reset Lighting"), 14.) + 35.
                                    } else {
                                        0.
                                    }
                                    + if playing {
                                        text_width(ui, tr("Stop"), 14.) + 35.
                                    } else {
                                        0.
                                    };
                                if width >= action_width + 350. {
                                    ui.horizontal(|ui| {
                                        ui.vertical(|ui| {
                                            ui.set_width(
                                                (width
                                                    - action_width
                                                    - ui.spacing().item_spacing.x)
                                                    .max(1.),
                                            );
                                            self.lighting_row_identity(ui, row, p, playing);
                                        });
                                        ui.with_layout(
                                            Layout::right_to_left(Align::Center)
                                                .with_main_wrap(true),
                                            |ui| self.lighting_row_actions(ui, row, playing),
                                        );
                                    });
                                } else {
                                    self.lighting_row_identity(ui, row, p, playing);
                                    ui.horizontal_wrapped(|ui| {
                                        self.lighting_row_actions(ui, row, playing)
                                    });
                                }
                            });
                    },
                );
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::units::Card;

    #[test]
    fn settings_include_dedicated_lights_and_streaming_outputs_across_the_catalog() {
        use crate::catalog::{emote, scenes, speakers, switchblade};
        for p in PRODUCTS.values().filter(|p| p.variant != "Shared") {
            if p.pid == emote::PID
                || switchblade::supported(p.pid)
                || speakers::v2::lighting(p.pid)
                || scenes::ambient_candidate(p.pid)
                || scenes::game_candidate(p.pid)
                || p.dedicated()
                || p.controls.iter().any(|c| c.device_lighting())
            {
                assert!(supports_lighting(p), "{:04X} {}", p.pid, p.name);
            }
        }
    }

    #[test]
    fn lighting_settings_checkbox_follows_verified_connection_preference() {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        let pid = 0x0f1f;
        let unit = Unit::new(pid, b"accessory", 1);
        app.hardware.connected.push(pid);
        app.hardware.arrivals.insert(pid, unit);
        let row = Row {
            pid,
            workspace: None,
            number: None,
            local: true,
        };
        assert_eq!(app.lighting_row_policy_unit(row), Some(unit));
        app.set_device_lighting(&[unit.folder()].into());
        assert!(app.lighting_row_paused(row));
        assert!(!app.hardware.allows_lighting(pid));
        assert!(!app.lighting_row_playing(row));
        assert_eq!(app.lighting_row_status(row, false), (tr("Paused"), false));
        let other = Unit::new(pid, b"replacement", 2);
        app.hardware.arrivals.insert(pid, other);
        assert!(!app.lighting_row_paused(row));
        assert!(app.hardware.allows_lighting(pid));
    }

    #[test]
    fn lighting_settings_keeps_numbered_devices_distinct() {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        let pid = 0x028d;
        let first = Unit::new(pid, b"first", 1);
        let second = Unit::new(pid, b"second", 2);
        app.devices.cards = [first, second]
            .into_iter()
            .enumerate()
            .map(|(index, unit)| Card {
                unit,
                pid,
                number: index + 1,
                status: String::new(),
                connection: String::new(),
                charge: None,
            })
            .collect();
        let rows = app.lighting_rows();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].workspace, Some(first));
        assert_eq!(rows[1].workspace, Some(second));
        assert!(
            rows.iter()
                .all(|row| app.lighting_row_connection(*row).is_none())
        );
        let frame = offscreen_frame(&ctx, RawInput::default(), |ui| {
            app.lighting_device_settings(ui);
        });
        for n in [1, 2] {
            let expected = format!("{} ({n})", PRODUCTS[&pid].name);
            assert!(frame.shapes.iter().any(|s| matches!(&s.shape,
                Shape::Text(text) if text.galley.text() == expected.as_str())));
        }
        assert!(app.pending.is_none());
        assert!(app.devices.lighting_request.is_none());
    }

    #[test]
    fn lighting_settings_groups_devices_without_losing_arrivals() {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        let ids = [0x0f1f, 0x028d, 0x00a4, WIRED];
        app.hardware.connected = ids.to_vec();
        for pid in ids {
            app.hardware.arrivals.insert(pid, Unit::new(pid, b"usb", 1));
        }
        let rows = app.lighting_rows();
        assert_eq!(rows.len(), ids.len());
        assert_eq!(
            rows.iter().map(|r| r.pid).collect::<Vec<_>>(),
            [WIRED, 0x028d, 0x00a4, 0x0f1f]
        );
        for row in rows {
            assert_eq!(
                app.lighting_row_connection(row),
                Some((row.pid, app.hardware.arrivals[&row.pid]))
            );
            assert_eq!(
                app.lighting_row_status(row, false),
                (tr("Connected"), false)
            );
        }
    }

    #[test]
    fn lighting_settings_status_does_not_claim_a_stale_arrival_is_active() {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        let pid = 0x028d;
        app.hardware.connected = vec![pid];
        app.hardware.arrivals.insert(pid, Unit::new(pid, b"usb", 1));
        let row = app.lighting_rows()[0];
        assert_eq!(
            app.lighting_row_status(row, false),
            (tr("Connected"), false)
        );

        app.hardware.lighting_disabled = true;
        assert_eq!(app.lighting_row_status(row, false), (tr("Paused"), false));
        assert!(!app.lighting_row_playing(row));

        app.hardware.lighting_disabled = false;
        app.hardware.arrivals.remove(&pid);
        assert_eq!(app.lighting_row_status(row, false), (tr("Unknown"), false));
        assert!(!app.lighting_row_playing(row));
        assert!(app.devices.lighting_request.is_none());
        assert!(app.pending.is_none());
    }

    #[test]
    fn lighting_settings_rejects_replaced_numbered_arrival() {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        let pid = 0x028d;
        let unit = Unit::new(pid, b"usb", 1);
        app.devices.current = Some((unit, 1));
        app.hardware.connected = vec![pid];
        app.hardware.arrivals.insert(pid, unit);
        let row = app.lighting_rows()[0];
        assert!(row.local);
        assert_eq!(app.lighting_row_connection(row), Some((pid, unit)));
        app.hardware.arrivals.insert(pid, Unit::new(pid, b"usb", 2));
        assert!(app.lighting_row_connection(row).is_none());
        assert!(!app.lighting_row_playing(row));
        app.open_lighting_row(row);
        assert!(app.pending.is_none());
    }
}
