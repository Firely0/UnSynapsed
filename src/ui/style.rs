//! Coordinates use a centered 1280-point workspace at the system display scale.
use crate::i18n::{Language, tr, trf, uppercase};
use eframe::egui::*;

mod chart;
mod fields;
pub(super) use chart::frequency_chart;
pub(super) use fields::{
    amount, check_mark, check_option, field_switch, header_switch, labeled_level,
    leading_header_switch, numeric_drag, numeric_input, numeric_slider, radio_choice, radio_value,
    scaled_amount, wheel_amount,
};

const WORKSPACE_WIDTH: f32 = 1280.;
pub(super) const HEADER_SWITCH_GAP: f32 = 6.;

/// Editing text must leave the menu open. Its command buttons call close
/// explicitly after a selection.
pub(super) fn editable_menu(ui: &mut Ui, title: &str, contents: impl FnOnce(&mut Ui)) -> Response {
    menu::MenuButton::new(title)
        .config(menu::MenuConfig::default().close_behavior(PopupCloseBehavior::CloseOnClickOutside))
        .ui(ui, contents)
        .0
}

pub(super) fn fit_window(root: &Ui) {
    let ctx = root.ctx();
    // Undo our previous zoom to measure the window in native logical points.
    // Shrink to fit narrow windows. Extra width should never magnify controls.
    let width = root.max_rect().width() * ctx.zoom_factor();
    let zoom = (width / WORKSPACE_WIDTH).clamp(0.68, 1.);
    if (zoom - ctx.zoom_factor()).abs() > 0.001 {
        ctx.set_zoom_factor(zoom);
    }
}

pub(super) fn workspace_rect(bounds: Rect) -> Rect {
    let margin = (bounds.width() - WORKSPACE_WIDTH).max(0.) * 0.5;
    bounds.shrink2(vec2(margin, 0.))
}

pub(super) fn scroll_page(ui: &mut Ui, id: impl AsIdSalt, contents: impl FnOnce(&mut Ui)) {
    scroll_page_mode(ui, id, false, contents);
}

// The dashboard grid and Chroma Studio use the available window width.
pub(super) fn scroll_page_mode(
    ui: &mut Ui,
    id: impl AsIdSalt,
    wide: bool,
    contents: impl FnOnce(&mut Ui),
) {
    // Keep the scrollbar and scroll input at window size, even in the gutters.
    // Only the strip that resizes the window lies outside the scrollbar.
    let margin = ui.spacing().scroll.bar_outer_margin;
    ui.spacing_mut().scroll.bar_outer_margin = super::window::RESIZE_EDGE;
    ScrollArea::vertical()
        .id_salt(id)
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.spacing_mut().scroll.bar_outer_margin = margin;
            let bounds = if wide {
                let bounds = ui.max_rect();
                let margin = (bounds.width() - 1880.).max(0.) * 0.5;
                bounds.shrink2(vec2(margin, 0.))
            } else {
                workspace_rect(ui.max_rect())
            };
            ui.scope_builder(UiBuilder::new().max_rect(bounds), contents);
            super::focus::reveal(ui);
        });
    ui.spacing_mut().scroll.bar_outer_margin = margin;
}

pub(super) const BG: Color32 = Color32::from_gray(34);
pub(super) const PANEL: Color32 = Color32::from_gray(17);
pub(super) const TILE: Color32 = BG;
pub(super) const EDGE: Color32 = Color32::from_gray(88);
pub(super) const INK: Color32 = Color32::from_gray(204);
pub(super) const SOFT: Color32 = Color32::from_gray(154);
pub(super) const GREEN: Color32 = Color32::from_rgb(68, 214, 44);
pub(super) const SELECTED: Color32 = Color32::from_rgb(32, 74, 24);
pub(super) const BLACK: Color32 = Color32::BLACK;
fn system_font() -> Option<std::sync::Arc<FontData>> {
    #[cfg(windows)]
    let font = std::env::var_os("WINDIR")
        .map(std::path::PathBuf::from)
        .map(|dir| dir.join("Fonts").join("segoeui.ttf"));
    #[cfg(target_os = "macos")]
    let font = Some("/System/Library/Fonts/Supplemental/Arial.ttf");
    #[cfg(not(any(windows, target_os = "macos")))]
    let font = Some("/usr/share/fonts/truetype/liberation2/LiberationSans-Regular.ttf");
    Some(FontData::from_owned(std::fs::read(font?).ok()?).into())
}

// Keep every native language name legible even on a minimal installation.
// Pick the appropriate regional glyphs for shared Han code points first.
pub(super) fn configure_fonts(ctx: &Context) {
    static SYSTEM: std::sync::OnceLock<Option<std::sync::Arc<FontData>>> =
        std::sync::OnceLock::new();
    let mut fonts = bundled_fonts(Language::current());
    if let Some(font) = SYSTEM.get_or_init(system_font) {
        fonts.font_data.insert("system".into(), font.clone());
        fonts
            .families
            .get_mut(&FontFamily::Proportional)
            .unwrap()
            .insert(0, "system".into());
    }
    ctx.set_fonts(fonts);
}

fn bundled_fonts(language: Language) -> FontDefinitions {
    let mut fonts = FontDefinitions::default();
    let mut fallbacks: [(&str, &[u8]); 6] = [
        (
            "base",
            include_bytes!("../../assets/languages/fonts/Base.ttf"),
        ),
        (
            "th",
            include_bytes!("../../assets/languages/fonts/Thai.ttf"),
        ),
        ("ja", include_bytes!("../../assets/languages/fonts/JP.ttf")),
        (
            "zh-CN",
            include_bytes!("../../assets/languages/fonts/SC.ttf"),
        ),
        (
            "zh-TW",
            include_bytes!("../../assets/languages/fonts/TC.ttf"),
        ),
        ("ko", include_bytes!("../../assets/languages/fonts/KR.ttf")),
    ];
    let active = language.code();
    fallbacks.sort_by_key(|(name, _)| *name != active);
    for (name, bytes) in fallbacks {
        fonts
            .font_data
            .insert(name.into(), FontData::from_static(bytes).into());
        for family in fonts.families.values_mut() {
            family.push(name.into());
        }
    }
    fonts
}

pub(super) fn configure(ctx: &Context) {
    configure_fonts(ctx);
    ctx.set_theme(Theme::Dark);
    ctx.global_style_mut(|s| {
        s.animation_time = 0.;
        s.spacing.item_spacing = vec2(8., 7.);
        s.spacing.button_padding = vec2(11., 6.);
        s.spacing.interact_size.y = 28.;
        s.spacing.slider_width = 212.;
        s.spacing.scroll = style::ScrollStyle::floating();
        s.spacing.scroll.bar_width = 6.;
        let v = &mut s.visuals;
        v.window_fill = PANEL;
        v.panel_fill = BG;
        v.faint_bg_color = Color32::from_gray(25);
        v.extreme_bg_color = BG;
        v.code_bg_color = BG;
        v.window_stroke = Stroke::new(1., EDGE);
        v.window_corner_radius = CornerRadius::ZERO;
        v.menu_corner_radius = CornerRadius::ZERO;
        v.selection.bg_fill = SELECTED;
        v.selection.stroke = Stroke::new(1., GREEN);
        v.hyperlink_color = GREEN;
        v.warn_fg_color = GREEN;
        v.error_fg_color = INK;
        v.weak_text_color = Some(SOFT);
        v.slider_trailing_fill = true;
        v.handle_shape = style::HandleShape::Circle;
        let w = &mut v.widgets;
        for (state, fill, edge, text) in [
            (&mut w.noninteractive, PANEL, Color32::from_gray(67), INK),
            (&mut w.inactive, TILE, EDGE, INK),
            (&mut w.hovered, Color32::from_gray(63), GREEN, GREEN),
            (&mut w.active, SELECTED, GREEN, GREEN),
            (&mut w.open, SELECTED, GREEN, GREEN),
        ] {
            state.corner_radius = CornerRadius::same(2);
            state.bg_fill = fill;
            state.weak_bg_fill = fill;
            state.bg_stroke = Stroke::new(1., edge);
            state.fg_stroke = Stroke::new(1.5, text);
            state.expansion = 0.;
        }
        s.text_styles
            .insert(TextStyle::Body, FontId::proportional(14.));
        s.text_styles
            .insert(TextStyle::Button, FontId::proportional(14.));
        s.text_styles
            .insert(TextStyle::Monospace, FontId::monospace(14.));
    });
}

/// Fit the rendered glyphs rather than guessing a character count.
pub(super) fn input_line(
    ui: &Ui,
    label: &str,
    size: f32,
    width: f32,
    ink: Color32,
) -> std::sync::Arc<Galley> {
    let mut job = text::LayoutJob::simple_singleline(label.into(), FontId::proportional(size), ink);
    job.wrap = text::TextWrapping::truncate_at_width(width.max(1.));
    ui.painter().layout_job(job)
}

// Flow cards share the same surface, readable gutters and spacing. Width is
// chosen by the page, not by shrinking fonts, sliders or hit targets.
pub(super) const CARD_COLUMN_GAP: f32 = 20.;
pub(super) const CARD_GRID_BREAKPOINT: f32 = 880.;

pub(super) fn card_column_width(full: f32, pair: bool) -> f32 {
    if pair {
        (full - CARD_COLUMN_GAP) / 2.
    } else {
        full
    }
}

pub(super) fn centered_card_grid(ui: &mut Ui, width: f32, show: impl FnOnce(&mut Ui)) {
    let available = ui.available_width().max(1.);
    let width = width.clamp(1., available);
    let indent = (available - width) / 2.;
    // Allocate the full row explicitly. Within a scroll scope or nested
    // horizontal layout, an implicit-width child can collapse to its content
    // and leave a single card pinned to the page's left edge.
    ui.allocate_ui_with_layout(
        vec2(available, 0.),
        Layout::left_to_right(Align::Min),
        |ui| {
            ui.spacing_mut().item_spacing.x = 0.;
            if indent > 0. {
                ui.allocate_space(vec2(indent, 0.));
            }
            ui.allocate_ui_with_layout(vec2(width, 0.), Layout::top_down(Align::Min), |ui| {
                ui.set_width(width);
                ui.spacing_mut().item_spacing.x = 10.;
                show(ui);
            });
        },
    );
}

pub(super) fn shared_card_columns(
    ui: &mut Ui,
    count: usize,
    split: bool,
    mut render: impl FnMut(&mut Ui, usize),
) {
    let full = ui.available_width();
    if split && full >= CARD_GRID_BREAKPOINT {
        let width = card_column_width(full, true);
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = CARD_COLUMN_GAP;
            for i in 0..count {
                ui.push_id(i, |ui| {
                    ui.vertical(|ui| {
                        ui.set_width(width);
                        render(ui, i);
                    });
                });
            }
        });
    } else {
        for i in 0..count {
            ui.push_id(i, |ui| render(ui, i));
        }
    }
}
pub(super) const CARD_GAP: f32 = 16.;
pub(super) const CARD_PADDING: i8 = 24;
const CARD_RADIUS: u8 = 7;
pub(super) const CARD_HEADER_HEIGHT: f32 = 26.;
const CARD_HEADER_GAP: f32 = 6.;

// Reserve room for the first header in a profile card only. Later
// headings and controls can use the full interior width.
const CARD_HEADER_ACCESSORIES: f32 = 52.;
fn card_header_id() -> Id {
    Id::new("shared-card-heading")
}
pub(super) fn begin_card_header(ui: &Ui) {
    ui.data_mut(|d| d.insert_temp(card_header_id(), (true, None::<f32>)));
}
fn card_header_pending(ui: &Ui) -> bool {
    ui.data(|d| {
        d.get_temp::<(bool, Option<f32>)>(card_header_id())
            .is_some_and(|s| s.0)
    })
}
fn take_card_header_space(ui: &Ui) -> f32 {
    if !card_header_pending(ui) {
        return 0.;
    }
    ui.data_mut(|d| {
        d.insert_temp(
            card_header_id(),
            (false, Some(ui.cursor().top() + CARD_HEADER_HEIGHT / 2.)),
        )
    });
    CARD_HEADER_ACCESSORIES
}
fn card_header_center(ui: &Ui, center: f32) {
    ui.data_mut(|d| d.insert_temp(card_header_id(), (false, Some(center))));
}
pub(super) fn finish_card_header(ui: &Ui) -> Option<f32> {
    ui.data_mut(|d| {
        d.remove_temp::<(bool, Option<f32>)>(card_header_id())
            .and_then(|s| s.1)
    })
}

pub(super) fn header_row<R>(ui: &mut Ui, inside: impl FnOnce(&mut Ui) -> R) -> InnerResponse<R> {
    let reserve = take_card_header_space(ui);
    if reserve == 0. {
        return ui.horizontal_wrapped(inside);
    }
    let width = (ui.available_width() - reserve).max(1.);
    let row = ui.allocate_ui_with_layout(
        vec2(width, CARD_HEADER_HEIGHT),
        Layout::left_to_right(Align::Center).with_main_wrap(true),
        |ui| {
            ui.set_width(width);
            inside(ui)
        },
    );
    card_header_center(ui, row.response.rect.top() + CARD_HEADER_HEIGHT / 2.);
    row
}

pub(super) fn card_frame<R>(
    ui: &mut Ui,
    padding: i8,
    inside: impl FnOnce(&mut Ui) -> R,
) -> InnerResponse<R> {
    Frame::new()
        .fill(PANEL)
        .corner_radius(CARD_RADIUS)
        .inner_margin(Margin::same(padding))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing = vec2(8., 7.);
            inside(ui)
        })
}

pub(super) fn card(ui: &mut Ui, inside: impl FnOnce(&mut Ui)) {
    card_frame(ui, CARD_PADDING, inside);
    ui.add_space((CARD_GAP - ui.spacing().item_spacing.y).max(0.));
}

pub(super) fn compact_card<R>(ui: &mut Ui, inside: impl FnOnce(&mut Ui) -> R) -> R {
    let frame = card_frame(ui, 16, inside);
    ui.add_space((12. - ui.spacing().item_spacing.y).max(0.));
    frame.inner
}

// Shared status row; callers own the busy condition and its recovery action.
pub(super) fn loading_row(ui: &mut Ui, label: &str) {
    ui.horizontal_wrapped(|ui| {
        ui.spinner();
        caption(ui, label);
    });
}

/// A main device card whose heading is also its disclosure control.
pub(super) fn expandable_card(
    ui: &mut Ui,
    title: &str,
    state_key: &str,
    inside: impl FnOnce(&mut Ui),
) {
    card(ui, |ui| {
        let id = ui.make_persistent_id(state_key);
        let mut state =
            collapsing_header::CollapsingState::load_with_default_open(ui.ctx(), id, false);
        let (rect, response) = ui.allocate_exact_size(
            vec2(ui.available_width(), CARD_HEADER_HEIGHT),
            Sense::click(),
        );
        if response.clicked() {
            state.set_open(!state.is_open());
        }
        response.widget_info(|| {
            WidgetInfo::selected(WidgetType::Button, ui.is_enabled(), state.is_open(), title)
        });
        let visuals = ui.style().interact(&response);
        if response.hovered() || response.has_focus() {
            ui.painter().rect_filled(rect, 4, visuals.bg_fill);
        }
        let galley = input_line(ui, &uppercase(title), 15., rect.width() - 30., GREEN);
        ui.painter().galley(
            pos2(rect.left(), rect.center().y - galley.size().y * 0.5),
            galley,
            GREEN,
        );
        let center = pos2(rect.right() - 12., rect.center().y);
        let dy = if state.is_open() { -3. } else { 3. };
        ui.painter().line(
            vec![
                center + vec2(-4., -dy),
                center + vec2(0., dy),
                center + vec2(4., -dy),
            ],
            Stroke::new(1.5, visuals.fg_stroke.color),
        );
        response.on_hover_cursor(CursorIcon::PointingHand);
        if state.is_open() {
            ui.add_space(6.);
            inside(ui);
        }
        state.store(ui.ctx());
    });
}

/// A compact, full-width disclosure card for nested lighting controls.
/// Keep the body unmounted while closed, just like a collapsing header.
pub(super) fn expandable_subcard<R>(
    ui: &mut Ui,
    title: &str,
    forced_open: Option<bool>,
    inside: impl FnOnce(&mut Ui) -> R,
) {
    // Keep persistent state keyed by the source even when the language changes.
    let id = ui.make_persistent_id(title);
    let title = tr(title);
    let mut state = collapsing_header::CollapsingState::load_with_default_open(ui.ctx(), id, false);
    if let Some(open) = forced_open {
        state.set_open(open);
    }
    let depth_id = Id::new("expandable-subcard-depth");
    let depth = ui
        .ctx()
        .data(|data| data.get_temp::<u8>(depth_id))
        .unwrap_or(0);
    let base = ui.visuals().faint_bg_color;
    let shift = depth.min(3) * 8;
    let channel = |value: u8| {
        if ui.visuals().dark_mode {
            value.saturating_add(shift)
        } else {
            value.saturating_sub(shift)
        }
    };
    let fill = Color32::from_rgb(channel(base.r()), channel(base.g()), channel(base.b()));
    Frame::new()
        .fill(fill)
        .corner_radius(5)
        .inner_margin(if state.is_open() { 10 } else { 6 })
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            let (rect, response) = ui.allocate_exact_size(
                vec2(
                    ui.available_width(),
                    if state.is_open() { 28. } else { 24. },
                ),
                Sense::click(),
            );
            if response.clicked() && forced_open.is_none() {
                state.set_open(!state.is_open());
            }
            response.widget_info(|| {
                WidgetInfo::selected(WidgetType::Button, ui.is_enabled(), state.is_open(), title)
            });
            let visuals = ui.style().interact(&response);
            if response.hovered() || response.has_focus() {
                ui.painter().rect_filled(rect, 4, visuals.bg_fill);
            }
            let ink = visuals.fg_stroke.color;
            let galley = input_line(ui, title, 14., rect.width() - 34., ink);
            ui.painter().galley(
                pos2(rect.left() + 4., rect.center().y - galley.size().y * 0.5),
                galley,
                ink,
            );
            let center = pos2(rect.right() - 12., rect.center().y);
            let dy = if state.is_open() { -3. } else { 3. };
            ui.painter().line(
                vec![
                    center + vec2(-4., -dy),
                    center + vec2(0., dy),
                    center + vec2(4., -dy),
                ],
                Stroke::new(1.5, ink),
            );
            response.on_hover_cursor(CursorIcon::PointingHand);
            if state.is_open() {
                ui.separator();
                ui.ctx()
                    .data_mut(|data| data.insert_temp(depth_id, depth.saturating_add(1)));
                inside(ui);
                ui.ctx().data_mut(|data| data.insert_temp(depth_id, depth));
            }
        });
    state.store(ui.ctx());
}

pub(super) fn heading(ui: &mut Ui, t: &str) {
    let title = match t.strip_prefix(crate::APP_NAME) {
        Some(rest) => format!("{}{}", crate::APP_NAME, uppercase(rest)),
        None => uppercase(t),
    };
    draw_heading(ui, title);
}
/// Compact status text beside a card title, wrapping on narrow layouts.
pub(super) fn header_status(ui: &mut Ui, label: &str, live: bool) -> Response {
    let color = if live { GREEN } else { SOFT };
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_owned(), FontId::proportional(12.), color);
    let (rect, response) = ui.allocate_exact_size(vec2(galley.size().x + 12., 26.), Sense::hover());
    ui.painter()
        .rect_filled(rect, 4, ui.visuals().faint_bg_color);
    ui.painter()
        .galley(rect.center() - galley.size() / 2., galley, color);
    response
}
pub(super) fn heading_with_status(ui: &mut Ui, title: &str, status: &str) {
    polling_heading(ui, title, Some(status), None);
}
/// Keep the live readout beside the title without consuming the card height.
pub(super) fn heading_with_live_status(
    ui: &mut Ui,
    title: &str,
    saved: Option<&str>,
    live: &str,
    detail: &str,
) {
    polling_heading(ui, title, saved, Some((live, detail)));
}
fn polling_heading(ui: &mut Ui, title: &str, saved: Option<&str>, live: Option<(&str, &str)>) {
    let title = uppercase(title);
    if card_header_pending(ui) {
        header_row(ui, |ui| {
            ui.label(RichText::new(title.as_str()).size(15.).color(GREEN));
            if let Some((live, detail)) = live {
                header_status(ui, live, true).on_hover_text(detail);
            }
            if let Some(saved) = saved {
                header_status(ui, saved, false);
            }
        });
        ui.add_space(CARD_HEADER_GAP);
        return;
    }
    let measure = |label: &str, size, color| {
        ui.painter()
            .layout_no_wrap(label.to_owned(), FontId::proportional(size), color)
            .size()
            .x
    };
    let title_width = measure(&title, 15., GREEN);
    let saved_width = saved.map_or(0., |s| measure(s, 12., SOFT) + 12.);
    let live_width = live.map_or(0., |(s, _)| measure(s, 12., GREEN) + 12.);
    let spacing = ui.spacing().item_spacing.x;
    let width = ui.available_width();
    let fits = title_width + saved_width + live_width + 3. * spacing <= width;
    if fits {
        ui.allocate_ui_with_layout(
            vec2(width, 26.),
            Layout::left_to_right(Align::Center),
            |ui| {
                ui.label(RichText::new(title.as_str()).size(15.).color(GREEN));
                if let Some((live, detail)) = live {
                    header_status(ui, live, true).on_hover_text(detail);
                }
                if let Some(saved) = saved {
                    header_status(ui, saved, false);
                }
            },
        );
    } else {
        ui.label(RichText::new(title).size(15.).color(GREEN));
        if let Some(saved) = saved {
            header_status(ui, saved, false);
        }
        if let Some((live, detail)) = live {
            header_status(ui, live, true).on_hover_text(detail);
        }
    }
    ui.add_space(CARD_HEADER_GAP);
}
pub(super) fn software_heading(ui: &mut Ui, title: &str) {
    header_row(ui, |ui| {
        ui.label(RichText::new(uppercase(title)).size(15.).color(GREEN));
        FeatureDisclosure::software_with_origin(true, false).show_inline(ui);
    });
    ui.add_space(CARD_HEADER_GAP);
}
pub(super) fn heading_with_action<R>(
    ui: &mut Ui,
    title: &str,
    action: impl FnOnce(&mut Ui) -> R,
) -> R {
    let row = header_row(ui, |ui| {
        ui.label(RichText::new(uppercase(title)).size(15.).color(GREEN));
        action(ui)
    });
    ui.add_space(CARD_HEADER_GAP);
    row.inner
}

/// Offer the detailed setup guide without contacting GitHub during rendering.
/// The caller opens the link through the checked launcher on an explicit click.
pub(super) fn setup_heading(ui: &mut Ui, title: &str, guide: &str) -> Option<String> {
    heading_with_action(ui, title, |ui| {
        let repo = crate::update::repository_url()?;
        let mut link = None;
        trailing_card_actions(ui, |ui| {
            let url = || format!("{repo}/blob/main/docs/{guide}.md");
            if ui
                .link(RichText::new(tr("Guide")).underline())
                .on_hover_ui(|ui| {
                    ui.label(url());
                })
                .clicked()
            {
                link = Some(url());
            }
        });
        link
    })
}
pub(super) fn product_heading(ui: &mut Ui, name: &str) {
    draw_heading(ui, name.to_uppercase());
}
fn draw_heading(ui: &mut Ui, title: String) {
    if card_header_pending(ui) {
        header_row(ui, |ui| {
            ui.label(RichText::new(title).size(15.).color(GREEN))
        });
    } else {
        ui.label(RichText::new(title).size(15.).color(GREEN));
    }
    ui.add_space(CARD_HEADER_GAP);
}
/// All master switches lead the heading, including dynamic mode titles.
#[derive(Clone, Copy)]
pub(super) struct CardHeaderSwitch {
    title: Rect,
    rect: Rect,
    shape: eframe::egui::layers::ShapeIdx,
}
impl CardHeaderSwitch {
    pub(super) fn reserve(ui: &mut Ui, title: &str, alternate: Option<&str>) -> Self {
        let reserve = take_card_header_space(ui);
        let room = (ui.available_width() - 32. - HEADER_SWITCH_GAP - reserve.max(18.)).max(1.);
        let layout = |ui: &Ui, name: &str| {
            ui.painter()
                .layout(uppercase(name), FontId::proportional(15.), GREEN, room)
        };
        let normal = layout(ui, title);
        let other = alternate.map(|name| layout(ui, name));
        let height = other
            .as_ref()
            .map_or(normal.size().y, |g| g.size().y.max(normal.size().y))
            .max(CARD_HEADER_HEIGHT);
        let (row, _) =
            ui.allocate_exact_size(vec2(32. + HEADER_SWITCH_GAP + room, height), Sense::hover());
        if reserve > 0. {
            card_header_center(ui, row.center().y);
        }
        let (title_x, title_width, switch_x) =
            (row.left() + 32. + HEADER_SWITCH_GAP, room, row.left());
        let rect = Rect::from_min_size(pos2(switch_x, row.center().y - 13.), vec2(32., 26.));
        let title = Rect::from_min_size(pos2(title_x, row.top()), vec2(title_width, height));
        let at = pos2(title.left(), title.center().y - normal.size().y / 2.);
        let shape = ui
            .painter()
            .with_clip_rect(title)
            .add(Shape::galley(at, normal, GREEN));
        ui.add_space(CARD_HEADER_GAP);
        Self { title, rect, shape }
    }

    #[cfg(test)]
    pub(super) fn switch_center(self) -> Pos2 {
        self.rect.center()
    }

    pub(super) fn show(self, ui: &mut Ui, on: &mut bool, label: &str) -> Response {
        let mut header = child(ui, self.rect, "card-header-switch");
        header_switch(&mut header, on, label)
    }

    /// Preserve the indeterminate display for multi-key selections.
    pub(super) fn show_mixed(
        self,
        ui: &mut Ui,
        on: &mut bool,
        label: &str,
        mixed: bool,
    ) -> Response {
        if !mixed {
            return self.show(ui, on, label);
        }
        let mut header = child(ui, self.rect, "card-header-mixed");
        let response = header.add(Checkbox::new(on, "").indeterminate(true));
        response.widget_info(|| {
            WidgetInfo::selected(WidgetType::Checkbox, ui.is_enabled(), *on, label)
        });
        response.on_hover_text(label)
    }

    pub(super) fn dynamic(
        self,
        ui: &mut Ui,
        on: &mut bool,
        off_title: &str,
        on_title: &str,
    ) -> Response {
        let response = self.show(ui, on, on_title);
        let title = if *on || response.hovered() {
            on_title
        } else {
            off_title
        };
        let galley = ui.painter().layout(
            uppercase(title),
            FontId::proportional(15.),
            GREEN,
            self.title.width(),
        );
        let at = pos2(
            self.title.left(),
            self.title.center().y - galley.size().y / 2.,
        );
        ui.painter()
            .with_clip_rect(self.title)
            .set(self.shape, Shape::galley(at, galley, GREEN));
        response
    }
}
pub(super) fn master_switch(
    ui: &mut Ui,
    slot: Option<CardHeaderSwitch>,
    on: &mut bool,
    label: &str,
) -> Response {
    if let Some(slot) = slot {
        slot.show(ui, on, label)
    } else {
        field_switch(ui, on, label)
    }
}
/// Non-interactive key legends for physical shortcut instructions.
pub(super) fn shortcut_keycaps(ui: &mut Ui, keys: &[&str]) {
    ui.horizontal_wrapped(|ui| {
        for (index, key) in keys.iter().enumerate() {
            if index != 0 {
                ui.label("+");
            }
            let visuals = ui.visuals().widgets.inactive;
            Frame::new()
                .fill(visuals.bg_fill)
                .stroke(visuals.bg_stroke)
                .corner_radius(4)
                .inner_margin(Margin::symmetric(12, 6))
                .show(ui, |ui| {
                    ui.label(RichText::new(*key).monospace().strong());
                });
        }
    });
}

pub(super) fn caption(ui: &mut Ui, t: impl Into<String>) {
    ui.label(RichText::new(t).size(13.).color(SOFT));
}
// A single centered row for a caption and trailing actions. Long
// translations can put the caption above the actions instead of clipping.
pub(super) fn card_action_row(ui: &mut Ui, label: Option<&str>, actions: &[&str]) -> Option<usize> {
    let gap = ui.spacing().item_spacing.x;
    let needed: f32 = actions
        .iter()
        .map(|text| {
            (text_width(ui, text, 14.) + 2. * ui.spacing().button_padding.x)
                .max(ui.spacing().interact_size.x)
                + gap
        })
        .sum();
    let inline =
        label.is_none_or(|text| text_width(ui, text, 13.) + gap + needed <= ui.available_width());
    if !inline && let Some(text) = label {
        caption(ui, text);
    }
    let mut clicked = None;
    ui.horizontal(|ui| {
        if inline && let Some(text) = label {
            caption(ui, text);
        }
        trailing_card_actions(ui, |ui| {
            for (i, &text) in actions.iter().enumerate() {
                if command(ui, text).clicked() {
                    clicked = Some(i);
                }
            }
        });
    });
    clicked
}

pub(super) fn card_combo(
    ui: &Ui,
    id: impl std::hash::Hash + std::fmt::Debug,
    selected: impl Into<WidgetText>,
) -> ComboBox {
    ComboBox::from_id_salt(id)
        .selected_text(selected)
        .width((ui.available_width() - 24.).max(1.))
        .truncate()
}

pub(super) fn trailing_card_actions(ui: &mut Ui, actions: impl FnOnce(&mut Ui)) {
    ui.with_layout(
        Layout::right_to_left(Align::Center).with_main_wrap(true),
        actions,
    );
}

pub(super) fn overline(ui: &mut Ui, t: &str) {
    ui.label(RichText::new(t).size(14.).color(GREEN));
}
pub(super) struct Raised<'a>(pub(super) Button<'a>, pub(super) bool);
impl Widget for Raised<'_> {
    fn ui(self, ui: &mut Ui) -> Response {
        ui.add(if self.1 {
            self.0.stroke(Stroke::new(1., GREEN))
        } else {
            self.0
        })
    }
}
pub(super) fn command<'a>(ui: &mut Ui, t: impl IntoAtoms<'a>) -> Response {
    ui.add(Raised(Button::new(t).corner_radius(4), false))
}
pub(super) fn small<'a>(ui: &mut Ui, t: impl IntoAtoms<'a>) -> Response {
    ui.add(Raised(Button::new(t).small().corner_radius(4), false))
}
pub(super) fn primary(ui: &mut Ui, t: &str, enabled: bool) -> bool {
    let b = Button::new(
        RichText::new(t)
            .strong()
            .color(if enabled { BG } else { INK }),
    )
    .fill(if enabled { GREEN } else { TILE })
    .corner_radius(4)
    .min_size(vec2(32., 32.));
    ui.add_enabled(enabled, Raised(b, false)).clicked()
}

pub(super) fn rect(o: Pos2, x: f32, y: f32, w: f32, h: f32) -> Rect {
    Rect::from_min_size(o + vec2(x, y), vec2(w, h))
}
pub(super) fn child(ui: &mut Ui, r: Rect, id: impl std::hash::Hash + std::fmt::Debug) -> Ui {
    let mut sub = ui.new_child(
        UiBuilder::new()
            .id_salt(id)
            .max_rect(r)
            .layout(Layout::top_down(Align::Min)),
    );
    sub.set_clip_rect(ui.clip_rect().intersect(r));
    sub
}
pub(super) fn hit(ui: &mut Ui, r: Rect, id: impl std::hash::Hash + std::fmt::Debug) -> Response {
    ui.interact(r, ui.id().with(id), Sense::click())
        .on_hover_cursor(CursorIcon::PointingHand)
}
pub(super) fn text(ui: &Ui, at: Pos2, a: Align2, t: impl ToString, size: f32, c: Color32) -> Rect {
    ui.painter().text(at, a, t, FontId::proportional(size), c)
}
pub(super) fn text_width(ui: &Ui, label: &str, size: f32) -> f32 {
    ui.painter()
        .layout_no_wrap(label.into(), FontId::proportional(size), INK)
        .size()
        .x
        .ceil()
}

/// Labels placed on top of device artwork and fixed-size controls cannot
/// grow their parent. Wrap at word boundaries first, then fit the height.
pub(super) fn fit_label(ui: &Ui, r: Rect, align: Align, label: &str, size: f32, ink: Color32) {
    let mut size = size;
    loop {
        let mut job = text::LayoutJob::simple(
            label.into(),
            FontId::proportional(size),
            ink,
            r.width().max(1.),
        );
        job.halign = align;
        let galley = ui.painter().layout_job(job);
        if galley.size().y <= r.height() || size <= 10. {
            let x = Align2([align, Align::Center]).pos_in_rect(&r).x;
            let y = r.center().y - galley.size().y * 0.5;
            ui.painter().galley(pos2(x, y), galley, ink);
            return;
        }
        size -= 1.;
    }
}

pub(super) fn label_at(ui: &Ui, o: Pos2, x: f32, y: f32, t: impl ToString) {
    text(ui, o + vec2(x, y), Align2::LEFT_CENTER, t, 14., INK);
}
pub(super) fn border(ui: &Ui, r: Rect, round: u8, c: Color32) {
    ui.painter()
        .rect_stroke(r, round, Stroke::new(1., c), StrokeKind::Inside);
}
pub(super) fn line(ui: &Ui, a: Pos2, b: Pos2, c: Color32) {
    ui.painter().line_segment([a, b], Stroke::new(1., c));
}
pub(super) fn help(ui: &mut Ui, at: Pos2, tip: &str) {
    let r = Rect::from_center_size(at, Vec2::splat(16.));
    let response = ui.interact(r, ui.auto_id_with(tip), Sense::hover());
    paint_card_icon(ui, at, response.hovered(), true);
    response.on_hover_text(tip);
}

pub(super) fn paint_card_icon(ui: &Ui, at: Pos2, hovered: bool, help: bool) {
    if hovered || help {
        ui.painter().circle_filled(
            at,
            8.,
            if hovered {
                EDGE
            } else {
                Color32::from_gray(71)
            },
        );
    }
    if help {
        text(ui, at, Align2::CENTER_CENTER, "?", 12., Color32::WHITE);
    } else {
        for dx in [-5., 0., 5.] {
            ui.painter().circle_filled(at + vec2(dx, 0.), 1.5, INK);
        }
    }
}
pub(super) fn toggle(ui: &mut Ui, at: Pos2, id: &str, value: &mut bool) {
    let r = Rect::from_min_size(at, vec2(32., 18.));
    let res = hit(ui, r, id);
    if res.clicked() {
        *value = !*value
    }
    ui.painter()
        .rect_filled(r, 9, if *value { GREEN } else { EDGE });
    ui.painter().circle_filled(
        r.center() + vec2(if *value { 7. } else { -7. }, 0.),
        7.,
        PANEL,
    );
    if res.hovered() {
        border(ui, r, 9, INK)
    }
}
pub(super) fn check(ui: &mut Ui, at: Pos2, t: &str, v: &mut bool) {
    let r = Rect::from_min_size(at, vec2(20., 20.));
    let res = hit(
        ui,
        r.expand2(vec2(0., 2.))
            .with_max_x(at.x + if t.is_empty() { 20. } else { 280. }),
        ("check", t),
    );
    if res.clicked() {
        *v = !*v
    }
    border(
        ui,
        r,
        2,
        if res.hovered() || *v {
            GREEN
        } else {
            Color32::from_gray(112)
        },
    );
    if *v {
        let a = r.center();
        for i in 0..2 {
            let b = a + vec2(-2., 5. - i as f32);
            line(ui, a + vec2(-6., -i as f32), b, GREEN);
            line(ui, b, a + vec2(6., -5. - i as f32), GREEN)
        }
    }
    label_at(ui, at, 30., 10., t);
}
/// Common Brightness card body. The caller owns the value, enable flag and
/// any device-specific policy for restoring an empty brightness.
pub(super) fn brightness_fields(
    ui: &mut Ui,
    enabled: &mut bool,
    value: &mut i32,
    restore_zero: Option<i32>,
) -> (bool, bool) {
    let toggled = header_row(ui, |ui| {
        leading_header_switch(ui, enabled, tr("BRIGHTNESS")).changed()
    })
    .inner;
    let changed = brightness_level_fields(ui, *enabled, value, toggled, restore_zero);
    (toggled, changed)
}

/// A native editor reserves its title earlier so profile actions and help
/// remain in the same header. It still uses the very same level body.
pub(super) fn brightness_level_fields(
    ui: &mut Ui,
    enabled: bool,
    value: &mut i32,
    toggled: bool,
    restore_zero: Option<i32>,
) -> bool {
    ui.add_space(6.);
    if toggled
        && enabled
        && *value == 0
        && let Some(default) = restore_zero
    {
        *value = default;
    }
    amount(ui, "quick-brightness", value, 0..=100, 1, "%", enabled)
}

pub(super) fn lighting_effect_mode(ui: &mut Ui, mode: usize) -> Option<usize> {
    let next = option_strip(ui, &[tr("Quick Effects"), tr("Advanced Effects")], mode);
    ui.add_space(8.);
    next
}

pub(super) fn dimming_header(
    ui: &mut Ui,
    on: &mut bool,
    disclosure: Option<FeatureDisclosure>,
    enabled: bool,
) -> bool {
    header_row(ui, |ui| {
        ui.spacing_mut().item_spacing.x = 7.;
        let changed = ui
            .add_enabled_ui(enabled, |ui| {
                leading_header_switch(ui, on, tr("SMART DIMMING")).changed()
            })
            .inner;
        if let Some(disclosure) = disclosure {
            disclosure.show_inline(ui);
        }
        changed
    })
    .inner
}

pub(super) fn dimming_amount(ui: &mut Ui, selected: usize) -> Option<usize> {
    option_strip(ui, &["0%", "25%", "50%"], selected)
}

/// Both the native control and the dedicated profile use the same toggle
/// and percentage selector. The caller supplies the actual availability and
/// explanatory text; selecting a level never writes directly to a device.
pub(super) fn dimming_fields(
    ui: &mut Ui,
    on: &mut bool,
    selected: &mut usize,
    disclosure: Option<FeatureDisclosure>,
    enabled: bool,
    description: impl FnOnce(&mut Ui),
) {
    dimming_header(ui, on, disclosure, enabled);
    description(ui);
    ui.add_enabled_ui(enabled && *on, |ui| {
        if let Some(i) = dimming_amount(ui, *selected) {
            *selected = i;
        }
    });
}

pub(super) fn polling_switch_header(
    ui: &mut Ui,
    requested: &mut bool,
    enabled: bool,
    disclosure: FeatureDisclosure,
) {
    polling_rule_header(
        ui,
        requested,
        enabled,
        disclosure,
        tr("SMART POLLING RATE SWITCHER"),
        tr("Select different desktop and full-screen rates to start or stop switching."),
    );
}

/// Shared software polling header; the caller retains its own rule and
/// eligibility checks rather than borrowing another device's polling logic.
pub(super) fn polling_rule_header(
    ui: &mut Ui,
    requested: &mut bool,
    enabled: bool,
    disclosure: FeatureDisclosure,
    title: &str,
    tip: &str,
) {
    header_row(ui, |ui| {
        ui.add_enabled_ui(enabled, |ui| {
            leading_header_switch(ui, requested, title).on_hover_text(tip);
        });
        disclosure.show_inline(ui);
    });
}

/// Flow-layout version of the device page's fixed-position segment group.
pub(super) fn option_strip(ui: &mut Ui, names: &[&str], selected: usize) -> Option<usize> {
    let index = option_strip_click(ui, names, selected);
    index.filter(|&index| index != selected)
}

/// Keep every rate or DPI step visible. Use the same font metrics and cell
/// padding as the strip, balancing across rows before it needs a combo box.
pub(super) fn numeric_strip_click(
    ui: &mut Ui,
    names: &[&str],
    selected: Option<usize>,
) -> Option<usize> {
    if names.is_empty() {
        return None;
    }
    let bounds = Rect::from_min_size(Pos2::ZERO, vec2(ui.available_width(), 36.));
    let columns = (1..=names.len())
        .map(|rows| names.len().div_ceil(rows))
        .find(|&columns| {
            names
                .chunks(columns)
                .all(|row| segment_rects(ui, bounds, row).is_some())
        })
        .unwrap_or(1);
    let mut clicked = None;
    for (row, labels) in names.chunks(columns).enumerate() {
        let start = row * columns;
        let index = selected
            .and_then(|i| i.checked_sub(start))
            .unwrap_or(usize::MAX);
        if let Some(i) = option_strip_click(ui, labels, index) {
            clicked = Some(start + i);
        }
    }
    clicked
}

/// Shared value-based selector for catalog controls and family-specific cards.
/// Keep an unrecognized readback unselected until the user chooses a known value.
pub(super) fn preset_choices<T: Copy + PartialEq>(
    ui: &mut Ui,
    value: &mut T,
    choices: &[T],
    label: impl Fn(T) -> String,
) {
    let labels: Vec<_> = choices.iter().copied().map(label).collect();
    let names: Vec<_> = labels.iter().map(String::as_str).collect();
    let selected = choices.iter().position(|v| *v == *value);
    let next = if choices.len() <= 8 {
        numeric_strip_click(ui, &names, selected)
    } else {
        option_strip(ui, &names, selected.unwrap_or(usize::MAX))
    };
    if let Some(index) = next {
        *value = choices[index];
    }
}

pub(super) fn option_strip_click(ui: &mut Ui, names: &[&str], selected: usize) -> Option<usize> {
    enabled_option_strip_click(ui, names, selected, |_| true)
}

fn strip_size(ui: &Ui, names: &[&str]) -> Vec2 {
    let width = 12.
        + names
            .iter()
            .map(|label| {
                ui.painter()
                    .layout_no_wrap((*label).to_string(), FontId::proportional(14.), INK)
                    .size()
                    .x
                    .ceil()
                    + 36.
            })
            .sum::<f32>();
    vec2(ui.available_width().min(width.max(472.)), 36.)
}

/// Explicit choice (including the already selected item), optionally gated
/// per option. Hardware editors keep their existing availability checks.
pub(super) fn enabled_option_strip_click(
    ui: &mut Ui,
    names: &[&str],
    selected: usize,
    enabled: impl Fn(usize) -> bool,
) -> Option<usize> {
    if names.is_empty() {
        return None;
    }
    let mut index = selected;
    let (r, row) = ui.allocate_exact_size(strip_size(ui, names), Sense::hover());
    // Two rows can have the same labels in one editor. Scope both
    // per-cell hits and the narrow fallback combo to this allocation.
    segment_click(
        ui,
        r,
        &format!("choices-{}", row.id.value()),
        names,
        &mut index,
        enabled,
    )
}

#[derive(Clone)]
pub(super) struct Segment<'a> {
    pub name: &'a str,
    pub enabled: bool,
    /// Why it cannot be chosen, or what choosing it does.
    pub tip: Option<&'a str>,
}
impl<'a> Segment<'a> {
    pub fn new(name: &'a str) -> Self {
        Self {
            name,
            enabled: true,
            tip: None,
        }
    }
}

/// A strip for a device setting. The filled segment is in use now. The
/// outlined one is saved but not in use. Reports a click on any enabled
/// segment, including the filled one, so a saved choice can be taken back.
pub(super) fn state_strip(
    ui: &mut Ui,
    items: &[Segment<'_>],
    filled: Option<usize>,
    outlined: Option<usize>,
) -> Option<usize> {
    let names = items.iter().map(|s| s.name).collect::<Vec<_>>();
    let outlined = outlined.filter(|i| Some(*i) != filled);
    let (r, row) = ui.allocate_exact_size(strip_size(ui, &names), Sense::hover());
    let id = row.id.with("states");
    let mut clicked = None;
    let Some(cells) = segment_rects(ui, r, &names) else {
        let name = |i: Option<usize>| i.and_then(|i| names.get(i)).copied();
        let label: String = match (name(filled), name(outlined)) {
            (Some(now), Some(saved)) => trf!("{0} (saved: {1})", now, saved),
            (None, Some(saved)) => trf!("Saved: {0}", saved),
            (now, None) => now.unwrap_or(tr("Select…")).into(),
        };
        let mut sub = child(ui, r, id);
        card_combo(&sub, id, label).show_ui(&mut sub, |ui| {
            for (i, item) in items.iter().enumerate() {
                let mut res = ui
                    .add_enabled_ui(item.enabled, |ui| {
                        ui.selectable_label(filled == Some(i), item.name)
                    })
                    .inner;
                if let Some(tip) = item.tip {
                    res = res.on_hover_text(tip).on_disabled_hover_text(tip);
                }
                if uninterrupted_click(&res) {
                    clicked = Some(i);
                }
            }
        });
        return clicked;
    };
    ui.painter().rect_filled(r, 18, PANEL);
    border(ui, r, 18, EDGE);
    for (i, (item, cell)) in items.iter().zip(cells).enumerate() {
        let (now, saved) = (filled == Some(i), outlined == Some(i));
        let active = ui.is_enabled() && item.enabled;
        let res = if active {
            hit(ui, cell, (id, i))
        } else {
            ui.interact(cell, id.with(i), Sense::hover())
        };
        let name = if saved {
            trf!("Saved: {0}", item.name)
        } else {
            item.name.to_owned()
        };
        res.widget_info(|| {
            WidgetInfo::selected(WidgetType::SelectableLabel, active, now, name.as_str())
        });
        if active && uninterrupted_click(&res) {
            clicked = Some(i);
        }
        let fill = if now {
            // A state that can't be chosen here, such as Max fan, is still on.
            Some(if ui.is_enabled() { GREEN } else { SELECTED })
        } else {
            (active && res.hovered()).then_some(BG)
        };
        if let Some(fill) = fill {
            ui.painter().rect_filled(cell, 14, fill);
        }
        if saved {
            border(ui, cell, 14, GREEN);
        }
        if res.has_focus() {
            border(ui, cell, 14, INK);
        }
        let ink = if !ui.is_enabled() || !item.enabled && !now {
            SOFT
        } else if now {
            BLACK
        } else if saved {
            GREEN
        } else {
            INK
        };
        text(
            ui,
            cell.center(),
            Align2::CENTER_CENTER,
            item.name,
            14.,
            ink,
        );
        if let Some(tip) = item.tip {
            res.on_hover_text(tip);
        } else if saved {
            res.on_hover_text(name);
        }
    }
    clicked
}

pub(super) fn segments(ui: &mut Ui, r: Rect, id: &str, names: &[&str], value: &mut usize) {
    selectable_segments(ui, r, id, names, value, |_| true);
}

fn segment_rects(ui: &Ui, r: Rect, names: &[&str]) -> Option<Vec<Rect>> {
    let widths = names
        .iter()
        .map(|s| {
            ui.painter()
                .layout_no_wrap((*s).into(), FontId::proportional(14.), INK)
                .size()
                .x
                .ceil()
        })
        .collect::<Vec<_>>();
    let inner = r.shrink2(vec2(6., 5.));
    let count = widths.len() as f32;
    let padding = (inner.width() - widths.iter().sum::<f32>()) / count;
    if names.is_empty() || padding < 20. {
        return None;
    }
    // Keep short, uniform choices aligned. Give longer labels their share
    // of the space when equal cells would crowd the rounded ends.
    let equal = inner.width() / count;
    let uniform = widths.iter().all(|w| *w + 20. <= equal);
    let mut left = inner.left();
    Some(
        widths
            .into_iter()
            .map(|width| {
                let right = left + if uniform { equal } else { width + padding };
                let cell = inner.with_min_x(left).with_max_x(right);
                left = right;
                cell
            })
            .collect(),
    )
}

pub(super) fn selectable_segments(
    ui: &mut Ui,
    r: Rect,
    id: &str,
    names: &[&str],
    value: &mut usize,
    enabled: impl Fn(usize) -> bool,
) {
    segment_click(ui, r, id, names, value, enabled);
}

pub(super) fn segment_click(
    ui: &mut Ui,
    r: Rect,
    id: &str,
    names: &[&str],
    value: &mut usize,
    enabled: impl Fn(usize) -> bool,
) -> Option<usize> {
    let mut clicked = None;
    let Some(cells) = segment_rects(ui, r, names) else {
        let mut sub = child(ui, r, id);
        card_combo(
            &sub,
            id,
            names.get(*value).copied().unwrap_or(tr("Select…")),
        )
        .show_ui(&mut sub, |ui| {
            for (i, name) in names.iter().enumerate() {
                ui.add_enabled_ui(enabled(i), |ui| {
                    if uninterrupted_click(&ui.selectable_label(*value == i, *name)) {
                        *value = i;
                        clicked = Some(i);
                    }
                });
            }
        });
        return clicked;
    };
    ui.painter().rect_filled(r, 18, PANEL);
    border(ui, r, 18, EDGE);
    for (i, (s, b)) in names.iter().zip(cells).enumerate() {
        let active = ui.is_enabled() && enabled(i);
        let res = active.then(|| hit(ui, b, (id, i)));
        if let Some(response) = &res {
            response.widget_info(|| {
                WidgetInfo::selected(WidgetType::SelectableLabel, true, *value == i, *s)
            });
        }
        if res.as_ref().is_some_and(uninterrupted_click) {
            *value = i;
            clicked = Some(i);
        }
        if *value == i || res.as_ref().is_some_and(Response::hovered) {
            ui.painter().rect_filled(
                b,
                14,
                if *value == i {
                    if active { GREEN } else { SELECTED }
                } else {
                    BG
                },
            );
        }
        if res.as_ref().is_some_and(Response::has_focus) {
            border(ui, b, 14, GREEN);
        }
        text(
            ui,
            b.center(),
            Align2::CENTER_CENTER,
            s,
            14.,
            if !active {
                SOFT
            } else if *value == i {
                BLACK
            } else {
                INK
            },
        );
    }
    clicked
}

/// Remember the press even on frames without a click. Keyboard and
/// accessibility activations do not have a physical pointer press.
pub(super) fn uninterrupted_click(response: &Response) -> bool {
    let primary = primary_pointer(response);
    if response.clicked_by(PointerButton::Primary) {
        primary
    } else {
        response.clicked() && !response.ctx.input(edit_cancelled)
    }
}

const BACK_TAB_EDIT: &str = "back-tab-edit";

// egui moves focus backwards one pass after Shift+Tab. Only count that
// delayed parse in editors containing the field that received the key.
pub(super) fn track_back_tab(ui: &Ui, response: &Response, changed: bool) {
    let focused = response.has_focus();
    if (!focused && !changed) || !response.enabled() || ui.input(edit_cancelled) {
        return;
    }
    let key = response.id.with("back-tab");
    let pass = ui.ctx().cumulative_pass_nr();
    if focused
        && ui.input(|i| {
            i.events.iter().any(|event| {
                matches!(event, Event::Key { key: Key::Tab, pressed: true, modifiers, .. }
                if modifiers.shift_only())
            })
        })
    {
        ui.data_mut(|d| d.insert_temp(key, pass + 1));
    } else if changed
        && response.lost_focus()
        && ui.data_mut(|d| d.remove_temp::<u64>(key)) == Some(pass)
    {
        ui.data_mut(|d| {
            for scope in ui.stack().iter() {
                d.insert_temp(scope.id.with(BACK_TAB_EDIT), pass);
            }
        });
    }
}

/// Native number fields consume arrow steps. Release-based editors also
/// need to see those steps and explicit edits from assistive technology.
pub(super) fn non_pointer_edit(ui: &Ui) -> bool {
    use accesskit::Action;
    let event = ui.input(|input| {
        input.events.iter().any(|event| {
            matches!(
                event,
                Event::Key { pressed: true, .. }
                    | Event::Text(_)
                    | Event::Paste(_)
                    | Event::Cut
                    | Event::Ime(ImeEvent::Commit(_))
                    | Event::AccessKitActionRequest(accesskit::ActionRequest {
                        action: Action::Click
                            | Action::Increment
                            | Action::Decrement
                            | Action::SetValue,
                        ..
                    })
            )
        })
    });
    // Only the focused native field's Up/Down steps can be consumed
    // before completion. Other consumed shortcuts belong to their owner.
    event
        || ui.data(|d| d.get_temp::<u64>(ui.unique_id().with(BACK_TAB_EDIT)))
            == Some(ui.ctx().cumulative_pass_nr())
        || (ui.input(|input| {
            input.raw.events.iter().any(|event| {
                matches!(
                    event,
                    Event::Key {
                        key: Key::ArrowUp | Key::ArrowDown,
                        pressed: true,
                        ..
                    }
                )
            })
        }) && ui.ctx().text_edit_focused())
}

fn cancelled_touch(event: &Event) -> bool {
    matches!(
        event,
        Event::Touch {
            phase: TouchPhase::Cancel,
            ..
        }
    )
}

/// A focused editor can consume Escape before another widget sees it.
/// Use the original events, including a cancellation on the release frame.
pub(super) fn edit_cancelled(input: &InputState) -> bool {
    let p = &input.pointer;
    // A second button interrupts a primary gesture even when its press
    // and release arrive together. A standalone secondary click is valid.
    let mixed = (p.primary_down() || p.primary_released())
        && [
            PointerButton::Secondary,
            PointerButton::Middle,
            PointerButton::Extra1,
            PointerButton::Extra2,
        ]
        .into_iter()
        .any(|button| {
            p.button_down(button) || p.button_pressed(button) || p.button_released(button)
        });
    !input.focused
        || mixed
        || input.raw.events.iter().any(|event| {
            cancelled_touch(event)
                || matches!(
                    event,
                    Event::WindowFocused(false)
                        | Event::Key {
                            key: Key::Escape,
                            pressed: true,
                            ..
                        }
                )
        })
}

/// A drop target can precede its source in the layout. Verify the source's
/// uninterrupted gesture even when egui retained a payload across a gap.
pub(super) fn primary_drop(ui: &Ui) -> bool {
    ui.is_enabled()
        && ui.input(|i| i.pointer.primary_released())
        && ui
            .ctx()
            .drag_stopped_id()
            .and_then(|id| ui.ctx().read_response(id))
            .is_some_and(|source| primary_pointer(&source))
}

pub(super) fn primary_release(i: &InputState) -> Option<Pos2> {
    button_position(i, PointerButton::Primary, false)
}

fn button_position(i: &InputState, which: PointerButton, down: bool) -> Option<Pos2> {
    i.raw.events.iter().find_map(|e| match e {
        Event::PointerButton {
            pos,
            button,
            pressed,
            ..
        } if *button == which && *pressed == down => Some(*pos),
        _ => None,
    })
}

fn widget_position(response: &Response, at: Pos2) -> Pos2 {
    response
        .ctx
        .layer_transform_from_global(response.layer_id)
        .map_or(at, |t| t * at)
}

/// Resolve the handle at the start of this press, even when another move
/// or the release arrives with it. Call only after checking primary_pointer.
pub(super) fn edit_press(response: &Response) -> Option<Pos2> {
    response
        .ctx
        .input(|i| button_position(i, PointerButton::Primary, true))
        .map(|at| widget_position(response, at))
}

/// egui's interaction position can include hover motion after the release.
/// For a completed edit, use the release itself in the widget's coordinates.
pub(super) fn edit_position(response: &Response) -> Option<Pos2> {
    let at = response.interact_pointer_pos()?;
    let released = if response.clicked_by(PointerButton::Secondary) {
        response
            .ctx
            .input(|i| button_position(i, PointerButton::Secondary, false))
    } else if response.drag_stopped() || response.clicked_by(PointerButton::Primary) {
        response.ctx.input(primary_release)
    } else {
        None
    };
    Some(released.map_or(at, |pos| widget_position(response, pos)))
}

/// Keep tracking from press through release, even on click-and-drag controls
/// that only start a drag once the pointer has moved.
pub(super) fn primary_drag_position(response: &Response) -> Option<Pos2> {
    if primary_pointer(response) && (response.dragged() || response.drag_stopped()) {
        edit_position(response)
    } else {
        None
    }
}

/// egui can keep drag capture while a widget is gone or disabled. A new
/// button press can also arrive during a different button's drag. Check the
/// first primary press and every frame of the same enabled control.
pub(super) fn primary_pointer(response: &Response) -> bool {
    primary_pointer_for(response, response.id)
}

fn tracking_primary(ctx: &Context, id: Id) -> bool {
    let frame = ctx.cumulative_frame_nr();
    ctx.data(|data| {
        data.get_temp::<u64>(id.with("primary-pointer"))
            .is_some_and(|last| last + 1 >= frame)
    })
}

fn primary_pointer_for(response: &Response, id: Id) -> bool {
    // A hidden control can miss touch cancellation and still report a
    // drag when a new press lands elsewhere. Keep same-frame taps valid.
    let pressed_here =
        response.is_pointer_button_down_on() || response.clicked_by(PointerButton::Primary);
    if !pressed_here && !response.dragged() && !response.drag_stopped() {
        return false;
    }
    let key = id.with("primary-pointer");
    let Some(started) = response.ctx.input(|i| {
        let p = &i.pointer;
        // egui also reports drag_stopped when it cancels a captured drag.
        (response.enabled()
            && !edit_cancelled(i)
            && (!p.primary_pressed() || pressed_here)
            && (p.primary_released() || (p.primary_down() && !response.drag_stopped())))
        .then(|| p.primary_pressed())
    }) else {
        // egui-winit sends no emulated button release on touch cancellation.
        // Drop its capture before the next touch can revive this drag.
        if response.dragged()
            && response
                .ctx
                .input(|i| i.raw.events.iter().any(cancelled_touch))
        {
            response.ctx.stop_dragging();
            DragAndDrop::clear_payload(&response.ctx);
        }
        // A second layout pass in this frame has no copy of the event.
        response.ctx.data_mut(|data| data.remove::<u64>(key));
        return false;
    };
    if started {
        // egui hit-tests at the last pointer position of the frame. A
        // later move can place an unrelated tap over this widget. Match
        // its clipped hit area only at press, so drags can finish outside.
        let radius = response.ctx.global_style().interaction.interact_radius;
        let rect = response.interact_rect;
        if rect.is_negative()
            || !edit_press(response)
                .is_some_and(|at| rect.distance_sq_to_pos(at) <= radius * radius)
        {
            response.ctx.data_mut(|data| data.remove::<u64>(key));
            return false;
        }
    } else if !tracking_primary(&response.ctx, id) {
        return false;
    }
    let frame = response.ctx.cumulative_frame_nr();
    response.ctx.data_mut(|data| data.insert_temp(key, frame));
    true
}

pub(super) fn rail(
    ui: &mut Ui,
    r: Rect,
    id: impl std::hash::Hash + std::fmt::Debug,
    f: &mut f32,
    steps: f32,
    active: bool,
) -> bool {
    let res = ui.interact(
        r,
        ui.id().with(id),
        if active {
            Sense::click_and_drag()
        } else {
            Sense::hover()
        },
    );
    let left = r.left() + 8.;
    let w = (r.width() - 16.).max(1.);
    let changed = if active
        && primary_pointer(&res)
        && let Some(pos) = edit_position(&res)
    {
        *f = ((pos.x - left) / w).clamp(0., 1.);
        true
    } else if active && let Some(next) = super::focus::adjust(&res, *f, 0., 1., steps.recip()) {
        *f = next;
        true
    } else {
        false
    };
    let center = r.center().y;
    if steps.is_finite() && steps >= 1. && changed {
        *f = ((*f * steps).round() / steps).clamp(0., 1.);
    }
    let x = left + w * f.clamp(0., 1.);
    let track = Rect::from_min_size(pos2(r.left(), center - 3.), vec2(r.width(), 6.));
    ui.painter().rect_filled(
        track,
        3,
        if active {
            SELECTED
        } else {
            Color32::from_rgb(20, 36, 17)
        },
    );
    if active {
        ui.painter().rect_filled(track.with_max_x(x), 3, GREEN);
    }
    ui.painter()
        .circle_filled(pos2(x, center), 8., if active { GREEN } else { SELECTED });
    changed
}
pub(super) fn slider(
    ui: &mut Ui,
    at: Pos2,
    width: f32,
    id: &str,
    v: &mut u8,
    bounds: std::ops::RangeInclusive<u8>,
    enabled: bool,
) {
    let (step, unit) = slider_scale(id);
    fields::placed(
        ui,
        Rect::from_min_size(at, vec2(width, 70.)),
        id,
        v,
        bounds,
        step,
        unit,
        enabled,
    );
}
// Flow-layout cards share the compact numeric slider. Dedicated views with
// fixed coordinates still use slider() so their surrounding layout is unchanged.
pub(super) fn card_slider(
    ui: &mut Ui,
    id: &str,
    v: &mut u8,
    bounds: std::ops::RangeInclusive<u8>,
    enabled: bool,
) {
    let (step, unit) = slider_scale(id);
    amount(ui, id, v, bounds, step, unit, enabled);
}

fn slider_scale(id: &str) -> (i32, &'static str) {
    let step = match id {
        "threshold" => 5,
        "nari-intensity" => 10,
        _ => 1,
    };
    let unit = match id {
        "threshold" | "threshold-atheris" | "nari-intensity" | "light" | "pad-level" | "level" => {
            "%"
        }
        "minutes" | "sleep-min" | "dim-after-min" | "sleep-after-min" => " min",
        _ => "",
    };
    (step, unit)
}

pub(super) fn link_at(ui: &mut Ui, o: Pos2, t: &str) -> bool {
    let r = text(ui, o, Align2::LEFT_CENTER, t, 14., INK);
    let res = hit(ui, r, t);
    res.widget_info(|| WidgetInfo::labeled(WidgetType::Link, res.enabled(), t));
    line(
        ui,
        r.left_bottom(),
        r.right_bottom(),
        if res.hovered() { GREEN } else { INK },
    );
    res.clicked()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_card_columns_use_the_same_width_at_each_breakpoint() {
        assert_eq!(card_column_width(1060., true), 520.);
        assert_eq!(card_column_width(CARD_GRID_BREAKPOINT, true), 430.);
        assert_eq!(card_column_width(520., false), 520.);
    }

    #[test]
    fn centered_card_grid_keeps_a_single_card_centered_in_scroll_scope() {
        let ctx = Context::default();
        for width in [700., 1200.] {
            crate::ui::offscreen_frame(
                &ctx,
                RawInput {
                    screen_rect: Some(rect(Pos2::ZERO, 0., 0., width, 500.)),
                    ..Default::default()
                },
                |ui| {
                    scroll_page(ui, "centered-card-test", |ui| {
                        let expected = ui.available_rect_before_wrap().center().x;
                        centered_card_grid(ui, 520., |ui| {
                            let (bounds, _) = ui.allocate_exact_size(
                                vec2(ui.available_width(), 40.),
                                Sense::hover(),
                            );
                            assert!((bounds.center().x - expected).abs() < 2.);
                            assert!((bounds.width() - 520.).abs() < 2.);
                        });
                    });
                },
            );
        }
    }

    #[test]
    fn shared_card_grid_stacks_without_changing_card_widths() {
        for width in [520., 1060.] {
            let ctx = Context::default();
            let mut rows = [None, None];
            let _ = crate::ui::offscreen_frame(
                &ctx,
                RawInput {
                    screen_rect: Some(rect(Pos2::ZERO, 0., 0., 1200., 500.)),
                    ..Default::default()
                },
                |ui| {
                    ui.set_width(width);
                    shared_card_columns(ui, 2, true, |ui, column| {
                        let (bounds, _) =
                            ui.allocate_exact_size(vec2(ui.available_width(), 40.), Sense::hover());
                        rows[column] = Some(bounds);
                    });
                },
            );
            let [Some(a), Some(b)] = rows else {
                panic!("both columns must render");
            };
            assert!((a.width() - b.width()).abs() < 1.);
            if width >= CARD_GRID_BREAKPOINT {
                assert!((b.left() - a.right() - CARD_COLUMN_GAP).abs() < 1.);
                assert!((a.top() - b.top()).abs() < 1.);
            } else {
                assert!((a.left() - b.left()).abs() < 1.);
                assert!(b.top() >= a.bottom());
            }
        }
    }

    #[test]
    fn card_action_row_orders_caption_and_actions_left_to_right() {
        let ctx = Context::default();
        let frame = crate::ui::offscreen_frame(
            &ctx,
            RawInput {
                screen_rect: Some(rect(Pos2::ZERO, 0., 0., 600., 400.)),
                ..Default::default()
            },
            |ui| {
                ui.set_width(472.);
                assert_eq!(
                    card_action_row(ui, Some("Gain (dB)"), &["Reset bands", "Restore preset"]),
                    None
                );
            },
        );
        let position = |label: &str| {
            frame
                .shapes
                .iter()
                .find_map(|item| match &item.shape {
                    Shape::Text(t) if t.galley.text() == label => {
                        Some(t.pos + t.galley.size() / 2.)
                    }
                    _ => None,
                })
                .expect("visible footer text")
        };
        let gain = position("Gain (dB)");
        let reset = position("Reset bands");
        let restore = position("Restore preset");
        assert!(gain.x < restore.x && restore.x < reset.x);
        assert!((gain.y - reset.y).abs() <= 2.);
        assert!((restore.y - reset.y).abs() <= 2.);
    }

    #[test]
    fn fixed_card_header_switch_precedes_the_title_at_narrow_and_wide_widths() {
        for width in [160., 520.] {
            for label in ["Volume", "Macro & Keystroke Interruption"] {
                let ctx = Context::default();
                let mut on = false;
                let center = std::cell::Cell::new(Pos2::ZERO);
                let draw = |on: &mut bool, events| {
                    crate::ui::offscreen_frame(
                        &ctx,
                        RawInput {
                            events,
                            screen_rect: Some(rect(Pos2::ZERO, 0., 0., 600., 400.)),
                            ..Default::default()
                        },
                        |ui| {
                            let mut card =
                                child(ui, rect(Pos2::ZERO, 0., 0., width, 400.), "fixed-header");
                            let slot = CardHeaderSwitch::reserve(&mut card, label, None);
                            assert!(
                                (slot.title.left() - slot.rect.right() - HEADER_SWITCH_GAP).abs()
                                    < 0.5
                            );
                            assert!(slot.rect.right() <= width);
                            center.set(slot.switch_center());
                            slot.show(&mut card, on, label);
                        },
                    )
                };
                let frame = draw(&mut on, vec![]);
                let name = uppercase(label);
                let title = frame
                    .shapes
                    .iter()
                    .find_map(|item| match &item.shape {
                        Shape::Text(t) if t.galley.text() == name => Some(t),
                        _ => None,
                    })
                    .expect("fixed title");
                let pos = center.get();
                assert!((title.pos.x - pos.x - 16. - HEADER_SWITCH_GAP).abs() < 0.5);
                draw(&mut on, vec![Event::PointerMoved(pos)]);
                for pressed in [true, false] {
                    draw(
                        &mut on,
                        vec![Event::PointerButton {
                            pos,
                            button: PointerButton::Primary,
                            pressed,
                            modifiers: Modifiers::NONE,
                        }],
                    );
                }
                assert!(on);
                assert_eq!(center.get(), pos);
            }
        }
    }

    #[test]
    fn alternate_card_header_switch_stays_before_both_titles() {
        let ctx = Context::default();
        for width in [160., 520.] {
            for (off, on) in [
                ("Sensitivity", "Sensitivity Stages"),
                ("Smart Tracking", "Asymmetric Cut-Off"),
                ("Focus", "Auto Focus"),
                ("Exposure", "Auto Exposure"),
            ] {
                crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
                    let mut card = child(ui, rect(Pos2::ZERO, 0., 0., width, 400.), "mode-header");
                    let slot = CardHeaderSwitch::reserve(&mut card, off, Some(on));
                    assert!(
                        (slot.title.left() - slot.rect.right() - HEADER_SWITCH_GAP).abs() < 0.5
                    );
                    assert_eq!(slot.rect.left(), 0.);
                    assert!(slot.title.right() <= width);
                });
            }
        }
    }

    #[test]
    fn shared_header_reserves_accessories_only_once_and_aligns_switch() {
        let ctx = Context::default();
        crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
            ui.set_width(420.);
            begin_card_header(ui);
            let left = ui.cursor().left();
            let slot = CardHeaderSwitch::reserve(ui, "A long shared card heading", None);
            assert!((slot.rect.left() - left).abs() < 0.5);
            assert!(slot.title.right() <= left + 420. - CARD_HEADER_ACCESSORIES + 0.5);
            assert_eq!(take_card_header_space(ui), 0.);
            assert_eq!(finish_card_header(ui), Some(slot.rect.center().y));
            assert_eq!(finish_card_header(ui), None);
        });
    }

    #[test]
    fn polling_status_headers_do_not_fill_vertical_space() {
        let ctx = Context::default();
        crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
            ui.set_width(520.);
            let start = ui.cursor().top();
            heading_with_live_status(
                ui,
                "Polling Rate",
                Some("Slot 1 saved rate 1000 Hz."),
                "1000 Hz now",
                "Live",
            );
            assert!(ui.cursor().top() - start < 90.);
            let start = ui.cursor().top();
            heading_with_status(ui, "Polling Rate", "Slot 1 saved rate 1000 Hz.");
            assert!(ui.cursor().top() - start < 90.);
        });
    }

    #[test]
    fn product_headings_use_catalog_casing_in_turkish() {
        let ctx = Context::default();
        Language::Turkish.activate();
        let out = crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
            product_heading(ui, "Mini Wireless");
            heading(ui, tr("Device"));
        });
        Language::English.activate();
        let drawn = |name: &str| {
            out.shapes
                .iter()
                .any(|s| matches!(&s.shape, Shape::Text(t) if t.galley.text() == name))
        };
        assert!(drawn("MINI WIRELESS"));
        assert!(drawn("CİHAZ"));
    }

    #[test]
    fn bundled_fonts_cover_all_translations_without_system_fonts() {
        let ctx = Context::default();
        ctx.set_fonts(bundled_fonts(Language::English));
        let characters: std::collections::BTreeSet<_> = Language::ALL
            .iter()
            .flat_map(|&language| language.characters())
            // Local profile and macro names can use vocabulary outside the UI.
            .chain("仕事用の必殺技 我的英雄联盟 鬥陣特攻 민준이의 사냥용".chars())
            .filter(|c| !c.is_control())
            .collect();
        crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
            ui.fonts_mut(|fonts| {
                for family in [FontFamily::Proportional, FontFamily::Monospace] {
                    // has_glyph rejects characters that share a font with
                    // the replacement character. Read the actual map.
                    let mut font = fonts.fonts.font(&family);
                    let available = font.characters();
                    let missing: String = characters
                        .iter()
                        .filter(|c| !available.contains_key(c))
                        .collect();
                    assert!(
                        missing.is_empty(),
                        "Missing glyphs in {family:?}: {missing:?}"
                    );
                }
            });
        });
    }

    #[test]
    fn shared_rail_only_edits_on_primary_pointer_input() {
        let ctx = Context::default();
        let bounds = rect(Pos2::ZERO, 20., 20., 216., 20.);
        let mut value = 0.5;
        let mut frame = |events| {
            let mut changed = false;
            crate::ui::offscreen_frame(
                &ctx,
                RawInput {
                    events,
                    ..Default::default()
                },
                |ui| changed |= rail(ui, bounds, "level", &mut value, 100., true),
            );
            (changed, value)
        };
        for button in [
            PointerButton::Secondary,
            PointerButton::Middle,
            PointerButton::Primary,
        ] {
            let [_, press, drag, release] =
                crate::ui::test_input::drag(pos2(78., 30.), pos2(178., 30.), button)
                    .map(|event| frame(vec![event]));
            if button == PointerButton::Primary {
                assert_eq!(press, (true, 0.25));
                assert_eq!(drag, (true, 0.75));
                assert_eq!(release.1, 0.75);
            } else {
                assert_eq!([press, drag, release], [(false, 0.5); 3], "{button:?}");
            }
        }
    }

    #[test]
    fn a_secondary_drag_cannot_claim_a_primary_press_elsewhere() {
        use crate::ui::test_input::{button, frame};
        let ctx = Context::default();
        let bounds = rect(Pos2::ZERO, 20., 20., 216., 20.);
        let mut value = 0.5;
        let start = pos2(78., 30.);
        let away = pos2(300., 30.);
        for event in [
            Event::PointerMoved(start),
            button(start, PointerButton::Secondary, true),
            Event::PointerMoved(away),
            button(away, PointerButton::Primary, true),
            button(away, PointerButton::Primary, false),
            button(away, PointerButton::Secondary, false),
        ] {
            frame(&ctx, 360., vec![event], |ui| {
                rail(ui, bounds, "level", &mut value, 100., true);
            });
            assert_eq!(value, 0.5);
        }
    }

    #[test]
    fn shared_mode_strip_preserves_disabled_and_explicit_reselection() {
        let ctx = Context::default();
        let bounds = Rect::from_min_size(pos2(20., 20.), vec2(472., 36.));
        let names = ["Balanced", "Performance", "Custom"];
        let first = std::cell::Cell::new(Id::NULL);
        ctx.enable_accesskit();
        let mut selected = 0;
        let cells = std::cell::RefCell::new(Vec::new());
        let clicked = std::cell::Cell::new(None);
        let draw = |selected: &mut usize, events| {
            crate::ui::offscreen_frame(
                &ctx,
                RawInput {
                    events,
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(600., 400.))),
                    ..Default::default()
                },
                |ui| {
                    *cells.borrow_mut() = segment_rects(ui, bounds, &names).unwrap();
                    first.set(ui.id().with(("locked-mode-test", 0_usize)));
                    clicked.set(segment_click(
                        ui,
                        bounds,
                        "locked-mode-test",
                        &names,
                        selected,
                        |i| i != 1,
                    ));
                },
            );
        };
        draw(&mut selected, vec![]);
        assert_eq!(clicked.get(), None);
        for (i, expected) in [(1, None), (0, Some(0)), (2, Some(2))] {
            let pos = cells.borrow()[i].center();
            draw(&mut selected, vec![Event::PointerMoved(pos)]);
            for pressed in [true, false] {
                draw(
                    &mut selected,
                    vec![Event::PointerButton {
                        pos,
                        button: PointerButton::Primary,
                        pressed,
                        modifiers: Modifiers::NONE,
                    }],
                );
            }
            assert_eq!(clicked.get(), expected);
            assert_eq!(selected, if i == 2 { 2 } else { 0 });
        }
        let activate = crate::ui::test_input::activate(first.get(), accesskit::Action::Click);
        draw(&mut selected, vec![activate]);
        assert_eq!((selected, clicked.get()), (0, Some(0)));
        ctx.memory_mut(|memory| memory.request_focus(first.get()));
        draw(&mut selected, vec![crate::ui::test_input::key(Key::Enter)]);
        assert_eq!(clicked.get(), Some(0));
    }

    #[test]
    fn narrow_mode_strip_still_accepts_an_explicit_popup_choice() {
        use crate::ui::test_input::{button, frame, label};
        let ctx = Context::default();
        let mut selected = 0;
        let mut draw = |events| {
            frame(&ctx, 240., events, |ui| {
                ui.set_width(145.);
                if let Some(i) =
                    option_strip_click(ui, &["Balanced", "Performance", "Custom"], selected)
                {
                    selected = i;
                }
            })
        };
        for name in ["Balanced", "Custom"] {
            let pos = label(&draw(vec![]), name);
            draw(vec![
                Event::PointerMoved(pos),
                button(pos, PointerButton::Primary, true),
            ]);
            draw(vec![button(pos, PointerButton::Primary, false)]);
        }
        assert_eq!(selected, 2);
    }

    #[test]
    fn every_segment_keeps_text_inside_the_selected_pill_at_display_scales() {
        let ctx = Context::default();
        configure(&ctx);
        for scale in [0.71875, 1., 1.25, 1.5, 1.75, 2., 2.5] {
            let mut input = RawInput::default();
            input
                .viewports
                .get_mut(&ViewportId::ROOT)
                .unwrap()
                .native_pixels_per_point = Some(scale);
            crate::ui::offscreen_frame(&ctx, input, |ui| {
                let groups: &[(f32, &[&str])] = &[
                    (348., &crate::device::WHEEL_MODES),
                    (177., &["Standard", "Hypershift"]),
                    (272., &["Quick Effects", "Advanced Effects"]),
                    (166., &["0%", "25%", "50%"]),
                ];
                for &(width, names) in groups {
                    let rect = Rect::from_min_size(Pos2::ZERO, vec2(width, 36.));
                    let cells = segment_rects(ui, rect, names)
                        .unwrap_or_else(|| panic!("{names:?} at {scale}"));
                    for (name, cell) in names.iter().zip(&cells) {
                        let size = ui
                            .painter()
                            .layout_no_wrap((*name).into(), FontId::proportional(14.), INK)
                            .size();
                        assert!(
                            cell.width() >= size.x + 19.99 && cell.height() >= size.y,
                            "{name} at {scale}"
                        );
                        assert!(rect.contains_rect(*cell));
                    }
                    assert!(
                        cells
                            .windows(2)
                            .all(|pair| pair[0].right() == pair[1].left())
                    );
                }
                assert!(
                    segment_rects(
                        ui,
                        rect(Pos2::ZERO, 0., 0., 110., 36.),
                        &crate::device::WHEEL_MODES
                    )
                    .is_none()
                );
            });
        }
    }

    #[test]
    fn gamer_room_workspace_expands_without_changing_other_pages() {
        let ctx = Context::default();
        for (wide, expected) in [(false, 1280.), (true, 1880.)] {
            let mut width = 0.;
            crate::ui::offscreen_frame(
                &ctx,
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(2400., 1000.))),
                    ..Default::default()
                },
                |ui| {
                    scroll_page_mode(ui, ("room-width", wide), wide, |page| {
                        width = page.max_rect().width();
                    })
                },
            );
            assert!((width - expected).abs() < 1.);
        }
    }

    #[test]
    fn resize_preserves_native_dpi_and_only_shrinks_below_workspace_width() {
        let ctx = Context::default();
        for (width, height, zoom) in [
            (1280., 910., 1.),
            (1280., 1440., 1.),
            (2560., 1440., 1.), // 3840 × 2160 at 150%
            (920., 630., 920. / 1280.),
            (3440., 1440., 1.),
            (1280., 910., 1.),
        ] {
            let mut bounds = Rect::NOTHING;
            // egui applies a requested zoom on the following frame.
            for _ in 0..3 {
                let mut input = RawInput {
                    screen_rect: Some(Rect::from_min_size(
                        Pos2::ZERO,
                        vec2(width, height) / ctx.zoom_factor(),
                    )),
                    ..Default::default()
                };
                input
                    .viewports
                    .get_mut(&ViewportId::ROOT)
                    .unwrap()
                    .native_pixels_per_point = Some(1.5);
                crate::ui::offscreen_frame(&ctx, input, |ui| {
                    fit_window(ui);
                    scroll_page(ui, "resize", |page| bounds = page.max_rect());
                });
            }
            assert!((ctx.pixels_per_point() - 1.5 * zoom).abs() < 0.001);
            assert!((bounds.width() - 1280.).abs() < 0.1);
            assert!((bounds.center().x * zoom - width * 0.5).abs() < 0.1);
        }
    }
}

/// Presentation metadata only: capability detection and backend selection belong to callers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::ui) enum FeatureBackend {
    Native,
    Software,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::ui) enum FeatureOrigin {
    Official,
    Unofficial,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::ui) enum FeatureMaturity {
    Stable,
    Beta,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::ui) enum FeaturePlatform {
    Any,
    Windows,
    #[cfg(test)]
    MacOS,
    #[cfg(test)]
    Linux,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::ui) enum FeatureDisclosure {
    Pending,
    Unsupported,
    Available {
        backend: FeatureBackend,
        maturity: FeatureMaturity,
        origin: FeatureOrigin,
        platform: FeaturePlatform,
    },
}
impl FeatureDisclosure {
    pub const NATIVE: Self = Self::native(false);
    pub const UNOFFICIAL_SOFTWARE_BETA: Self = Self::software_with_origin(false, true);
    pub const UNOFFICIAL_NATIVE_BETA: Self = Self::Available {
        backend: FeatureBackend::Native,
        maturity: FeatureMaturity::Beta,
        origin: FeatureOrigin::Unofficial,
        platform: FeaturePlatform::Any,
    };
    pub const UNOFFICIAL_WINDOWS_SOFTWARE_BETA: Self =
        Self::software_for_platform(FeaturePlatform::Windows, false, true);
    #[cfg(test)]
    pub const UNOFFICIAL_MACOS_SOFTWARE_BETA: Self =
        Self::software_for_platform(FeaturePlatform::MacOS, false, true);
    #[cfg(test)]
    pub const UNOFFICIAL_LINUX_SOFTWARE_BETA: Self =
        Self::software_for_platform(FeaturePlatform::Linux, false, true);
    pub const fn native(beta: bool) -> Self {
        Self::available(
            FeatureBackend::Native,
            FeatureOrigin::Official,
            beta,
            FeaturePlatform::Any,
        )
    }
    const fn available(
        backend: FeatureBackend,
        origin: FeatureOrigin,
        beta: bool,
        platform: FeaturePlatform,
    ) -> Self {
        Self::Available {
            backend,
            origin,
            platform,
            maturity: if beta {
                FeatureMaturity::Beta
            } else {
                FeatureMaturity::Stable
            },
        }
    }
    pub const fn software_with_origin(official: bool, beta: bool) -> Self {
        Self::software_for_platform(FeaturePlatform::Any, official, beta)
    }
    /// Platform, vendor support and maturity are independent presentation metadata.
    pub const fn software_for_platform(
        platform: FeaturePlatform,
        official: bool,
        beta: bool,
    ) -> Self {
        Self::available(
            FeatureBackend::Software,
            if official {
                FeatureOrigin::Official
            } else {
                FeatureOrigin::Unofficial
            },
            beta,
            platform,
        )
    }
    pub const fn hybrid_gaming() -> Self {
        Self::UNOFFICIAL_WINDOWS_SOFTWARE_BETA
    }
    pub const fn fly() -> Self {
        // Each desktop handles wheel input separately.
        Self::UNOFFICIAL_SOFTWARE_BETA
    }
    pub fn software_dimming(model: u16) -> Self {
        Self::software_with_origin(
            crate::catalog::scenes::adaptive::official_dimming(model),
            true,
        )
    }
    pub fn polling(p: &crate::catalog::Product) -> Self {
        if p.software_switching() {
            Self::software_with_origin(official_polling(p.model), true)
        } else {
            Self::NATIVE
        }
    }
    pub fn stages(pid: u16) -> Self {
        let Some(p) = crate::catalog::PRODUCTS.get(&pid) else {
            return Self::Pending;
        };
        if !crate::catalog::local_stages(pid) {
            return Self::Unsupported;
        }
        Self::software_with_origin(official_stages(p.model), true)
    }
    fn presentation(self) -> (bool, Option<&'static str>, bool) {
        match self {
            Self::Available {
                backend,
                maturity,
                origin,
                platform,
            } => (
                origin == FeatureOrigin::Unofficial,
                match (backend, platform) {
                    (FeatureBackend::Software, FeaturePlatform::Windows) => {
                        Some("Software-based (Windows)")
                    }
                    #[cfg(test)]
                    (FeatureBackend::Software, FeaturePlatform::MacOS) => {
                        Some("Software-based (macOS)")
                    }
                    #[cfg(test)]
                    (FeatureBackend::Software, FeaturePlatform::Linux) => {
                        Some("Software-based (Linux)")
                    }
                    (FeatureBackend::Software, FeaturePlatform::Any) => Some("Software-based"),
                    _ => None,
                },
                maturity == FeatureMaturity::Beta,
            ),
            Self::Pending | Self::Unsupported => (false, None, false),
        }
    }
    fn labels(self) -> Vec<(&'static str, Option<&'static str>)> {
        let (unofficial, software, beta) = self.presentation();
        let mut labels = Vec::new();
        if unofficial {
            labels.push(("Unofficial", Some(UNOFFICIAL_TOOLTIP)));
        }
        if software.is_none() && beta {
            labels.push(("Native feature", None));
        }
        if let Some(label) = software {
            if unofficial {
                labels.push(("·", None));
            }
            labels.push((
                label,
                Some(match label {
                    "Software-based (Windows)" => WINDOWS_SOFTWARE_TOOLTIP,
                    "Software-based (macOS)" => MACOS_SOFTWARE_TOOLTIP,
                    "Software-based (Linux)" => LINUX_SOFTWARE_TOOLTIP,
                    _ => SOFTWARE_TOOLTIP,
                }),
            ));
        }
        labels
    }
    pub fn show(self, ui: &mut Ui) {
        let (unofficial, software, beta) = self.presentation();
        if !unofficial && software.is_none() && !beta {
            return;
        }
        ui.horizontal_wrapped(|ui| self.show_inline(ui));
    }

    /// Keep the status text and badge together on a wrapping header row.
    /// At very narrow widths, individual labels can still break normally.
    pub(super) fn show_inline(self, ui: &mut Ui) {
        let labels = self.labels();
        let badge = self.presentation().2.then(|| beta_galley(ui));
        if labels.is_empty() && badge.is_none() {
            return;
        }
        let spacing = ui.spacing().item_spacing.x;
        ui.spacing_mut().item_spacing.x = 3.;
        let room = ui.available_size_before_wrap().x;
        if ui.layout().main_wrap() && room < ui.available_width() {
            let width = labels
                .iter()
                .map(|(key, _)| text_width(ui, tr(key), 11.) + 3.)
                .sum::<f32>()
                + badge.as_ref().map_or(0., |b| beta_size(b).x);
            if width > room {
                ui.end_row();
            }
        }
        for (label, tooltip) in labels {
            let response = ui.label(RichText::new(tr(label)).size(11.).color(SOFT));
            if let Some(tooltip) = tooltip {
                response.on_hover_text(tr(tooltip));
            }
        }
        if let Some(galley) = badge {
            let (rect, response) = ui.allocate_exact_size(beta_size(&galley), Sense::hover());
            paint_beta(ui, rect, galley);
            response.on_hover_text(tr(BETA_TOOLTIP));
        }
        ui.spacing_mut().item_spacing.x = spacing;
    }
    /// Fixed-height cards can’t grow a second row. Keep the full disclosure
    /// available on the badge or help target if the labels would collide.
    pub fn show_compact(self, ui: &mut Ui, at: Pos2, room: f32, id: &str) {
        if self.try_inline(ui, at, room, id) || room < 16. {
            return;
        }
        let beta = self.presentation().2;
        let mut messages = Vec::new();
        for (label, tip) in self.labels() {
            if label != "·" {
                messages.push(tr(label));
            }
            if let Some(tip) = tip {
                messages.push(tr(tip));
            }
        }
        if beta {
            messages.push(tr(BETA_TOOLTIP));
            let badge = beta_galley(ui);
            let size = beta_size(&badge);
            if size.x <= room {
                let r = Rect::from_min_size(pos2(at.x, at.y - size.y / 2.), size);
                paint_beta(ui, r, badge);
                ui.interact(r, ui.id().with((id, "beta")), Sense::hover())
                    .on_hover_text(messages.join("\n"));
                return;
            }
        }
        help(ui, at + vec2(8., 0.), &messages.join("\n"));
    }

    /// Either draw every label and tooltip or leave the row untouched.
    pub fn try_inline(self, ui: &mut Ui, at: Pos2, room: f32, id: &str) -> bool {
        let beta = self.presentation().2;
        let badge = beta_galley(ui);
        let size = beta_size(&badge);
        let labels = self.labels();
        let mut x = at.x;
        let limit = at.x + room;
        let reserve = if beta { size.x + 3. } else { 0. };
        let galleys: Vec<_> = labels
            .iter()
            .map(|(label, _)| {
                ui.painter()
                    .layout_no_wrap(tr(label).to_string(), FontId::proportional(11.), SOFT)
            })
            .collect();
        let width: f32 = galleys.iter().map(|g| g.size().x + 3.).sum();
        if x + width + reserve > limit {
            return false;
        }
        for (i, (galley, (_, tooltip))) in galleys.into_iter().zip(labels).enumerate() {
            let rect =
                Rect::from_min_size(Pos2::new(x, at.y - galley.size().y * 0.5), galley.size());
            ui.painter().galley(rect.min, galley, SOFT);
            if let Some(tooltip) = tooltip {
                ui.interact(rect, ui.id().with((id, i)), Sense::hover())
                    .on_hover_text(tr(tooltip));
            }
            x = rect.max.x + 3.;
        }
        if beta {
            let rect = Rect::from_min_size(Pos2::new(x, at.y - size.y * 0.5), size);
            paint_beta(ui, rect, badge);
            ui.interact(rect, ui.id().with((id, "beta")), Sense::hover())
                .on_hover_text(tr(BETA_TOOLTIP));
        }
        true
    }
}
// Captured vendor UI metadata establishes feature origin only, not write support.
pub(in crate::ui) fn official_polling(model: u16) -> bool {
    crate::panels::for_tab(model, "Performance")
        .iter()
        .flat_map(|p| &p.fields)
        .any(|f| f.label == "Smart Polling Rate Switcher")
}
pub(in crate::ui) fn official_stages(model: u16) -> bool {
    crate::panels::for_tab(model, "Performance")
        .iter()
        .filter(|p| p.title == "Sensitivity")
        .flat_map(|p| &p.fields)
        .any(|f| f.label == "Sensitivity Stages")
}
pub(super) const UNOFFICIAL_TOOLTIP: &str =
    "This feature is provided by UnSynapsed and is not officially supported by Razer.";
pub(super) const SOFTWARE_TOOLTIP: &str = "Runs locally while UnSynapsed is open.";
const WINDOWS_SOFTWARE_TOOLTIP: &str =
    "This feature is implemented in software and is available on Windows only.";
const MACOS_SOFTWARE_TOOLTIP: &str =
    "This feature is implemented in software and is available on macOS only.";
const LINUX_SOFTWARE_TOOLTIP: &str =
    "This feature is implemented in software and is available on Linux only.";
pub(super) const BETA_TOOLTIP: &str = "Experimental feature. Behavior may vary by device.";

const BETA_INK: Color32 = Color32::from_rgb(223, 187, 98);
pub(super) fn beta_galley(ui: &Ui) -> std::sync::Arc<Galley> {
    ui.painter()
        .layout_no_wrap(tr("BETA").to_string(), FontId::proportional(10.), BETA_INK)
}
pub(super) fn beta_size(galley: &Galley) -> Vec2 {
    galley.size() + vec2(10., 4.)
}
pub(super) fn paint_beta(ui: &Ui, rect: Rect, galley: std::sync::Arc<Galley>) {
    ui.painter()
        .rect_filled(rect, 3., Color32::from_rgb(48, 41, 28));
    ui.painter().rect_stroke(
        rect,
        3.,
        Stroke::new(1., Color32::from_rgb(139, 113, 57)),
        StrokeKind::Inside,
    );
    ui.painter()
        .galley(rect.center() - galley.size() * 0.5, galley, BETA_INK);
}

#[cfg(test)]
#[test]
fn lighting_disclosure_survives_a_language_change() {
    let ctx = Context::default();
    let saved = Language::current();
    let mut displayed = false;
    for (language, force) in [(Language::English, Some(true)), (Language::Japanese, None)] {
        language.activate();
        super::offscreen_frame(&ctx, Default::default(), |ui| {
            displayed = false;
            expandable_subcard(ui, "Individual zone controls", force, |_| displayed = true);
        });
    }
    saved.activate();
    assert!(displayed);
}

#[cfg(test)]
mod feature_disclosure_tests {
    use super::FeatureDisclosure;

    #[test]
    fn backend_and_maturity_are_independent() {
        for beta in [false, true] {
            assert_eq!(
                FeatureDisclosure::native(beta).presentation(),
                (false, None, beta)
            );
            assert_eq!(
                FeatureDisclosure::software_with_origin(false, beta).presentation(),
                (true, Some("Software-based"), beta)
            );
        }
    }

    #[test]
    fn official_software_does_not_claim_unofficial_origin() {
        for beta in [false, true] {
            let disclosure = FeatureDisclosure::software_with_origin(true, beta);
            assert_eq!(
                disclosure.presentation(),
                (false, Some("Software-based"), beta)
            );
            assert_eq!(disclosure.labels().len(), 1);
            assert!(
                disclosure
                    .labels()
                    .iter()
                    .all(|(label, _)| *label != "Unofficial")
            );
        }
    }

    #[test]
    fn platform_origin_and_maturity_are_independent() {
        use super::FeaturePlatform;
        for (platform, label) in [
            (FeaturePlatform::Any, "Software-based"),
            (FeaturePlatform::Windows, "Software-based (Windows)"),
            (FeaturePlatform::MacOS, "Software-based (macOS)"),
            (FeaturePlatform::Linux, "Software-based (Linux)"),
        ] {
            for official in [false, true] {
                for beta in [false, true] {
                    let disclosure =
                        FeatureDisclosure::software_for_platform(platform, official, beta);
                    assert_eq!(disclosure.presentation(), (!official, Some(label), beta));
                    let labels = disclosure.labels();
                    assert_eq!(labels.len(), if official { 1 } else { 3 });
                    assert_eq!(labels.last().unwrap().0, label);
                    assert!(labels.last().unwrap().1.is_some());
                }
            }
        }
    }
    #[test]
    fn no_labels_or_space_for_unavailable_features() {
        for item in [
            FeatureDisclosure::Unsupported,
            FeatureDisclosure::Pending,
            FeatureDisclosure::NATIVE,
        ] {
            assert!(item.labels().is_empty());
            assert!(!item.presentation().2);
        }
    }

    #[test]
    fn existing_special_disclosures_keep_their_labels() {
        assert_eq!(
            FeatureDisclosure::UNOFFICIAL_NATIVE_BETA.presentation(),
            (true, None, true)
        );
        assert_eq!(
            FeatureDisclosure::UNOFFICIAL_WINDOWS_SOFTWARE_BETA.presentation(),
            (true, Some("Software-based (Windows)"), true)
        );
        assert_eq!(
            FeatureDisclosure::UNOFFICIAL_MACOS_SOFTWARE_BETA.presentation(),
            (true, Some("Software-based (macOS)"), true)
        );
        assert_eq!(
            FeatureDisclosure::UNOFFICIAL_LINUX_SOFTWARE_BETA.presentation(),
            (true, Some("Software-based (Linux)"), true)
        );
    }

    #[test]
    fn fly_and_dimming_disclosures_are_consistent() {
        assert_eq!(
            FeatureDisclosure::fly().presentation(),
            (true, Some("Software-based"), true)
        );
        for p in crate::catalog::PRODUCTS.values() {
            assert_eq!(
                FeatureDisclosure::software_dimming(p.model).presentation(),
                (
                    !crate::catalog::scenes::adaptive::official_dimming(p.model),
                    Some("Software-based"),
                    true
                )
            );
        }
    }

    #[test]
    fn existing_fallback_keeps_beta_disclosure() {
        assert_eq!(
            FeatureDisclosure::UNOFFICIAL_SOFTWARE_BETA.presentation(),
            (true, Some("Software-based"), true)
        );
        assert_eq!(
            FeatureDisclosure::NATIVE.presentation(),
            (false, None, false)
        );
    }

    #[test]
    fn catalog_origin_is_independent_of_stage_backend() {
        assert!(super::official_stages(203));
        assert!(!super::official_stages(0));
        assert!(!super::official_polling(0));
        for p in crate::catalog::PRODUCTS
            .values()
            .filter(|p| crate::catalog::local_stages(p.pid))
        {
            assert_eq!(
                FeatureDisclosure::stages(p.pid).presentation(),
                (
                    !super::official_stages(p.model),
                    Some("Software-based"),
                    true
                )
            );
        }
    }

    #[test]
    fn unresolved_and_unsupported_do_not_claim_a_backend() {
        assert_eq!(
            FeatureDisclosure::Pending.presentation(),
            (false, None, false)
        );
        assert_eq!(
            FeatureDisclosure::Unsupported.presentation(),
            (false, None, false)
        );
    }
}
