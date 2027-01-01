//! One immutable Studio sample behind the normal hardware review. A
//! device or profile read, choosing the scene and scrubbing all stay local.
use super::*;
use crate::{
    catalog::{quick_lighting::matrix::still::Still, units::Unit},
    studio::Timeline,
};

const TITLE: &str = "Still picture from Studio";
const INTRO: &str = "Save a Studio timeline with lights selected on this device. Choose a frame to send once. Live inputs and automatic restore are unavailable.";

pub(in crate::ui) fn draw_still(ui: &mut Ui, still: &Still) {
    let width = ui.available_width().clamp(1., 460.);
    let mut extent = vec2(1., 1.);
    for ([x, y, w, h], _) in still.preview() {
        extent.x = extent.x.max(x as f32 + w as f32 * 0.5);
        extent.y = extent.y.max(y as f32 + h as f32 * 0.5);
    }
    let scale = (width / extent.x).min(140. / extent.y);
    let size = extent * scale;
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    if ui.is_rect_visible(rect) {
        ui.painter().rect_filled(rect, 3., Color32::BLACK);
        for ([x, y, w, h], [r, g, b]) in still.preview() {
            let bounds = Rect::from_center_size(
                rect.min + vec2(x as f32, y as f32) * scale,
                vec2(w as f32, h as f32) * scale,
            );
            ui.painter()
                .rect_filled(bounds, 1., Color32::from_rgb(r, g, b));
            ui.painter()
                .rect_stroke(bounds, 1., Stroke::new(0.5, EDGE), StrokeKind::Inside);
        }
    }
}

fn picker(
    ui: &mut Ui,
    unit: Unit,
    actual: &[(Control, Value)],
    timelines: &BTreeMap<String, Timeline>,
    choice: &mut Option<(String, u32)>,
    ready: bool,
) -> Option<Plan> {
    let available = |scene: &Timeline| Still::layout(unit.pid, scene).is_some();
    if choice
        .as_ref()
        .is_some_and(|(name, _)| !timelines.get(name).is_some_and(available))
    {
        *choice = None;
    }
    if !timelines.values().any(available) {
        return None;
    }
    ui.label(tr("Timeline"));
    ComboBox::from_id_salt(("studio-still", unit.pid))
        .selected_text(
            choice
                .as_ref()
                .map_or(tr("Select"), |(name, _)| name.as_str()),
        )
        .width(ui.available_width().min(320.))
        .truncate()
        .show_ui(ui, |ui| {
            for (name, _) in timelines.iter().filter(|(_, t)| available(t)) {
                if ui
                    .selectable_label(choice.as_ref().is_some_and(|(n, _)| n == name), name)
                    .clicked()
                {
                    *choice = Some((name.clone(), 0));
                }
            }
        });
    let (name, ms) = choice.as_mut()?;
    let scene = timelines.get(name)?;
    let end = scene.length.saturating_sub(1);
    *ms = (*ms).min(end);
    ui.horizontal_wrapped(|ui| {
        ui.label(tr("Position"));
        ui.add(numeric_slider(ms, 0..=end, |field| field.suffix(" ms")));
    });
    match Still::render(unit, actual, scene, *ms) {
        Ok(still) => {
            draw_still(ui, &still);
            primary(ui, tr("Review"), ready).then(|| still.review())
        }
        Err(e) => {
            caption(ui, notice(e.to_string()));
            None
        }
    }
}

impl App {
    pub(super) fn still_unit(&self, pid: u16) -> Option<Unit> {
        let unit = self.hardware.lighting_arrival(pid)?;
        (unit.pid == pid
            && !self.catalog_preview(pid)
            && self.hardware.allows_lighting(pid)
            && self
                .hardware
                .connected
                .iter()
                .filter(|&&p| p == pid)
                .count()
                == 1
            && !self.hardware.radios.contains_key(&pid)
            && self
                .devices
                .current
                .is_none_or(|(active, _)| active == unit))
        .then_some(unit)
    }

    pub(in crate::ui::product_page::settings) fn still_lighting(&mut self, ui: &mut Ui, pid: u16) {
        CollapsingHeader::new(tr(TITLE))
            .id_salt(("still-controls", pid))
            .show(ui, |ui| {
                crate::ui::style::FeatureDisclosure::UNOFFICIAL_NATIVE_BETA.show(ui);
                caption(ui, tr(INTRO));
                if command(ui, tr("Open Studio")).clicked() {
                    self.open_studio(Output::Product(pid));
                    return;
                }
                let Some(unit) = self.still_unit(pid) else {
                    caption(ui, tr("Preview only"));
                    return;
                };
                let actual = self.live_rows(pid);
                let mut choice = self.product.still_choice.take();
                if let Some(plan) = picker(
                    ui,
                    unit,
                    &actual,
                    self.timelines(),
                    &mut choice,
                    self.pending.is_none() && self.confirmation.is_none(),
                ) {
                    self.confirmation = Some(Job::QuickLighting(plan));
                }
                self.product.still_choice = choice;
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        i18n::Language,
        studio::{
            Kind, Layer,
            layout::{self, Selection},
        },
        ui::offscreen_frame,
    };

    fn saved(pid: u16) -> Timeline {
        let mut layer = Layer::new(Kind::Static, 4000);
        let (layout, board) = layout::design::variants(pid)
            .find(|(id, _)| match pid {
                0x0221 => *id == 12,
                0x0216 => *id != 12,
                _ => true,
            })
            .unwrap();
        layer.target = Some(Output::Product(pid));
        layer.pixels = Some(Selection {
            layout,
            cells: board.all(),
        });
        layer.stops = [(0, [40, 60, 80]), (1000, [40, 60, 80])].into();
        Timeline {
            layers: vec![layer],
            level: 50,
            ..Default::default()
        }
    }
    fn rows(pid: u16) -> Vec<(Control, Value)> {
        PRODUCTS[&pid]
            .controls
            .iter()
            .filter(|c| {
                matches!(
                    c,
                    Control::Brightness {
                        extended: false,
                        ..
                    } | Control::BladeBrightness
                )
            })
            .map(|&c| (c, Value::Brightness(90)))
            .collect()
    }
    #[test]
    fn review_is_local_translated_and_bounded_on_narrow_devices() {
        let old = Language::current();
        let ctx = Context::default();
        ctx.set_pixels_per_point(1.5);
        let pid = 0x203;
        let unit = Unit::new(pid, b"keyboard", 3);
        let actual = rows(pid);
        let saved = BTreeMap::from([("Save".to_string(), saved(pid))]);
        let plan = Still::render(unit, &actual, &saved["Save"], 3999)
            .unwrap()
            .review();
        for &language in Language::ALL {
            language.activate();
            crate::ui::configure_fonts(&ctx);
            let mut choice = Some(("Save".into(), 4000));
            let review = crate::ui::hardware::review(plan.confirmation());
            let frame = offscreen_frame(
                &ctx,
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(300., 1710.))),
                    ..Default::default()
                },
                |ui| {
                    ui.set_width(244.);
                    ui.label(tr(TITLE));
                    caption(ui, tr(INTRO));
                    assert!(picker(ui, unit, &actual, &saved, &mut choice, true).is_none());
                    draw_still(ui, plan.picture().unwrap());
                    ui.label(&review);
                },
            );
            assert_eq!(choice.as_ref().unwrap().1, 3999);
            let labels = frame
                .shapes
                .iter()
                .filter_map(|s| match &s.shape {
                    Shape::Text(t) => Some(&t.galley),
                    _ => None,
                })
                .collect::<Vec<_>>();
            for text in [
                tr(TITLE),
                tr(INTRO),
                tr("Position"),
                tr("Review"),
                "Save",
                tr(
                    "Send this frame once. Check the lights on the device. Apply a Quick Effect to change them again.",
                ),
            ] {
                assert!(
                    labels.iter().any(|t| t.text().contains(text)),
                    "{language:?} {text}"
                );
            }
            if language == Language::German {
                assert!(review.contains("Standbild aus Studio"));
                assert!(!review.contains("Send this frame"));
            }
            assert!(review.contains("BlackWidow Chroma (1532:0203)"));
            for text in labels {
                assert!(
                    text.size().x <= 246.,
                    "{language:?} {:?} {}",
                    text.size(),
                    text.text()
                );
            }
        }
        old.activate();
    }

    #[test]
    fn offers_only_one_owned_arrival_and_never_a_scene_or_receiver_route() {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        let mut count = 0;
        for p in PRODUCTS
            .values()
            .filter(|p| matrix::still::supported(p.pid))
        {
            count += 1;
            let pid = p.pid;
            let unit = Unit::new(pid, b"direct", 1);
            app.hardware.arrivals = [(pid, unit)].into();
            app.hardware.connected = vec![pid];
            assert_eq!(app.still_unit(pid), Some(unit));
            let scene = saved(pid);
            assert!(
                Still::render(unit, &rows(pid), &scene, 0).is_ok(),
                "{pid:04X}"
            );
            assert!(!crate::catalog::scenes::candidate(pid));
            app.devices.current = Some((Unit::new(pid, b"direct", 2), 1));
            assert!(app.still_unit(pid).is_none());
            app.devices.current = None;
            app.hardware.connected.push(pid);
            assert!(app.still_unit(pid).is_none());
            app.hardware.connected.pop();
            app.hardware.radios.insert(pid, 0xbbb);
            assert!(app.still_unit(pid).is_none());
            app.hardware.radios.clear();
            app.hardware.lighting_disabled = true;
            assert!(app.still_unit(pid).is_none());
            app.hardware.lighting_disabled = false;
            app.hardware.arrivals.clear();
            assert!(app.still_unit(pid).is_none());
            assert!(app.pending.is_none() && app.confirmation.is_none());
        }
        assert_eq!(count, 10);
    }
}
