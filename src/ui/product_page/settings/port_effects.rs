use super::*;
use crate::{
    catalog::{
        hanbo,
        presets::{self, LINK_PORTS, port_key},
        speakers::v2,
        strips,
    },
    studio::{
        Output, Program,
        quick::{self, SIZE_KEYS},
    },
    ui::preset::Editor,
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

fn additional(ui: &mut Ui, edit: &mut Editor, fill: bool) {
    match edit.name() {
        "Tidal" => {
            ui.horizontal_wrapped(|ui| {
                ui.vertical(|ui| edit.color(ui, "Color", [0, 255, 255], fill));
                ui.vertical(|ui| edit.color(ui, "Second Color", [0, 0, 255], fill));
            });
        }
        "Audio Meter" => {
            ui.collapsing(tr("Additional effect settings"), |ui| {
                edit.color(ui, "Color", [0, 255, 0], fill)
            });
            let mut gain = value(edit, "Color boost", 100);
            if ui
                .add(
                    Slider::new(&mut gain, 1..=200)
                        .text(tr("Color boost"))
                        .suffix("%"),
                )
                .changed()
            {
                edit.0.insert("Color boost", Preference::Number(gain));
            }
        }
        "Ambient" => {
            ui.label(tr("Screen region"));
            let mut rect = std::array::from_fn::<_, 4, _>(|i| {
                value(edit, SIZE_KEYS[i], if i < 2 { 0 } else { 100 }).clamp(0, 100)
            });
            let before = rect;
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
            let (r, _) =
                ui.allocate_exact_size(vec2(ui.available_width().min(208.), 112.), Sense::hover());
            ui.painter().rect_filled(r, 3., Color32::from_gray(47));
            let pos = |i: usize| {
                r.left_top() + r.size() * vec2(rect[i] as f32 * 0.01, rect[i + 1] as f32 * 0.01)
            };
            let area = Rect::from_two_pos(pos(0), pos(2));
            ui.painter()
                .rect_filled(area, 2., GREEN.gamma_multiply(0.22));
            ui.painter()
                .rect_stroke(area, 2., Stroke::new(1., GREEN), StrokeKind::Inside);
            if rect != before {
                for (k, v) in SIZE_KEYS.into_iter().zip(rect) {
                    edit.0.insert(k, Preference::Number(v));
                }
            }
        }
        _ => {}
    }
}
fn value(ed: &Editor, k: &str, default: i32) -> i32 {
    if let Some(Preference::Number(n)) = ed.0.get(k) {
        *n
    } else {
        default
    }
}
fn fields(ui: &mut Ui, p: &Product, form: &mut Form, ids: &[(u8, String)]) {
    let k = port_key(None, LINK_PORTS);
    let mut global = form.get(&k) != Some(&Preference::Toggle(false));
    let link_label = if v2::lighting(p.pid) {
        "Use the same effect on both speakers"
    } else {
        LINK_PORTS
    };
    if ui.checkbox(&mut global, tr(link_label)).changed() {
        form.set(k, Preference::Toggle(global));
    }
    let mut zone = None;
    if !global {
        let id = ui.id().with(("port", p.pid));
        let mut current = ui
            .data(|d| d.get_temp::<u8>(id))
            .filter(|n| ids.iter().any(|(i, _)| i == n))
            .unwrap_or(ids[0].0);
        ui.horizontal_wrapped(|ui| {
            for (port, name) in ids {
                ui.selectable_value(&mut current, *port, name.as_str());
            }
        });
        ui.data_mut(|d| d.insert_temp(id, current));
        zone = Some(current);
    }
    let source = zone.filter(|_| form.get(&port_key(zone, "Quick Effect")).is_some());
    let get = |k: &str| form.get(&port_key(source, k));
    let mut ed = Editor::read(get);
    for k in SIZE_KEYS.into_iter().chain(["Color boost"]) {
        if let Some(v) = get(k) {
            ed.0.insert(k, v.clone());
        }
    }
    let old = ed.clone();
    ui.push_id(zone, |ui| {
        ed.show_port(ui, presets::quick_field(p.pid));
        let fill = old.name() != ed.name();
        if presets::quick_field(p.pid).is_some_and(|f| f.options.iter().any(|v| v == ed.name())) {
            additional(ui, &mut ed, fill);
        }
    });
    if old != ed {
        for (k, v) in ed.0 {
            form.set(port_key(zone, k), v);
        }
    }
}
fn zones(
    p: &Product,
    form: &Form,
    active: Option<&crate::studio::layout::Layout>,
) -> Vec<(u8, String)> {
    if v2::lighting(p.pid) {
        return vec![
            (17, tr("Left speaker").into()),
            (16, tr("Right speaker").into()),
        ];
    }
    if p.pid == hanbo::PID {
        return vec![
            (4, tr("Pump cap").into()),
            (129, tr("Fan 1").into()),
            (130, tr("Fan 2").into()),
        ];
    }
    let Some((_, count, _)) = strips::spec(p.pid) else {
        return Vec::new();
    };
    (0..count)
        .filter(|i| active.is_none_or(|m| m.cells.iter().any(|c| c.region == 26 + *i)))
        .map(|i| {
            let name = match form.get(strips::KEY) {
                Some(Preference::Wiring(w)) => w.0[i as usize].name.clone(),
                _ => String::new(),
            };
            (
                26 + i,
                if name.is_empty() {
                    trf!("Port {0}", i + 1)
                } else {
                    name
                },
            )
        })
        .collect()
}
fn ambient_notice(wayland: bool) -> &'static str {
    if wayland {
        tr(
            "On Wayland, choose one monitor for all Ambient effects, including in the tray. UnSynapsed uses only average colors and saves no images or permissions.",
        )
    } else {
        tr(
            "Ambient samples the selected area of your primary display while the effect runs, including in the tray. Only the average color is used. No images are saved.",
        )
    }
}

impl App {
    pub(super) fn edit_port_effects(&mut self, ui: &mut Ui, p: &Product, form: &mut Form) {
        let target = Output::Product(p.model);
        let map = self
            .studio_map(target)
            .and_then(|(_, frames, m)| frames.then_some(m).flatten());
        let items = zones(p, form, map.as_ref());
        if items.is_empty() {
            caption(ui, tr("Connect a strip or fan to edit effects."));
            return;
        }
        let before = form.saved.clone();
        self.local_gesture(ui, p, form, |ui, form| fields(ui, p, form, &items));
        let started = self.playing_on(target);
        let ready = self.scene_ready();
        let can_play = self.can_play_target(target) && !self.catalog_preview(p.pid);
        if started && primary(ui, tr("Stop live effect"), ready) {
            self.stop_playing_on(target);
            return;
        }
        let ids = items.iter().map(|(n, _)| *n).collect::<Vec<_>>();
        let program = match quick::make(p.pid, &ids, map.as_ref(), |k| form.get(k)) {
            Ok(prog) => prog,
            Err(err) => {
                caption(ui, notice(err.to_string()));
                return;
            }
        };
        let ambient = matches!(&program,Program::Layers(t)if t.layers.iter().any(|l|l.quick.is_some_and(|v|v.screen.is_some())));
        crate::ui::style::FeatureDisclosure::software_with_origin(true, false).show(ui);
        if ambient {
            #[cfg(target_os = "linux")]
            let wayland = crate::foreground::LINUX_SESSION.wayland;
            #[cfg(not(target_os = "linux"))]
            let wayland = false;
            caption(ui, ambient_notice(wayland));
        } else if v2::lighting(p.pid) {
            caption(
                ui,
                tr(
                    "Keep UnSynapsed open to stream colors. Stop to return to the built-in cycle. Colors cannot be read back. Close other RGB apps first.",
                ),
            );
        } else {
            caption(
                ui,
                tr(
                    "Live effects run while UnSynapsed is open. Stop to restore the previous lighting.",
                ),
            );
        }
        if !can_play {
            caption(
                ui,
                tr("Connect the device and refresh its lighting controls to start playback."),
            );
            return;
        }
        if strips::spec(p.pid).is_some() && map.is_none() {
            caption(
                ui,
                tr("Check the connected strips and refresh to confirm the LED layout first."),
            );
            return;
        }
        if !self.scene_supported(&program, target) {
            if program.audio() && !crate::meter::AVAILABLE {
                caption(ui, tr("Audio Meter needs a compatible system audio meter."));
            } else {
                caption(
                    ui,
                    tr(
                        "The current device layout can’t play this effect. Refresh and check the connected ports.",
                    ),
                );
            }
            return;
        }
        let unsaved = form
            .draft
            .keys()
            .any(|k| k.starts_with("Lighting\u{1f}Effects\u{1f}"));
        let auto = ready && !ambient && !unsaved && before != form.saved;
        if primary(
            ui,
            if ambient {
                tr("Start Ambient")
            } else if started {
                tr("Restart effect")
            } else {
                tr("Play effect")
            },
            ready && !unsaved,
        ) || auto
        {
            self.run_port_lighting(target, program);
        }
    }
}

#[test]
fn wayland_ambient_notice_wraps_and_localizes_without_opening_a_portal() {
    use crate::i18n::Language;
    let ctx = Context::default();
    let previous = Language::current();
    Language::English.activate();
    let english = ambient_notice(true);
    assert!(ambient_notice(false).contains("primary display"));
    for &language in Language::ALL {
        language.activate();
        crate::ui::style::configure_fonts(&ctx);
        let message = ambient_notice(true);
        assert_ne!(message, ambient_notice(false));
        if language != Language::English {
            assert_ne!(message, english, "{language:?}");
        }
        for (width, scale) in [(280., 1.5), (520., 1.)] {
            ctx.set_pixels_per_point(scale);
            let frame = crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
                ui.set_width(width);
                caption(ui, message);
            });
            assert!(
                frame
                    .shapes
                    .iter()
                    .any(|s| matches!(&s.shape, Shape::Text(t)
                    if t.galley.text() == message && t.galley.size().x <= width + 1.)),
                "{language:?} at {width}"
            );
        }
    }
    previous.activate();
}
