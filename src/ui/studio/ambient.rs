//! User-started screen effects only. The editor holds percentages and
//! physical output selections, never a screen image, permission or frame.
use super::*;
use crate::studio::{
    ambient::Rate,
    quick::{Area, SIZE_KEYS},
};

// Paint the monitor and its sampled area instead of relying on font glyphs.
fn screen_region_icon(ui: &mut Ui, selected: bool, label: &str, region: [i32; 4]) -> bool {
    let (bounds, response) = ui.allocate_exact_size(vec2(42., 34.), Sense::click());
    let response = response.on_hover_text(tr(label));
    let painter = ui.painter();
    let fg = if selected {
        GREEN
    } else {
        ui.visuals().text_color()
    };
    if selected || response.hovered() || response.has_focus() {
        painter.rect_filled(
            bounds,
            3.,
            if selected {
                GREEN.gamma_multiply(0.18)
            } else {
                Color32::from_gray(55)
            },
        );
        painter.rect_stroke(
            bounds,
            3.,
            Stroke::new(1., if selected { GREEN } else { fg }),
            StrokeKind::Inside,
        );
    }
    let screen = Rect::from_center_size(bounds.center() - vec2(0., 2.), vec2(30., 20.));
    painter.rect_stroke(screen, 1., Stroke::new(1., fg), StrokeKind::Inside);
    let inner = screen.shrink(3.);
    let point = |i: usize| {
        inner.left_top() + inner.size() * vec2(region[i] as f32 / 100., region[i + 1] as f32 / 100.)
    };
    painter.rect_filled(Rect::from_two_pos(point(0), point(2)), 0., fg);
    let foot = screen.center_bottom();
    painter.line_segment([foot, foot + vec2(0., 4.)], Stroke::new(1., fg));
    painter.line_segment(
        [foot + vec2(-5., 4.), foot + vec2(5., 4.)],
        Stroke::new(1., fg),
    );
    response.clicked()
}

pub(in crate::ui) fn screen_region(ui: &mut Ui, selection: &mut [i32; 4]) {
    screen_region_sized(ui, selection, 208.);
}

fn screen_region_sized(ui: &mut Ui, selection: &mut [i32; 4], max_width: f32) {
    ui.label(tr("Screen region"));
    let mut rect = *selection;
    ui.horizontal_wrapped(|ui| {
        for (label, region) in [
            ("Full screen", [0, 0, 100, 100]),
            ("Left half", [0, 0, 50, 100]),
            ("Top half", [0, 0, 100, 50]),
            ("Right half", [50, 0, 100, 100]),
            ("Bottom half", [0, 50, 100, 100]),
            ("Center", [25, 25, 75, 75]),
        ] {
            if screen_region_icon(ui, rect == region, label, region) {
                rect = region;
            }
        }
    });
    ui.horizontal_wrapped(|ui| {
        for (i, label) in SIZE_KEYS.iter().enumerate() {
            ui.label(tr(label));
            let range = if i < 2 {
                0..=(rect[i + 2] - 1).max(0)
            } else {
                (rect[i - 2] + 1).min(100)..=100
            };
            ui.add(DragValue::new(&mut rect[i]).range(range).suffix("%"));
        }
    });
    let width = ui.available_width().min(max_width).max(1.);
    let height = if max_width == 208. {
        112.
    } else {
        width * 9. / 16.
    };
    let (r, response) = ui.allocate_exact_size(vec2(width, height), Sense::drag());
    let response = response.on_hover_cursor(CursorIcon::Crosshair);
    ui.painter().rect_filled(r, 3., Color32::from_gray(47));
    if response.dragged()
        && let Some(start) = ui.input(|i| i.pointer.press_origin())
        && let Some(end) = response.interact_pointer_pos()
    {
        let relative = |p| ((r.clamp(p) - r.min) / r.size()) * 100.;
        let (a, b) = (relative(start), relative(end));
        let lower = a.min(b).min(Vec2::splat(99.));
        let upper = a.max(b);
        for i in 0..2 {
            rect[i] = lower[i].floor() as i32;
            rect[i + 2] = (upper[i].ceil() as i32).clamp(rect[i] + 1, 100);
        }
    }
    let pos =
        |i: usize| r.left_top() + r.size() * vec2(rect[i] as f32 * 0.01, rect[i + 1] as f32 * 0.01);
    let area = Rect::from_two_pos(pos(0), pos(2));
    ui.painter()
        .rect_filled(area, 2., GREEN.gamma_multiply(0.22));
    ui.painter()
        .rect_stroke(area, 2., Stroke::new(1., GREEN), StrokeKind::Inside);
    *selection = rect;
}

pub(super) struct Controls {
    checked: BTreeMap<Output, Unit>,
    area: [i32; 4],
    spatial: bool,
    rate: Rate,
}
impl Default for Controls {
    fn default() -> Self {
        Self {
            checked: BTreeMap::new(),
            area: [0, 0, 100, 100],
            spatial: true,
            rate: Rate::default(),
        }
    }
}

pub(in crate::ui) fn ambient_notice(wayland: bool) -> &'static str {
    if wayland {
        tr(
            "On Wayland, choose one monitor for all Ambient effects, including in the tray. UnSynapsed uses only average colors and saves no images or permissions.",
        )
    } else {
        tr(
            "Ambient samples the selected area of your primary display while running, including in the tray. Only average colors are used. No images are saved.",
        )
    }
}

impl Controls {
    fn draw(
        &mut self,
        ui: &mut Ui,
        choices: &BTreeMap<Output, (Unit, usize)>,
        ready: bool,
        wayland: bool,
        mut thumbnail: impl FnMut(&mut Ui, Output),
    ) -> bool {
        self.checked.retain(|target, unit| {
            choices
                .get(target)
                .is_some_and(|(current, _)| current == unit)
        });
        if ui.available_width() >= 760. {
            ui.columns(2, |columns| {
                self.device_controls(&mut columns[0], choices, &mut thumbnail);
                self.region_controls(&mut columns[1]);
            });
        } else {
            self.device_controls(ui, choices, &mut thumbnail);
            ui.separator();
            self.region_controls(ui);
        }
        ui.separator();
        caption(ui, ambient_notice(wayland));
        primary(ui, tr("Start Ambient"), ready && !self.checked.is_empty())
    }

    fn device_controls(
        &mut self,
        ui: &mut Ui,
        choices: &BTreeMap<Output, (Unit, usize)>,
        thumbnail: &mut impl FnMut(&mut Ui, Output),
    ) {
        ui.label(RichText::new(tr("Devices")).strong());
        ui.horizontal_wrapped(|ui| {
            if command(ui, tr("Select all")).clicked() {
                self.checked = choices.iter().map(|(&t, &(unit, _))| (t, unit)).collect();
            }
            if command(ui, tr("Deselect all")).clicked() {
                self.checked.clear();
            }
        });
        for (&target, &(unit, lights)) in choices {
            let mut enabled = self.checked.contains_key(&target);
            ui.push_id(target, |ui| {
                let width = ui.available_width().max(1.);
                if width >= 240. {
                    let (row, _) = ui.allocate_exact_size(vec2(width, 46.), Sense::hover());
                    let image = Rect::from_min_size(row.min + vec2(0., 3.), vec2(40., 40.));
                    thumbnail(&mut child(ui, image, "photo"), target);
                    let (name, status) = (
                        Rect::from_min_max(
                            row.min + vec2(48., 0.),
                            pos2(row.right() - 96., row.bottom()),
                        ),
                        Rect::from_min_max(pos2(row.right() - 90., row.top()), row.max),
                    );
                    let mut name_ui = child(ui, name, "name");
                    // A sized checkbox centers the entire label in its rectangle.
                    // Keep the checkbox adjacent to the actual device thumbnail.
                    if name_ui
                        .with_layout(Layout::left_to_right(Align::Center), |ui| {
                            ui.checkbox(&mut enabled, output_name(target))
                        })
                        .inner
                        .changed()
                    {
                        if enabled {
                            self.checked.insert(target, unit);
                        } else {
                            self.checked.remove(&target);
                        }
                    }
                    let label = if lights == 0 {
                        tr("Zones").to_owned()
                    } else {
                        format!("{} · {lights}", tr("LEDs"))
                    };
                    fit_label(ui, status, Align::Max, &label, 12., SOFT);
                } else {
                    ui.horizontal_wrapped(|ui| {
                        thumbnail(ui, target);
                        if ui.checkbox(&mut enabled, output_name(target)).changed() {
                            if enabled {
                                self.checked.insert(target, unit);
                            } else {
                                self.checked.remove(&target);
                            }
                        }
                        if lights == 0 {
                            ui.weak(tr("Zones"));
                        } else {
                            ui.weak(format!("{} · {lights}", tr("LEDs")));
                        }
                    });
                }
            });
        }
        ui.add_space(8.);
        ui.horizontal_wrapped(|ui| {
            ui.selectable_value(&mut self.spatial, true, tr("Map colors to LEDs"));
            ui.selectable_value(&mut self.spatial, false, tr("One color"));
        });
        if self.spatial {
            caption(
                ui,
                tr("Use Move to arrange the devices. Devices limited to zones show one color."),
            );
        }
    }

    fn region_controls(&mut self, ui: &mut Ui) {
        screen_region_sized(ui, &mut self.area, 420.);
        ui.horizontal_wrapped(|ui| {
            ui.label(tr("Refresh Rate"));
            for rate in [Rate::Two, Rate::Five, Rate::Ten] {
                ui.selectable_value(&mut self.rate, rate, trf!("Up to {0} fps", rate.fps()));
            }
        });
    }
}

impl App {
    pub(in crate::ui) fn studio_ambient(
        &mut self,
        ui: &mut Ui,
        positions: &BTreeMap<Output, [i16; 2]>,
    ) {
        compact_card(ui, |ui| {
            heading(ui, tr("Ambient"));
            if self.hardware.lighting_disabled {
                caption(
                    ui,
                    tr(
                        "Scenes are saved locally. Enable Manage device lighting in Settings to play them on devices.",
                    ),
                );
                return;
            }
            let mut choices = BTreeMap::new();
            let mut targets = BTreeMap::new();
            let mut unavailable = Vec::new();
            for (&target, &position) in positions {
                if let Output::Product(model) = target
                    && self.can_play_target(target)
                    && let Some(panel) = self.prepared_panel(model)
                    && !self.catalog_preview(panel.pid)
                    && let Some(unit) = self.hardware.arrival(panel.pid)
                {
                    if let Some(n) = panel.ambient_lights() {
                        choices.insert(target, (unit, n));
                        targets.insert(target, (panel, position));
                    } else {
                        unavailable.push((target, panel.pid, panel.frame_check().err()));
                    }
                }
            }
            for (target, pid, issue) in unavailable {
                ui.horizontal_wrapped(|ui| {
                    output_thumbnail(ui, &mut self.photos, &self.artwork, target, 32.);
                    ui.label(output_name(target));
                    ui.weak(match issue {
                        Some(
                            issue @ (scenes::FrameIssue::Dimensions(_)
                            | scenes::FrameIssue::NotRgb
                            | scenes::FrameIssue::OtherRegions),
                        ) => frame_issue(issue),
                        _ => tr("Check the lighting layout and live frame support").to_owned(),
                    });
                    if command(ui, tr("Check lighting again")).clicked() {
                        self.studio.refresh_panel(pid);
                    }
                });
            }
            if choices.is_empty() {
                self.studio.ambient.checked.clear();
                caption(
                    ui,
                    tr("Connect the device and refresh its lighting controls to start playback."),
                );
                return;
            }
            #[cfg(target_os = "linux")]
            let wayland = crate::foreground::LINUX_SESSION.wayland;
            #[cfg(not(target_os = "linux"))]
            let wayland = false;
            let ready = self.scene_ready();
            let controls = &mut self.studio.ambient;
            let photos = &mut self.photos;
            let artwork = &self.artwork;
            if !controls.draw(ui, &choices, ready, wayland, |ui, target| {
                output_thumbnail(ui, photos, artwork, target, 40.);
            }) {
                return;
            }
            targets.retain(|t, _| controls.checked.contains_key(t));
            let area = Area(controls.area.map(|n| n as u8));
            match scenes::ambient_plan(&targets, area, controls.rate, controls.spatial) {
                Ok(programs) => self.start_scene(tr("Ambient").into(), programs, false),
                Err(e) => self.info(format!("{e:#}")),
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::studio::{Kind, Layer, Timeline, quick::Live};

    fn point(out: &FullOutput, name: &str) -> Pos2 {
        out.shapes
            .iter()
            .find_map(|s| match &s.shape {
                Shape::Text(t) if t.galley.text() == name => {
                    Some(t.visual_bounding_rect().center())
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("Missing label {name}"))
    }

    #[test]
    fn only_the_start_button_can_request_capture_and_a_replacement_needs_reselection() {
        let ctx = Context::default();
        let pid = 0x026c;
        let target = Output::Product(pid);
        let current = Unit::new(pid, b"test", 1);
        let replacement = Unit::new(pid, b"test", 2);
        let mut controls = Controls::default();
        let draw = |state: &mut Controls, unit, ready, events| {
            let mut start = false;
            let choices = [(target, (unit, 104))].into();
            let frame = crate::ui::offscreen_frame(
                &ctx,
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(600., 1200.))),
                    events,
                    ..Default::default()
                },
                |ui| start |= state.draw(ui, &choices, ready, false, |_, _| {}),
            );
            (frame, start)
        };
        let pointer = |pos, pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        let click = |state: &mut Controls, unit, ready, label| {
            let (frame, start) = draw(state, unit, ready, vec![]);
            assert!(!start);
            let pos = point(&frame, label);
            assert!(
                !draw(
                    state,
                    unit,
                    ready,
                    vec![Event::PointerMoved(pos), pointer(pos, true)]
                )
                .1
            );
            draw(state, unit, ready, vec![pointer(pos, false)]).1
        };
        assert!(!click(&mut controls, current, true, "Start Ambient"));
        assert!(!click(&mut controls, current, true, output_name(target)));
        assert_eq!(controls.checked.get(&target), Some(&current));
        assert!(!click(&mut controls, current, true, "Up to 10 fps"));
        assert_eq!(controls.rate, Rate::Ten);
        assert!(!click(&mut controls, current, true, "One color"));
        assert!(!controls.spatial);
        let frame = draw(&mut controls, current, true, vec![]).0;
        let area = frame
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                Shape::Rect(r) if r.fill == Color32::from_gray(47) && r.rect.width() >= 208. => {
                    Some(r.rect)
                }
                _ => None,
            })
            .unwrap();
        assert!((area.width() / area.height() - 16. / 9.).abs() < 0.01);
        let start = area.min + area.size() * 0.75;
        let end = area.min + area.size() * 0.25;
        for events in [
            vec![Event::PointerMoved(start), pointer(start, true)],
            vec![Event::PointerMoved(end)],
            vec![pointer(end, false)],
        ] {
            assert!(!draw(&mut controls, current, true, events).1);
        }
        assert_eq!(controls.area, [25, 25, 75, 75]);
        assert!(!click(&mut controls, current, false, "Start Ambient"));
        assert!(click(&mut controls, current, true, "Start Ambient"));
        assert!(!click(&mut controls, replacement, true, "Start Ambient"));
        assert!(controls.checked.is_empty());
        assert!(!click(&mut controls, replacement, true, "Select all"));
        assert_eq!(controls.checked.get(&target), Some(&replacement));
        assert!(!click(&mut controls, replacement, true, "Deselect all"));
        assert!(controls.checked.is_empty());
    }

    fn ambient() -> Program {
        let mut layer = Layer::new(Kind::Static, 4000);
        layer.quick = Some(Live {
            screen: Some(Area([0, 0, 100, 100])),
            random: false,
        });
        Program::Layers(Timeline {
            layers: vec![layer],
            ..Default::default()
        })
    }

    #[test]
    fn replacing_one_target_and_a_failed_stop_keep_other_captures_visible() {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        let [a, b] = [0x26c, 0x78].map(Output::Product);
        for (token, targets) in [
            (1, [(a, ambient()), (b, ambient())].into()),
            (2, [(a, ambient())].into()),
        ] {
            app.studio.started(
                token,
                Run {
                    title: tr("Ambient").into(),
                    targets,
                    routes: BTreeMap::new(),
                    game: false,
                    start: Instant::now(),
                },
            );
        }
        app.studio.pending = Some(Pending::Stop(1, None));
        app.scene_result(Err("Check live brightness before continuing".into()));
        let frame = crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
            app.scene_stop_controls(ui);
        });
        for target in [a, b] {
            point(&frame, &format!("{} · {}", target.name(), tr("Ambient")));
        }
        app.studio.tokens(&[(a, 2)].into());
        assert!(app.studio.running(b).is_none());
        assert_eq!(app.studio.running(a).unwrap().0, 2);
    }

    #[test]
    fn linked_games_cannot_resume_screen_capture() {
        let mut state = State::default();
        let target = Output::Product(0x26c);
        for (token, program, game) in [
            (1, ambient(), false),
            (2, Program::Preset(Light::default()), true),
        ] {
            state.started(
                token,
                Run {
                    title: String::new(),
                    targets: [(target, program)].into(),
                    routes: BTreeMap::new(),
                    game,
                    start: Instant::now(),
                },
            );
        }
        assert!(state.paused.is_empty());
        assert_eq!(state.running(target).unwrap().0, 2);
    }

    #[test]
    fn translated_ambient_controls_fit_narrow_windows_without_starting_capture() {
        let ctx = Context::default();
        let old = Language::current();
        let mut controls = Controls::default();
        let target = Output::Product(0x78);
        let choices = [(target, (Unit::new(0x78, b"test", 1), 0))].into();
        for &lang in Language::ALL {
            lang.activate();
            crate::ui::style::configure_fonts(&ctx);
            ctx.set_pixels_per_point(1.5);
            for wayland in [false, true] {
                let out = crate::ui::offscreen_frame(
                    &ctx,
                    RawInput {
                        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(300., 1300.))),
                        ..Default::default()
                    },
                    |ui| {
                        ui.set_width(280.);
                        assert!(!controls.draw(ui, &choices, true, wayland, |_, _| {}));
                    },
                );
                for label in [
                    ambient_notice(wayland),
                    tr("Map colors to LEDs"),
                    tr("Start Ambient"),
                    tr("Use Move to arrange the devices. Devices limited to zones show one color."),
                ] {
                    assert!(
                        out.shapes.iter().any(|s| matches!(&s.shape, Shape::Text(t)
                        if t.galley.text() == label && t.galley.size().x <= 281.)),
                        "{lang:?} {label}"
                    );
                }
            }
        }
        old.activate();
    }
}
