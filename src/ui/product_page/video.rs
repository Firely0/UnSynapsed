//! An explicit, short-lived preview on the connected camera page only.
use super::*;
#[cfg(any(windows, target_os = "linux"))]
use crate::catalog::{
    camera::{
        self,
        preview::{self, Mode, View},
    },
    units::Unit,
};

/// These are public information pages. Never launch another camera app,
/// check a license or send a device identifier to an external service.
fn companion(pid: u16) -> Option<&'static str> {
    match pid {
        0xe0a => Some("https://camo.com/razer-kiyo-v2-pro"),
        0xe0b | 0xe0c => Some("https://camo.com/razer-kiyo"),
        _ => None,
    }
}
impl App {
    pub(super) fn camera_companion(&mut self, ui: &mut Ui, pid: u16) {
        let Some(url) = companion(pid) else { return };
        ui.collapsing("Camo Studio", |ui| {
            caption(ui,tr("Camo Studio adds optional backgrounds and filters. Stop preview before using the camera there."));
            caption(ui, if pid == 0xe0c {
                tr("Check your Camo license before using Pro effects with Kiyo V2 X.")
            } else {
                tr("Kiyo V2 and Kiyo V2 Pro include a lifetime Camo Pro license. Activate it with Camo.")
            });
            if ui.link(tr("Camo Studio website")).on_hover_text(url).clicked() {
                self.open_website(url.into());
            }
        });
    }
}

#[cfg(any(windows, target_os = "linux"))]
impl App {
    /// These choices use the same numbered USB identities as the dashboard.
    /// Each editor owns its own controls. A picker switch always leaves the
    /// new camera idle until the user explicitly starts a preview there.
    fn camera_sources(&self) -> Vec<(Unit, String)> {
        let mut sources = vec![];
        if !self.inventory_available() {
            return sources;
        }
        let mut add = |pid: u16, unit: Unit, title: String| {
            if unit.pid == pid
                && camera::known(pid)
                && !unit.bluetooth
                && unit != unit.persistent()
                && !sources.iter().any(|(u, _)| *u == unit)
            {
                sources.push((unit, title));
            }
        };
        for card in &self.devices.cards {
            if camera::known(card.pid) {
                add(card.pid, card.unit, card.title());
            }
        }
        let primary = if self.devices.current.is_some() {
            &self.devices.primary
        } else {
            &self.hardware.connected
        };
        for &pid in primary {
            if !camera::known(pid) || self.devices.cards.iter().any(|card| card.pid == pid) {
                continue;
            }
            let arrived = if self.devices.current.is_some() {
                // The desktop resolves primary transport aliases for all
                // product cards before passing them to the numbered editor.
                self.devices.primary_lighting.get(&pid).copied()
            } else {
                self.hardware.arrival(pid)
            };
            if let Some(unit) = arrived {
                add(pid, unit, PRODUCTS[&pid].name.into());
            }
        }
        sources
    }

    fn active_camera(&self, pid: u16) -> Option<Unit> {
        if !self.inventory_available()
            || self.product.preview
            || self.catalog_preview(pid)
            || self.hardware.selected != Some(pid)
            || self.hardware.radios.contains_key(&pid)
            || !self.hardware.connected.contains(&pid)
        {
            return None;
        }
        let unit = self.hardware.arrival(pid)?;
        if let Some((current, _)) = self.devices.current {
            if current != unit || self.devices.card(unit, pid).is_none() {
                return None;
            }
        } else if self.hardware.units.iter().any(|u| u.pid == pid)
            || self.devices.cards.iter().any(|card| card.pid == pid)
        {
            return None;
        }
        (unit.pid == pid && camera::known(pid) && !unit.bluetooth && unit != unit.persistent())
            .then_some(unit)
    }

    pub(super) fn preview_camera(&mut self, ui: &mut Ui, pid: u16) -> bool {
        let sources = self.camera_sources();
        let current = self
            .active_camera(pid)
            .and_then(|id| sources.iter().find(|(u, _)| *u == id));
        self.product.video.bind(current.map(|s| s.0));
        let Some(&(unit, ref title)) = current else {
            return false;
        };
        let mut selected = unit;
        ui.horizontal_wrapped(|ui| {
            ui.label(tr("Preview source"));
            // A changing inventory invalidates an open menu rather than
            // assigning its click to a new camera at the same list index.
            ComboBox::from_id_salt(("camera-source", unit, &sources))
                .selected_text(title)
                .width(294.)
                .show_ui(ui, |ui| {
                    for (camera, name) in &sources {
                        ui.selectable_value(&mut selected, *camera, name);
                    }
                });
        });
        if selected != unit {
            self.product.video = Video::default();
            self.change_device(units::Destination::Camera(selected));
            return true;
        }
        self.product.video.show(ui, unit);
        false
    }
}

#[cfg(any(windows, target_os = "linux"))]
#[derive(Default)]
pub(super) struct Video {
    source: Option<Unit>,
    view: Option<View>,
    surface: Option<TextureHandle>,
    error: Option<String>,
}
#[cfg(any(windows, target_os = "linux"))]
impl Video {
    fn bind(&mut self, unit: Option<Unit>) {
        if self.source != unit {
            *self = Self {
                source: unit,
                ..Self::default()
            };
        }
    }
    fn show(&mut self, ui: &mut Ui, unit: Unit) {
        let mut mode = None;
        let mut modes = vec![];
        if let Some(view) = &self.view {
            ui.ctx().request_repaint_after(Duration::from_millis(32));
            match view.snapshot() {
                Ok((list, active, img)) => {
                    modes = list;
                    mode = active;
                    if let Some(frame) = img {
                        let image = ColorImage::from_rgb(frame.size, &frame.rgb);
                        if let Some(surface) = &mut self.surface {
                            surface.set(image, TextureOptions::LINEAR);
                        } else {
                            self.surface = Some(ui.ctx().load_texture(
                                "Live preview",
                                image,
                                TextureOptions::LINEAR,
                            ));
                        }
                    }
                }
                Err(e) => {
                    *self = Self {
                        source: Some(unit),
                        error: Some(e.to_string()),
                        ..Self::default()
                    };
                }
            }
        }
        ui.horizontal_wrapped(|ui| {
            if let Some(view) = &self.view {
                if command(ui, tr("Stop preview")).clicked() {
                    *self = Self::default();
                    return;
                }
                if let Some(current) = mode {
                    let mut choice = current;
                    ComboBox::from_id_salt("video-format")
                        .selected_text(current.label())
                        .width(294.)
                        .show_ui(ui, |ui| {
                            for &m in &modes {
                                ui.selectable_value(&mut choice, m, m.label());
                            }
                        });
                    if choice != current {
                        self.surface = None;
                        view.select(choice);
                    }
                }
            } else {
                if self.source == Some(unit)
                    && ui
                        .push_id(("start-camera", unit), |ui| {
                            command(ui, tr("Enable Preview"))
                        })
                        .inner
                        .clicked()
                {
                    self.error = None;
                    match preview::start(unit) {
                        Ok(view) => self.view = Some(view),
                        Err(e) => self.error = Some(e.to_string()),
                    }
                }
                if let Some(e) = self.error.as_deref() {
                    caption(ui, notice(e));
                }
            }
        });
        if self.view.is_some() {
            let aspect = mode
                .map(|m: Mode| m.width as f32 / m.height as f32)
                .unwrap_or(16. / 9.);
            let width = ui
                .available_width()
                .min(376. * aspect)
                .min(ui.ctx().content_rect().height() * 0.4 * aspect);
            ui.vertical_centered(|ui| {
                let size = vec2(width, width / aspect);
                if let Some(surface) = &self.surface {
                    ui.image((surface.id(), size));
                } else {
                    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
                    ui.painter().rect_filled(rect, 4., Color32::BLACK);
                    ui.painter().text(
                        rect.center(),
                        Align2::CENTER_CENTER,
                        tr("Starting camera…"),
                        FontId::proportional(15.),
                        Color32::LIGHT_GRAY,
                    );
                }
            });
        }
        ui.add_space(8.);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_v2_cameras_offer_the_public_companion_pages() {
        for pid in [0xe01, 0xe03, 0xe05, 0xe06, 0xe08] {
            assert!(companion(pid).is_none());
        }
        assert_eq!(companion(0xe0a), Some("https://camo.com/razer-kiyo-v2-pro"));
        assert_eq!(companion(0xe0b), Some("https://camo.com/razer-kiyo"));
        assert_eq!(companion(0xe0c), companion(0xe0b));
    }

    #[cfg(any(windows, target_os = "linux"))]
    #[test]
    fn preview_source_lists_only_camera_arrivals_and_never_autostarts() {
        let ctx = Context::default();
        let mut app = Box::new(App::workspace(&ctx));
        let (worker, script) = Worker::scripted();
        app.worker = worker;
        let pid = 0xe0b;
        let left = Unit::new(pid, b"left", 1);
        let right = Unit::new(pid, b"right", 2);
        let solo = Unit::new(0xe05, b"primary", 3);
        let mic = Unit::new(0xe01, b"stargazer", 4);
        for (i, unit) in [left, right].into_iter().enumerate() {
            app.devices.cards.push(units::Card {
                unit,
                pid,
                number: i + 1,
                status: String::new(),
                connection: String::new(),
                charge: None,
            });
        }
        app.hardware.connected = vec![solo.pid, mic.pid];
        app.hardware
            .arrivals
            .extend([(solo.pid, solo), (mic.pid, mic)]);
        app.hardware.selected = Some(solo.pid);
        app.hardware.units = vec![left, right];
        let options = app.camera_sources();
        assert_eq!(
            options.iter().map(|s| s.0).collect::<Vec<_>>(),
            [left, right, solo]
        );
        assert_ne!(options[0].1, options[1].1);
        assert_eq!(app.active_camera(solo.pid), Some(solo));
        app.devices.current = Some((left, 1));
        app.devices.primary = app.hardware.connected.clone();
        app.devices.primary_lighting = app.hardware.arrivals.clone();
        app.hardware.connected = vec![pid];
        app.hardware.selected = Some(pid);
        app.hardware.arrivals.clear();
        app.hardware.arrivals.insert(pid, left);
        app.hardware.units.clear();
        assert_eq!(app.camera_sources(), options);
        assert_eq!(app.active_camera(pid), Some(left));
        crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
            assert!(!app.preview_camera(ui, pid));
            app.camera_companion(ui, pid);
        });
        assert_eq!(app.product.video.source, Some(left));
        assert!(app.product.video.view.is_none());
        app.hardware.arrivals.insert(pid, right);
        crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
            assert!(!app.preview_camera(ui, pid));
        });
        assert_eq!(app.product.video.source, None);
        assert!(app.product.video.view.is_none() && app.product.video.error.is_none());
        assert!(script.next_request().is_none());
    }
}
