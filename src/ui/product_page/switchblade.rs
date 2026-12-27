//! The desktop owns key bindings and per-profile pictures. Selecting a key,
//! opening a profile or importing artwork never claims USB or starts a show.
use super::*;
use crate::{
    catalog::switchblade::{Frame as Raster, KEY, Screens, Target},
    product::Preference,
    ui::file_browser::{Browser, Kind},
};
use std::sync::mpsc;

#[derive(Default)]
pub(super) struct Editor {
    profile: String,
    selected: Target,
    files: Browser,
    pending: Option<mpsc::Receiver<anyhow::Result<Raster>>>,
    previews: [Option<(Raster, TextureHandle)>; 11],
    notice: String,
}

#[derive(Default)]
enum Action {
    #[default]
    None,
    Save(Option<Raster>),
    Send(Screens),
}

fn current(app: &App, p: &Product) -> (String, Screens) {
    let book = app.library.products.get(&p.model);
    let name = book.map_or("Default", |s| &s.selected).to_owned();
    let screens = book
        .and_then(|s| s.preferences.get(&name))
        .and_then(|s| s.get(KEY))
        .and_then(|v| match v {
            Preference::Switchblade(s) => Some(s.as_ref().clone()),
            _ => None,
        })
        .unwrap_or_default();
    (name, screens)
}

impl Editor {
    fn profile(&mut self, profile: &str) {
        if self.profile != profile {
            *self = Self {
                profile: profile.into(),
                ..Self::default()
            };
        }
    }

    fn image(&mut self, ui: &Ui, rect: Rect, screens: &Screens, target: Target) -> bool {
        let cache = &mut self.previews[target.index()];
        let Some(frame) = screens.get(target) else {
            *cache = None;
            return false;
        };
        let (saved, tex) = cache.get_or_insert_with(|| {
            let preview = ColorImage::from_rgb(target.size(), &frame.preview());
            (
                frame.clone(),
                ui.ctx()
                    .load_texture("switchblade", preview, TextureOptions::LINEAR),
            )
        });
        if saved != frame {
            tex.set(
                ColorImage::from_rgb(target.size(), &frame.preview()),
                TextureOptions::LINEAR,
            );
            *saved = frame.clone();
        }
        ui.painter().image(
            tex.id(),
            rect,
            Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)),
            Color32::WHITE,
        );
        true
    }

    /// Five evenly spaced keys per row. Keep key hit regions disjoint even
    /// with the assignment drawer open or a narrow device workspace.
    fn grid(
        &mut self,
        ui: &mut Ui,
        screens: &Screens,
        bindings: Option<&[(String, bool)]>,
    ) -> Option<Target> {
        let gap = 8.;
        let width = ui.available_width();
        let side = ((width - 4. * gap) / 5.).clamp(1., 115.);
        let label = if bindings.is_some() { 26. } else { 0. };
        // Keep the number visible on all ten default captions, even when
        // only the last one would be truncated. Custom bindings stay intact.
        let compact =
            bindings.is_some() && text_width(ui, &trf!("Dynamic key {0}", 10), 13.) > side;
        let (area, _) =
            ui.allocate_exact_size(vec2(width, (side + label) * 2. + gap), Sense::hover());
        let origin = area.left_top() + vec2((width - side * 5. - 4. * gap) / 2., 0.);
        let mut clicked = None;
        for target in Target::keys() {
            let i = target.index() - 1;
            let pos = origin
                + vec2(
                    (i % 5) as f32 * (side + gap),
                    (1 - i / 5) as f32 * (side + label + gap),
                );
            let square = Rect::from_min_size(pos, Vec2::splat(side));
            let rect = Rect::from_min_size(pos, vec2(side, side + label));
            let button = hit(ui, rect, ("switchblade-key", i));
            let mut tip = notice(target.label());
            let mut ink = INK;
            if let Some((binding, assigned)) = bindings.map(|b| &b[i]) {
                if *assigned {
                    ink = GREEN;
                    tip = format!("{tip} · {binding}");
                }
                let galley =
                    if compact && !*assigned && *binding == trf!("Dynamic key {0}", target.index())
                    {
                        let short = input_line(ui, &tip, 13., side, ink);
                        tip = binding.clone();
                        short
                    } else {
                        input_line(ui, binding, 13., side, ink)
                    };
                let start = pos2(
                    square.center().x - galley.size().x / 2.,
                    square.bottom() + 4.,
                );
                ui.painter().galley(start, galley, ink);
            }
            ui.painter().rect_filled(square, 6, Color32::BLACK);
            if !self.image(ui, square.shrink(4.), screens, target) {
                text(
                    ui,
                    square.center(),
                    Align2::CENTER_CENTER,
                    target.index(),
                    (side * 0.32).min(26.),
                    ink,
                );
            }
            let selected = bindings.is_none() && self.selected == target;
            border(
                ui,
                square,
                6,
                if button.hovered() || selected {
                    GREEN
                } else {
                    EDGE
                },
            );
            if button.on_hover_text(tip).clicked() {
                clicked = Some(target);
            }
        }
        clicked
    }

    fn preview(&mut self, ui: &mut Ui, screens: &Screens) {
        let locked = self.files.kind().is_some() || self.pending.is_some();
        ui.add_enabled_ui(!locked, |ui| {
            if let Some(target) = self.grid(ui, screens, None) {
                self.selected = target;
            }
            ui.add_space(6.);
            let width = ui.available_width().min(607.);
            let (rect, button) = ui.allocate_exact_size(vec2(width, width * 0.6), Sense::click());
            if button
                .clone()
                .on_hover_cursor(CursorIcon::PointingHand)
                .on_hover_text(tr("Trackpad LCD"))
                .clicked()
            {
                self.selected = Target::PANEL;
            }
            ui.painter().rect_filled(rect, 6, Color32::BLACK);
            if !self.image(
                ui,
                Rect::from_center_size(rect.center(), rect.size() * 0.976),
                screens,
                Target::PANEL,
            ) {
                text(
                    ui,
                    rect.center(),
                    Align2::CENTER_CENTER,
                    tr("Trackpad LCD"),
                    18.,
                    SOFT,
                );
            }
            border(
                ui,
                rect,
                6,
                if button.hovered() || self.selected == Target::PANEL {
                    GREEN
                } else {
                    EDGE
                },
            );
        });
    }

    fn tools(&mut self, ui: &mut Ui, screens: &Screens, ready: bool, connected: bool) -> Action {
        let target = self.selected;
        let [width, height] = target.size();
        heading(ui, &notice(target.label()));
        caption(
            ui,
            trf!(
                "{0} × {1} pixels  ·  PNG, JPEG or BMP up to 4 MiB",
                width,
                height
            ),
        );
        if let Some(rx) = &self.pending {
            let result = match rx.try_recv() {
                Ok(result) => result,
                Err(mpsc::TryRecvError::Empty) => {
                    caption(ui, tr("Preparing preview…"));
                    return Action::None;
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    Err(anyhow::anyhow!("Image reader stopped."))
                }
            };
            self.pending = None;
            match result {
                Ok(frame) => return Action::Save(Some(frame)),
                Err(e) => self.notice = format!("Could not load this image. {e:#}"),
            }
        }
        let mut action = Action::None;
        let has_image = screens.get(target).is_some();
        ui.horizontal_wrapped(|ui| {
            if command(ui, tr("Choose image…")).clicked() {
                self.files.toggle(Kind::Display, None);
            }
            if self.files.kind().is_some() {
                if command(ui, tr("Cancel")).clicked() {
                    self.files.close();
                }
            } else if has_image && command(ui, tr("Remove image")).clicked() {
                action = Action::Save(None);
            }
        });
        if self.files.kind().is_some() {
            if let Some(path) = self.files.show(ui) {
                let (tx, rx) = mpsc::channel();
                let ctx = ui.ctx().clone();
                self.pending = Some(rx);
                std::thread::spawn(move || {
                    let _ = tx.send(Raster::open(target, &path));
                    ctx.request_repaint();
                });
            }
            return Action::None;
        }
        caption(
            ui,
            tr(
                "Choose an image up to 1,024 pixels per side. Changes stay in this profile until you send them to the device.",
            ),
        );
        ui.add_space(12.);
        heading(ui, tr("Send to device"));
        let count = screens.iter().count();
        if !connected {
            caption(
                ui,
                tr("Connect this device and open its live profile to send images."),
            );
        }
        ui.horizontal_wrapped(|ui| {
            if primary(ui, tr("Show image"), ready && has_image) {
                action = Action::Send(screens.only(target));
            }
            if count > 1
                && ui
                    .add_enabled(ready, Button::new(trf!("Show all ({0})", count)))
                    .clicked()
            {
                action = Action::Send(screens.clone());
            }
            if ui
                .add_enabled(ready, Button::new(tr("Blank this screen")))
                .on_hover_text(tr("Temporarily show black here. Keep the saved image."))
                .clicked()
            {
                action = Action::Send(Screens::blank(target));
            }
        });
        if count > 1 {
            caption(ui, tr("Show all skips screens without a saved image."));
        }
        caption(ui, tr("The trackpad keeps its normal pointer controls."));
        if cfg!(windows) {
            caption(
                ui,
                tr(
                    "The display needs WinUSB on interface 03. Leave the keyboard and pointer drivers unchanged.",
                ),
            );
        }
        if !self.notice.is_empty() {
            ui.add_space(6.);
            ui.label(notice(&self.notice));
        }
        action
    }
}

impl App {
    pub(super) fn dynamic_keys(&mut self, ui: &mut Ui, p: &Product) {
        let (name, screens) = current(self, p);
        let bindings: Vec<_> = p
            .layout()
            .buttons
            .iter()
            .map(|key| {
                let (action, assigned, _) = self.input_details(p, key);
                (action, assigned)
            })
            .collect();
        self.product.switchblade.profile(&name);
        ui.add_space(16.);
        ui.vertical_centered(|ui| {
            ui.set_max_width(720.);
            card(ui, |ui| {
                heading(ui, tr("Switchblade keys"));
                caption(ui, tr("Choose a key to assign an action. Local assignments run while UnSynapsed is open."));
                ui.add_space(10.);
                if let Some(key) = self.product.switchblade.grid(ui, &screens, Some(&bindings)) {
                    self.edit_product_button(key.index() - 1);
                }
                if ui.link(tr("Edit key icons and trackpad image")).clicked()
                    && let Some(page) = p.tabs().iter().position(|tab| *tab == "Display") {
                    self.open_section(page);
                }
            });
        });
    }

    pub(super) fn switchblade_display(&mut self, ui: &mut Ui, p: &Product) {
        if self.hardware.lighting_paused(p.pid) {
            self.lighting_paused(ui);
            return;
        }
        let (name, mut screens) = current(self, p);
        let connected = self.hardware.connected.contains(&p.pid)
            && !self.stopped
            && !self.catalog_preview(p.pid);
        let unit = self.hardware.arrivals.get(&p.pid).copied();
        let ready = connected && unit.is_some() && self.pending.is_none();
        let editor = &mut self.product.switchblade;
        editor.profile(&name);
        let mut action = Action::None;
        ui.add_space(16.);
        let left = (ui.available_width() * 0.53).min(655.);
        ui.horizontal_top(|ui| {
            ui.add_space(20.);
            ui.vertical(|ui| {
                ui.set_width(left);
                card(ui, |ui| editor.preview(ui, &screens));
            });
            ui.vertical(|ui| {
                ui.set_width((ui.available_width() - 20.).max(180.));
                card(ui, |ui| {
                    action = editor.tools(ui, &screens, ready, connected);
                    if connected && unit.is_none() {
                        caption(
                            ui,
                            tr("Refresh to identify the display before sending images."),
                        );
                    }
                    if !self.hardware.message.is_empty() {
                        ui.label(notice(&self.hardware.message));
                    }
                });
            });
        });
        match action {
            Action::None => (),
            Action::Send(images) => {
                let Some(unit) = unit.filter(|_| ready) else {
                    return;
                };
                editor.notice.clear();
                self.hardware.message = "Sending images…".into();
                self.send(Job::Switchblade(unit, Box::new(images)));
            }
            Action::Save(frame) => {
                if let Err(e) = screens.set(editor.selected, frame) {
                    editor.notice = e.to_string();
                    return;
                }
                let mut next = self.library.clone();
                let prefs = next
                    .products
                    .entry(p.model)
                    .or_default()
                    .preferences
                    .entry(name)
                    .or_default();
                if screens.iter().next().is_none() {
                    prefs.remove(KEY);
                } else {
                    prefs.insert(KEY.into(), Preference::Switchblade(Box::new(screens)));
                }
                self.hardware.message.clear();
                if self.update_library(next) {
                    self.product.switchblade.notice = "Saved to this profile.".into();
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switchblade_assignment_and_display_pages_do_not_send_on_open() {
        let ctx = Context::default();
        configure(&ctx);
        let mut app = App::workspace(&ctx);
        for pid in [0x0114, 0x0116] {
            let p = &PRODUCTS[&pid];
            assert_eq!(p.tabs(), ["Customize", "Display", "Overview"]);
            assert!(p.has_hardware() && p.controls.is_empty() && !memory::available(p));
            app.hardware.select(pid);
            app.product.select(p);
            app.page = Screen::Product;
            for (i, input) in p.layout().buttons.iter().enumerate() {
                let kinds = App::assignment_kinds(p, input, inputs::route(p, input));
                assert!(
                    kinds.contains(&ActionKind::MacroRepeat)
                        && kinds.contains(&ActionKind::Shortcut)
                );
                app.edit_product_button(i);
                assert_eq!(app.product.editing, Some(i));
                app.product.editing = None;
            }
            for (index, label) in ["SWITCHBLADE KEYS", "TRACKPAD LCD"].iter().enumerate() {
                app.product.section = index;
                for (width, scale) in [(880., 1.5), (1280., 1.)] {
                    ctx.set_pixels_per_point(scale);
                    let raw = RawInput {
                        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 1100.))),
                        ..Default::default()
                    };
                    let frame = crate::ui::offscreen_frame(&ctx, raw, |ui| app.product_page(ui));
                    assert!(
                        frame.shapes.iter().any(
                            |s| matches!(&s.shape, Shape::Text(t) if t.galley.text() == *label)
                        ),
                        "{pid:04X} missing {label}"
                    );
                    let key = |label: &str| {
                        frame
                            .shapes
                            .iter()
                            .find_map(|item| match &item.shape {
                                Shape::Text(t) if t.galley.text() == label => Some(t.pos),
                                _ => None,
                            })
                            .expect("Each empty dynamic key shows its number")
                    };
                    assert!(key("1").y > key("6").y);
                    assert!(key("10").x > key("6").x);
                    assert!(key("5").y > key("10").y);
                    assert!(app.pending.is_none());
                }
            }
        }
    }

    #[test]
    fn switchblade_profile_change_discards_late_import_and_keeps_images_separate() {
        let mut app = App::workspace(&Context::default());
        let p = &PRODUCTS[&0x0116];
        app.product.select(p);
        let book = app.library.products.entry(p.model).or_default();
        let screens = Screens::blank(Target::PANEL);
        book.preferences
            .entry(book.selected.clone())
            .or_default()
            .insert(
                KEY.into(),
                Preference::Switchblade(Box::new(screens.clone())),
            );
        assert_eq!(current(&app, p).1, screens);
        let (tx, rx) = mpsc::channel();
        app.product.switchblade.pending = Some(rx);
        let book = app.library.products.get_mut(&p.model).unwrap();
        book.entries.insert("Other".into(), Default::default());
        book.selected = "Other".into();
        app.product.profile_selected();
        assert!(
            tx.send(Ok(screens.get(Target::PANEL).unwrap().clone()))
                .is_err()
        );
        assert_eq!(current(&app, p).1, Screens::default());
    }
}
