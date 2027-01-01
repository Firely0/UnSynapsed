//! Drag a controller action to a key, or select the action and then the
//! key. The regular assignment rail owns the draft and the final Save.
use super::*;
use crate::{
    game_input::quick::{Keyboard, Quick, can_toggle_input},
    game_keys::{
        depth::Mappings,
        pad::{self, Control, Destination, Port},
    },
};
use std::{collections::BTreeMap, sync::LazyLock};

type Outline = Vec<[f32; 2]>;
static SHAPES: LazyLock<BTreeMap<String, Outline>> = LazyLock::new(|| {
    serde_json::from_slice(include_bytes!("../../../assets/devices/controller.json"))
        .expect("controller contours")
});
const SIZE: Vec2 = vec2(320., 220.);

fn path(control: Control, b: Rect) -> Vec<Pos2> {
    SHAPES[control.code()]
        .iter()
        .map(|&[x, y]| b.min + b.size() * vec2(x, y) / SIZE)
        .collect()
}
fn at(pos: Pos2, b: Rect) -> Option<Control> {
    if !b.contains(pos) {
        return None;
    }
    Control::ALL
        .iter()
        .copied()
        .find(|&control| plates::inside_cap(&path(control, b), pos))
}
fn active(c: Control, f: pad::Frame) -> bool {
    use Control::*;
    match c {
        Lt => f.triggers[0] > 0,
        Rt => f.triggers[1] > 0,
        Lu => f.axes[1] > 0,
        Ld => f.axes[1] < 0,
        Ll => f.axes[0] < 0,
        Lr => f.axes[0] > 0,
        Ru => f.axes[3] > 0,
        Rd => f.axes[3] < 0,
        Rl => f.axes[2] < 0,
        Rr => f.axes[2] > 0,
        _ => f.buttons & u32::from(c.bit()) != 0,
    }
}
fn draw_preview(ui: &Ui, images: &mut photos::Photos, b: Rect, f: pad::Frame) {
    images.draw(ui, 0, b);
    for &c in Control::ALL {
        if active(c, f) {
            let (fill, stroke) = customize::keycap_overlay(true, true);
            regions::paint(ui, path(c, b), fill, stroke);
        }
    }
    for (i, pos) in [vec2(67., 77.), vec2(198., 131.)].into_iter().enumerate() {
        let offset = vec2(f.axes[2 * i] as f32, -(f.axes[2 * i + 1] as f32)) * (24. / 32768.);
        let center = b.min + b.size() * pos / SIZE;
        let end = center + b.size() * offset / SIZE;
        if offset.length_sq() > 0. {
            line(ui, center, end, GREEN);
            ui.painter().circle_filled(end, 4., GREEN);
        }
    }
    for (i, level) in f.triggers.into_iter().enumerate() {
        if level > 0 {
            let start = b.min + b.size() * vec2(if i == 0 { 48. } else { 215. }, 1.) / SIZE;
            let amount = b.width() * 55. / SIZE.x * f32::from(level) / 255.;
            ui.painter()
                .rect_filled(Rect::from_min_size(start, vec2(amount, 3.)), 1, GREEN);
        }
    }
}

#[derive(Default)]
pub(super) struct Palette {
    open: bool,
    pub(super) selected: Option<Control>,
    dragging: bool,
}
#[derive(Default)]
pub(super) struct Drop {
    pub highlight: Option<usize>,
    pub target: Option<(usize, Control)>,
}
impl Palette {
    // Keep the palette in the board's own scroll area. Every key must
    // remain reachable during a drag, including Esc and the left column.
    pub(super) fn layout(
        &mut self,
        ui: &mut Ui,
        p: &Product,
        library: &crate::model::Library,
        images: &mut photos::Photos,
        board: &mut Rect,
    ) {
        if !self.open {
            return;
        }
        let keys = assigned(library.products.get(&p.model));
        let mut close = false;
        let width = (board.width() * 0.27).clamp(190., SIZE.x + 22.);
        let size = SIZE * ((width - 22.) / SIZE.x);
        let rect = Rect::from_min_size(
            board.min + vec2(0., (board.height() - size.y - 98.).max(0.) * 0.5),
            vec2(width, size.y + 98.),
        );
        board.min.x += width + 12.;
        let ctx = ui.ctx().clone();
        let mut ui = ui.new_child(
            UiBuilder::new()
                .id_salt(("controller", p.pid))
                .max_rect(rect)
                .layout(Layout::top_down(Align::Min)),
        );
        Frame::new()
            .fill(PANEL)
            .stroke(Stroke::new(1., EDGE))
            .corner_radius(5)
            .inner_margin(10)
            .show(&mut ui, |ui| {
                ui.set_width(size.x);
                let (head, _) = ui.allocate_exact_size(vec2(size.x, 22.), Sense::hover());
                text(
                    ui,
                    head.left_center(),
                    Align2::LEFT_CENTER,
                    tr("CONTROLLER"),
                    14.,
                    GREEN,
                );
                let x =
                    Rect::from_center_size(head.right_center() - vec2(12., 0.), Vec2::splat(22.));
                let exit = hit(ui, x, "close").on_hover_text(tr("Close controller"));
                text(
                    ui,
                    x.center(),
                    Align2::CENTER_CENTER,
                    "×",
                    21.,
                    if exit.hovered() { GREEN } else { INK },
                );
                close = exit.clicked();
                let (b, r) = ui.allocate_exact_size(size, Sense::click_and_drag());
                images.draw(ui, 0, b);
                let hovered = r.hover_pos().and_then(|p| at(p, b));
                let owned =
                    |c: Control| keys.get(&c).map(|s| format!("{}   ·   {s}", tr(c.label())));
                if let Some(c) = hovered {
                    r.clone()
                        .on_hover_text(owned(c).unwrap_or_else(|| tr(c.label()).into()));
                    if !self.dragging {
                        ctx.set_cursor_icon(CursorIcon::Grab);
                    }
                }
                let primary = primary_pointer(&r);
                if self.dragging && !(primary && (r.dragged() || r.drag_stopped())) {
                    self.dragging = false;
                    self.selected = None;
                }
                if primary && r.drag_started() {
                    self.selected = ctx
                        .input(|i| i.pointer.press_origin())
                        .and_then(|p| at(p, b));
                    self.dragging = self.selected.is_some();
                } else if r.clicked() && (primary || !r.clicked_by(PointerButton::Primary)) {
                    let choice = if primary {
                        edit_position(&r).and_then(|p| at(p, b))
                    } else {
                        hovered
                    };
                    self.selected = choice.filter(|c| Some(*c) != self.selected);
                }
                for &c in Control::ALL {
                    let over = hovered == Some(c) || self.selected == Some(c);
                    let mapped = keys.contains_key(&c);
                    if mapped || over {
                        let (fill, stroke) = customize::keycap_overlay(mapped, over);
                        regions::paint(ui, path(c, b), fill, stroke);
                    }
                }
                let line = self
                    .selected
                    .or(hovered)
                    .map(|c| {
                        owned(c).unwrap_or_else(|| trf!("{0}   ·   Select a key", tr(c.label())))
                    })
                    .unwrap_or_else(|| tr("Drag a control to a key or click both in turn.").into());
                caption(ui, line);
            });
        if close || ctx.input(|i| !i.focused || i.key_pressed(Key::Escape)) {
            *self = Self::default();
        }
    }
}

pub(super) fn available(p: &Product) -> bool {
    p.layout()
        .buttons
        .iter()
        .any(|b| Port::Controller.editable(p, b))
}

pub(super) fn travel_needs_usb(p: &Product) -> bool {
    !crate::game_keys::depth::live(p) && pad::supported(p.model)
}
fn has_cards(p: &Product) -> bool {
    p.pid == p.model
        && !p.bluetooth
        && p.layout()
            .buttons
            .iter()
            .any(|b| Port::Controller.editable(p, b) && !pad::digital(p, b))
}

pub(super) fn card_names(p: &Product) -> Vec<&'static str> {
    if !has_cards(p) {
        return vec![];
    }
    let mut names = vec![];
    if Quick::ALL.iter().any(|q| q.available(p)) {
        names.push("Quick Remapping");
    }
    names.extend(["Gamepad Tester", "Gamepad Input Customization"]);
    names
}

// Layout only. The switch panel still owns its reads, profile and writes.
pub(super) fn inline_switches(p: &Product) -> bool {
    use crate::catalog::onboard::actuation as table;
    has_cards(p)
        && table::behavior::zones(p.pid)
        && !table::behavior::interrupts(p.pid)
        && !crate::game_keys::interrupt::supported(p.pid)
        && !table::gaming::available(p.pid)
        && !table::modtap::available(p.pid)
        && !table::priority_on_customize(p.pid)
}

fn assigned(profile: Option<&Profiles>) -> BTreeMap<Control, String> {
    profile
        .and_then(Mappings::from_set)
        .into_iter()
        .flat_map(|m| &m.0)
        .filter_map(|(id, a)| match a.mapping()?.target {
            Destination::Controller(c) => {
                Some((c, id.trim_start_matches("KEY_").replace('_', " ")))
            }
            _ => None,
        })
        .collect()
}

impl Page {
    pub(in crate::ui) fn shows_controller(&self, pid: u16) -> bool {
        self.pid == Some(pid)
            && self.layer == 0
            && self.editing.is_none()
            && !self.memory.open
            && PRODUCTS
                .get(&pid)
                .and_then(|p| p.tabs().get(self.section).copied())
                == Some("Customize")
    }
}

impl App {
    pub(super) fn controller_drop(&mut self, ui: &mut Ui, p: &Product, b: &boards::Board) -> Drop {
        if !self.product.shows_controller(p.pid) || self.desk.buttons.open(p.pid) {
            self.product.controller = Palette::default();
            return Drop::default();
        }
        let palette = &mut self.product.controller;
        if !palette.open {
            return Drop::default();
        }

        let Some(c) = palette.selected else {
            return Drop::default();
        };
        let (mouse, released, down) = ui.input(|i| {
            let release = primary_release(i);
            (
                release.or_else(|| i.pointer.interact_pos()),
                release.is_some(),
                i.pointer.primary_down(),
            )
        });
        let highlight = mouse
            .filter(|pos| {
                ui.clip_rect().contains(*pos) && ui.ctx().layer_id_at(*pos) == Some(ui.layer_id())
            })
            .and_then(|pos| b.at(pos))
            .filter(|&idx| Port::Controller.editable(p, &p.layout().buttons[idx]));
        if palette.dragging {
            if released {
                palette.dragging = false;
                palette.selected = None;
                return Drop {
                    highlight,
                    target: highlight.map(|idx| (idx, c)),
                };
            }
            if !down {
                *palette = Palette::default();
                return Drop::default();
            }
            ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
            if let Some(pos) = mouse {
                let painter = ui
                    .ctx()
                    .layer_painter(LayerId::new(Order::Tooltip, Id::new("controller drag")));
                let line = painter.layout_no_wrap(
                    tr(c.label()).to_owned(),
                    FontId::proportional(14.),
                    if highlight.is_some() { BLACK } else { INK },
                );
                let tip = Rect::from_min_size(pos + vec2(16., 10.), line.size() + vec2(18., 14.));
                painter.rect_filled(tip, 3, if highlight.is_some() { GREEN } else { PANEL });
                painter.galley(tip.min + vec2(9., 7.), line, INK);
            }
        }
        Drop {
            highlight,
            target: None,
        }
    }

    pub(super) fn assign_control(&mut self, p: &Product, i: usize, control: Control) {
        let key = &p.layout().buttons[i];
        if !Port::Controller.editable(p, key) {
            self.info(format!("Choose a key that supports {}.", control.label()));
            return;
        }
        if let Some((other, _)) = self
            .library
            .products
            .get(&p.model)
            .and_then(Mappings::from_set)
            .into_iter()
            .flat_map(|m| &m.0)
            .find(|(id, a)| {
                **id != key.id
                    && a.mapping()
                        .is_some_and(|m| m.target == Destination::Controller(control))
            })
        {
            self.info(format!(
                "{} is already assigned to {}. Reassign that key first.",
                control.label(),
                other.trim_start_matches("KEY_")
            ));
            return;
        }
        self.product.controller = Palette::default();
        self.catalog_assignment(p, i);
        self.product.initial_read = false;
        self.product.pad = Some(analog::Editor::selected(control, &self.library, p, key));
    }

    pub(super) fn controller_button(&mut self, ui: &mut Ui, p: &Product, mid: Pos2) {
        if !self.product.shows_controller(p.pid) || !available(p) {
            return;
        }
        let b = Rect::from_center_size(mid, vec2(38., 27.));
        let r = hit(ui, b, ("controller", p.pid));
        let on = self.product.controller.open;
        ui.painter().rect_filled(b, 14, PANEL);
        border(ui, b, 14, if on || r.hovered() { GREEN } else { EDGE });
        self.artwork.symbol(ui, "games", mid, 19.);
        if r.on_hover_text(if on {
            tr("Hide controller")
        } else {
            tr("Remap controller actions")
        })
        .clicked()
        {
            self.desk.buttons.close();
            self.product.controller = Palette {
                open: !on,
                ..Default::default()
            };
        }
    }

    pub(super) fn controller_connection_hint(&self, ui: &mut Ui, p: &Product) {
        if self.product.shows_controller(p.pid) && travel_needs_usb(p) {
            caption(
                ui,
                tr("Connect by USB for quick remapping and live controller testing."),
            );
        }
    }

    pub(super) fn inline_controller_switches(&self, p: &Product) -> bool {
        self.product.shows_controller(p.pid) && inline_switches(p)
    }

    pub(super) fn controller_card(&mut self, ui: &mut Ui, p: &Product, name: &str) -> bool {
        if !self.product.shows_controller(p.pid) || !card_names(p).contains(&name) {
            return false;
        }
        let mut edit = None;
        let set = self.library.products.get(&p.model);
        let mut keys = set
            .map(Keyboard::get)
            .unwrap_or_else(|| Keyboard::initial(p.model));
        let was = keys;
        match name {
            "Quick Remapping" => {
                heading(ui, tr("QUICK REMAPPING"));
                let options =
                    Quick::ALL.map(|q| (q, q.available(p), set.is_some_and(|s| q.assigned(s))));
                let action_width =
                    text_width(ui, tr("Bind"), 14.).max(text_width(ui, tr("Unbind"), 14.)) + 22.;
                for (q, _, enabled) in options.into_iter().filter(|(_, ok, _)| *ok) {
                    let (id, label) = match q {
                        Quick::Movement => ("WASD", tr("Left stick")),
                        Quick::Triggers => ("Q / E", tr("Left and right triggers")),
                    };
                    let row_width = ui.available_width();
                    ui.allocate_ui_with_layout(
                        vec2(row_width, 28.),
                        Layout::right_to_left(Align::Center),
                        |ui| {
                            if ui
                                .add_enabled(
                                    self.pending.is_none(),
                                    Button::new(if enabled { tr("Unbind") } else { tr("Bind") })
                                        .min_size(vec2(action_width, 28.)),
                                )
                                .clicked()
                            {
                                edit = Some((q, !enabled));
                            }
                            // The action is reserved first, so translated labels wrap
                            // only within the remaining space, never under the button.
                            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                ui.add_sized(
                                    [54., 22.],
                                    Label::new(RichText::new(id).color(if enabled {
                                        GREEN
                                    } else {
                                        INK
                                    })),
                                );
                                ui.label("→");
                                ui.add(Label::new(label).wrap());
                            });
                        },
                    );
                }
            }
            "Gamepad Input Customization" => {
                heading(ui, tr("GAMEPAD INPUT CUSTOMIZATION"));
                if can_toggle_input(p) {
                    field_switch(ui, &mut keys.passthrough, tr(Keyboard::PASS));
                    caption(
                        ui,
                        if keys.passthrough {
                            tr("Keep typing with the other keys during playback.")
                        } else if crate::game_input::device_scoped() {
                            tr(
                                "Mutes ordinary keys on this device while the selected game has focus.",
                            )
                        } else {
                            tr(
                                "Mutes ordinary keys across keyboards while the selected game has focus. Escape and system shortcuts stay available.",
                            )
                        },
                    );
                    ui.add_space(7.);
                }
                ui.add_enabled_ui(keys.passthrough || !can_toggle_input(p), |ui| {
                    field_switch(ui, &mut keys.override_mapped, tr(Keyboard::OVERRIDE));
                    caption(ui, if crate::game_input::device_scoped() {
                        tr("Suppress keyboard input for mapped controls during playback.")
                    } else {
                        tr("During playback, matching keys on all keyboards are muted while the game has focus.")
                    });
                });
            }
            "Gamepad Tester" => {
                heading(ui, tr("GAMEPAD TESTER"));
                let width = ui.available_width();
                let wide = width >= 435.;
                let content = |ui: &mut Ui| {
                    let (bounds, _) =
                        ui.allocate_exact_size(vec2(width.min(238.), 160.), Sense::hover());
                    let b = photos::fit(bounds, SIZE);
                    let frame = self.pad_observation(p.pid).unwrap_or_default();
                    draw_preview(ui, &mut self.boards, b, frame);
                    ui.vertical(|ui| {
                        ui.set_width(if wide { width - 254. } else { width });
                        self.controller_test(ui, p);
                    });
                };
                if wide {
                    ui.horizontal_top(content);
                } else {
                    ui.vertical(content);
                }
            }
            _ => return false,
        }
        if edit.is_none() && was == keys {
            return true;
        }
        let mut next = self.library.clone();
        let profile = next.products.entry(p.model).or_default();
        if let Some((q, enabled)) = edit
            && let Err(e) = q.set(p, profile, enabled)
        {
            self.info(e.to_string());
            return true;
        }
        if was != keys {
            keys.save(profile);
        }
        if self.update_library(next) {
            self.hardware.message = "Saved to this profile. Enable Local key playback to use controller mappings in a game.".into();
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn controller_drops_and_taps_use_the_released_control_and_key() {
        use crate::ui::test_input;
        let ctx = Context::default();
        let (mut app, _script) = App::scripted(&ctx);
        let p = &PRODUCTS[&719];
        app.product.pid = Some(p.pid);
        app.product.section = p.tabs().iter().position(|&tab| tab == "Customize").unwrap();
        app.product.controller.open = true;
        let keys = ["KEY_A", "KEY_S"].map(|id| {
            p.layout()
                .buttons
                .iter()
                .enumerate()
                .find(|(_, b)| b.id == id)
                .unwrap()
        });
        let draw = |app: &mut App, events| {
            let mut positions = [Pos2::ZERO; 2];
            let mut drop = Drop::default();
            let out = test_input::frame(&ctx, 1000., events, |ui| {
                let (mut bounds, _) = ui.allocate_exact_size(vec2(1000., 380.), Sense::hover());
                app.product
                    .controller
                    .layout(ui, p, &app.library, &mut app.boards, &mut bounds);
                let board = boards::Board::new(ui, p.model, bounds, &keys);
                positions = keys.map(|(i, _)| board.bounds(i).center());
                drop = app.controller_drop(ui, p, &board);
            });
            (drop, positions, out)
        };
        let (_, [a, s], out) = draw(&mut app, vec![]);
        let image = out
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                Shape::Mesh(mesh) => Some(mesh.calc_bounds()),
                _ => None,
            })
            .expect("controller image");
        let from = Rect::from_points(&path(Control::A, image)).center();
        let [hover, press, moved, release] = test_input::drag(from, a, PointerButton::Primary);
        draw(&mut app, vec![hover, press]);
        let held = draw(&mut app, vec![Event::PointerMoved(s)]).0;
        assert_eq!(held.highlight, Some(keys[1].0));
        assert!(held.target.is_none());
        let drop = draw(&mut app, vec![moved, release, Event::PointerMoved(s)]).0;
        assert_eq!(drop.target, Some((keys[0].0, Control::A)));
        assert!(app.product.controller.selected.is_none());

        for interruption in test_input::interruptions(a)
            .into_iter()
            .chain([vec![test_input::touch(TouchPhase::Cancel, a)], vec![]])
        {
            app.product.controller.open = true;
            draw(&mut app, vec![]);
            let [hover, press, moved, release] = test_input::drag(from, a, PointerButton::Primary);
            draw(&mut app, vec![hover, press]);
            draw(&mut app, vec![moved]);
            assert!(app.product.controller.dragging);
            if interruption.is_empty() {
                test_input::frame(&ctx, 1000., vec![], |_| {});
            } else {
                draw(&mut app, interruption);
            }
            assert!(draw(&mut app, vec![release]).0.target.is_none());
            assert!(app.product.controller.selected.is_none());
        }
        draw(&mut app, vec![]);
        for event in test_input::mixed_drag(from, a) {
            assert!(draw(&mut app, vec![event]).0.target.is_none());
        }
        assert!(app.product.controller.selected.is_none());
        let other = Rect::from_points(&path(Control::B, image)).center();
        for (after, choice) in [
            (Event::PointerMoved(other), Some(Control::A)),
            (Event::PointerGone, None),
        ] {
            let [hover, press, _, release] = test_input::drag(from, from, PointerButton::Primary);
            draw(&mut app, vec![hover, press]);
            assert!(draw(&mut app, vec![release, after]).0.target.is_none());
            assert_eq!(app.product.controller.selected, choice);
        }
    }

    #[test]
    fn all_controller_controls_are_visible_and_hittable() {
        assert_eq!(SHAPES.len(), Control::ALL.len());
        assert_eq!(SHAPES.len(), 24);
        for scale in [0.55, 1., 1.5] {
            let b = Rect::from_min_size(pos2(12., 125.), SIZE * scale);
            for &c in Control::ALL {
                let points = path(c, b);
                assert!(points.iter().all(|p| b.contains(*p)), "outside {c:?}");
                regions::verify_path(&points);
                let area = Rect::from_points(&points);
                assert!(
                    (1..10).any(|x| (1..10).any(|y| at(
                        area.min + area.size() * vec2(x as f32, y as f32) * 0.1,
                        b
                    ) == Some(c))),
                    "{c:?}"
                );
            }
        }
    }

    #[test]
    fn tester_separates_directions_triggers_and_buttons() {
        use Control::*;
        let mut f = pad::Frame::default();
        f.axes[..4].copy_from_slice(&[-1, 10, 10, -1]);
        f.triggers[1] = 1;
        f.buttons = u32::from(A.bit() | B.bit());
        for &c in Control::ALL {
            assert_eq!(active(c, f), matches!(c, Ll | Lu | Rr | Rd | Rt | A | B));
        }
    }
}
