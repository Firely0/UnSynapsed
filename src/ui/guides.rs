//! In-app tutorials operate on the layout and preview data. They never
//! create a draft, start a recording or change a connected device.
use super::*;
use crate::catalog::advanced::Points;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Topic {
    Macro,
    Dynamic,
    Pod,
}
impl Topic {
    pub fn key(self) -> &'static str {
        match self {
            Self::Macro => "macro",
            Self::Dynamic => "dynamic",
            Self::Pod => "control-pod",
        }
    }
    fn page(self) -> Screen {
        match self {
            Self::Macro => Screen::Macro,
            Self::Dynamic | Self::Pod => Screen::Product,
        }
    }
    fn steps(self) -> &'static [(&'static str, &'static str)] {
        match self {
            Self::Macro => &[
                (
                    "NEW MACRO",
                    "Start a new macro or choose one from the list. Use the … menu to rename it, duplicate it or bring in an existing macro.",
                ),
                (
                    "RECORD",
                    "Select Record to capture a sequence. Open the arrow beside it to set a countdown, delays, mouse tracking and the recording shortcut. Press Escape to stop.",
                ),
                (
                    "ADD ACTIONS",
                    "Click an action to insert it after the selected row. Drag it to a gap to choose an exact position. Choose Loop to wrap a selection and edit the repeat count on the right.",
                ),
                (
                    "SAVE AND ASSIGN",
                    "Save keeps a local copy. Open Key Binds to choose a device, profile, button and playback mode. Review any upload before storing it onboard.",
                ),
            ],
            Self::Pod => &[
                (
                    "Control Pod Modes",
                    "In Command mode the Pod controls apps and devices on this computer. In Audio mode it controls linked speaker systems directly. The indicator shows green for USB audio or blue for Bluetooth audio.",
                ),
                (
                    "Toggling Between Modes",
                    "Triple-press the Source button to switch between Command mode and Audio mode. The Pod tries to reconnect to its paired device or a linked speaker.",
                ),
                (
                    "Pair with a New Device",
                    "Disconnect the old Bluetooth connection first. In Command mode, hold Source for 4 seconds until the indicator flashes magenta. Pair the Pod in Bluetooth settings. A solid magenta light confirms the connection.",
                ),
            ],
            Self::Dynamic => &[
                (
                    "CLASSIC",
                    "Sensitivity rises gradually with movement speed. Move over the graph to see the multiplier applied to your current DPI.",
                ),
                (
                    "NATURAL",
                    "Sensitivity rises quickly at first, then levels off. Fast motions reach the same limit.",
                ),
                (
                    "JUMP",
                    "Slow movements keep the original DPI. A quick flick crosses the steep part of the curve and raises the sensitivity.",
                ),
                (
                    "CUSTOM",
                    "Try dragging a point in this preview. In Advanced, select Custom, choose a starting curve and adjust its five points. The horizontal axis shows movement speed in inches per second.",
                ),
            ],
        }
    }
}

pub(super) struct Guide {
    topic: Topic,
    step: usize,
    custom: Points,
    probe: f32,
}
#[test]
fn the_custom_preview_follows_primary_drags() {
    crate::ui::test_input::assert_primary_drag(
        Points::preset(0),
        5.,
        vec2(0., -24.),
        |ui, points| {
            let mut g = Guide::new(Topic::Dynamic);
            g.step = 3;
            g.custom = *points;
            g.graph(ui);
            *points = g.custom;
        },
    );
}

impl Guide {
    fn new(topic: Topic) -> Self {
        Self {
            topic,
            step: 0,
            custom: Points::preset(0),
            probe: 25.,
        }
    }
    fn highlight(&self, screen: Rect) -> Option<Rect> {
        if self.topic != Topic::Macro {
            return None;
        }
        let o = workspace_rect(screen).min + vec2(88., 146.);
        let b = match self.step {
            0 => rect(screen.min, 324., 86., 91., 30.),
            1 => rect(o, 500., 14., 122., 26.),
            2 => rect(
                o,
                0.,
                0.,
                250.,
                (screen.height() - o.y - 8.).clamp(36., 490.),
            ),
            _ => rect(o, 740., 14., 100., 26.),
        };
        Some(b.expand(4.).intersect(screen))
    }
    fn graph(&mut self, ui: &mut Ui) {
        let custom = self.step == 3;
        let points = if custom {
            self.custom
        } else {
            Points::preset(self.step as u8)
        };
        let (b, r) = ui.allocate_exact_size(vec2(ui.available_width(), 188.), Sense::hover());
        ui.painter().rect_filled(b, 3, PANEL);
        let area = Rect::from_min_max(b.min + vec2(44., 19.), b.max - vec2(24., 32.));
        let pos = |x: f32, y: f32| {
            pos2(
                area.left() + area.width() * x / 100.,
                area.bottom() - area.height() * (y - 1.) / 0.6,
            )
        };
        for n in 0..=4 {
            let x = n as f32 * 25.;
            line(ui, pos(x, 1.), pos(x, 1.6), EDGE);
            text(
                ui,
                pos(x, 1.) + vec2(0., 13.),
                Align2::CENTER_CENTER,
                (x as u8).to_string(),
                12.,
                SOFT,
            );
        }
        for y in [1., 1.2, 1.4, 1.6] {
            line(ui, pos(0., y), pos(100., y), EDGE);
            text(
                ui,
                pos(0., y) - vec2(5., 0.),
                Align2::RIGHT_CENTER,
                format!("{y:.1}×"),
                12.,
                SOFT,
            );
        }
        let ratio = points.interpolator();
        let curve = (0..=200)
            .map(|i| {
                let x = f64::from(i) / 2.;
                pos(x as f32, ratio(x) as f32)
            })
            .collect();
        ui.painter().add(Shape::line(curve, Stroke::new(2., GREEN)));
        if let Some(p) = r.hover_pos() {
            self.probe = ((p.x - area.left()) / area.width() * 100.).clamp(0., 100.);
        }
        if custom {
            let mut handles = points.handles();
            for i in 0..5 {
                let [x, y] = handles[i];
                let p = pos(x as f32, y as f32);
                let response = ui.interact(
                    Rect::from_center_size(p, Vec2::splat(18.)),
                    ui.id().with(("guide-point", i)),
                    Sense::drag(),
                );
                ui.painter()
                    .circle_filled(p, 5., if response.hovered() { INK } else { GREEN });
                if let Some(at) = primary_drag_position(&response) {
                    let x = if i == 0 {
                        0.
                    } else {
                        let lo = handles[i - 1][0] + 1.;
                        let hi = handles.get(i + 1).map_or(100., |h| h[0] - 1.);
                        (f64::from((at.x - area.left()) / area.width()) * 100.).clamp(lo, hi)
                    };
                    let y =
                        1. + f64::from((area.bottom() - at.y) / area.height()).clamp(0., 1.) * 0.6;
                    handles[i] = [x, y];
                    if let Ok(next) = Points::new(handles) {
                        self.custom = next;
                        self.probe = x as f32;
                    }
                }
            }
        }
        let y = ratio(f64::from(self.probe)) as f32;
        let p = pos(self.probe, y);
        line(ui, pos(self.probe, 1.), p, INK);
        ui.painter().circle_filled(p, 4., INK);
        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new(trf!(
                    "{0} IPS   ·   {1}×",
                    format_args!("{:.0}", self.probe),
                    format_args!("{y:.2}")
                ))
                .color(GREEN),
            );
            caption(ui, tr("Preview only"));
            if custom && small(ui, tr("Reset curve")).clicked() {
                self.custom = Points::preset(0);
            }
        });
    }
    fn show(&mut self, ctx: &Context) -> bool {
        let screen = ctx.content_rect();
        let id = Id::new(("guide", self.topic.key()));
        let spot = self.highlight(screen);
        let center = match self.topic {
            Topic::Macro => vec2(if self.step == 2 { 110. } else { 0. }, 50.),
            Topic::Dynamic | Topic::Pod => Vec2::ZERO,
        };
        let steps = self.topic.steps();
        let (title, desc) = steps[self.step];
        let mut done = false;
        let m = Modal::new(id)
            .area(Modal::default_area(id).anchor(Align2::CENTER_CENTER, center))
            .backdrop_color(Color32::from_black_alpha(126))
            .show(ctx, |ui| {
                ui.set_width((screen.width() - 48.).clamp(250., 465.));
                if let Some(b) = spot {
                    let paint = ui.painter().with_clip_rect(screen);
                    paint.rect_stroke(b, 4, Stroke::new(1.5, GREEN), StrokeKind::Inside);
                }
                ui.add_space(8.);
                heading(ui, tr(title));
                ScrollArea::vertical()
                    .max_height((screen.height() - 182.).max(120.))
                    .show(ui, |ui| {
                        if self.topic == Topic::Dynamic {
                            self.graph(ui);
                            ui.add_space(8.);
                        }
                        ui.label(tr(desc));
                    });
                ui.add_space(14.);
                ui.horizontal(|ui| {
                    if command(ui, tr("Skip")).clicked() {
                        done = true;
                    }
                    ui.add_space(14.);
                    for i in 0..steps.len() {
                        let (b, res) = ui.allocate_exact_size(vec2(12., 18.), Sense::click());
                        if res.clicked() {
                            self.step = i;
                        }
                        ui.painter().circle_filled(
                            b.center(),
                            3.5,
                            if i == self.step { GREEN } else { EDGE },
                        );
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let last = self.step + 1 == steps.len();
                        if primary(ui, if last { tr("Done") } else { tr("Next") }, true) {
                            if last {
                                done = true;
                            } else {
                                self.step += 1;
                            }
                        }
                        if self.step > 0 && command(ui, tr("Back")).clicked() {
                            self.step -= 1;
                        }
                    });
                });
                ui.add_space(6.);
            });
        done || m.should_close()
    }
}

impl App {
    pub(super) fn open_tutorial(&mut self, topic: Topic) {
        self.desk.guide = Some(Guide::new(topic));
    }
    pub(super) fn tutorial(&mut self, ctx: &Context) {
        let Some(mut g) = self.desk.guide.take() else {
            return;
        };
        if g.topic.page() != self.page {
            return;
        }
        if self.desk.message.is_some()
            || self.confirmation.is_some()
            || self.onboard.is_some()
            || self.profile_removal.is_some()
            || self.profile_name.is_some()
            || self.updates.modal()
            || self.import_modal()
            || self.editor.loading
            || self.macro_update_open()
            || self.closing
        {
            return;
        }
        if g.show(ctx) {
            self.complete_tutorial(g.topic);
        } else {
            self.desk.guide = Some(g);
        }
    }
}
