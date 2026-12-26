use super::*;
#[cfg(test)]
use crate::ui::studio::ambient_notice;
use crate::{
    catalog::{
        hanbo, oled,
        presets::{self, LINK_PORTS, port_key},
        scenes::Monitor,
        speakers::v2,
        strips,
    },
    studio::{
        Output,
        ambient::Rate,
        quick::{self, SIZE_KEYS},
    },
    ui::preset::Editor,
};

fn additional(ui: &mut Ui, edit: &mut Editor, fill: bool, monitor: Option<Monitor>, strips: bool) {
    match edit.name() {
        "Tidal" => {
            ui.horizontal_wrapped(|ui| {
                ui.vertical(|ui| edit.color(ui, "Color", [0, 255, 255], fill));
                ui.vertical(|ui| edit.color(ui, "Second Color", [0, 0, 255], fill));
            });
        }
        "Audio Meter" => {
            expandable_subcard(ui, "Additional effect settings", None, |ui| {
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
            if strips {
                let mut mapped = edit.0.get(quick::MAP_KEY) == Some(&Preference::Toggle(true));
                if ui.checkbox(&mut mapped, tr("Map colors to LEDs")).changed() {
                    edit.0.insert(quick::MAP_KEY, Preference::Toggle(mapped));
                }
            }
            let current = match edit.0.get(quick::FPS_KEY) {
                None => Some(Rate::default()),
                Some(Preference::Number(n)) => Rate::from_fps(*n).ok(),
                Some(_) => None,
            };
            if let Some(rate) = crate::ui::studio::ambient_rate(ui, quick::FPS_KEY, current) {
                edit.0
                    .insert(quick::FPS_KEY, Preference::Number(rate.fps() as i32));
            }
            let mut rect = std::array::from_fn::<_, 4, _>(|i| {
                value(edit, SIZE_KEYS[i], if i < 2 { 0 } else { 100 }).clamp(0, 100)
            });
            let before = rect;
            crate::ui::studio::screen_region(ui, &mut rect, monitor);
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
// Scope a held Start to the actual port wiring, including turns or fans
// that keep the very same LED count and screen bounds.
fn mapping_scope(form: &Form, ids: &[u8], layout: Option<&crate::studio::layout::Layout>) -> Id {
    let linked = form.get(&port_key(None, LINK_PORTS)) != Some(&Preference::Toggle(false));
    std::iter::once(None)
        .chain(ids.iter().copied().map(Some))
        .fold(Id::new((linked, layout)), |scope, port| {
            let mapped =
                form.get(&port_key(port, quick::MAP_KEY)) == Some(&Preference::Toggle(true));
            scope.with((port, mapped))
        })
}
fn fields(
    ui: &mut Ui,
    p: &Product,
    form: &mut Form,
    ids: &[(u8, String)],
    monitor: Option<Monitor>,
) {
    let k = port_key(None, LINK_PORTS);
    let mut global = p.pid == oled::RECEIVER || form.get(&k) != Some(&Preference::Toggle(false));
    let link_label = if v2::lighting(p.pid) {
        "Use the same effect on both speakers"
    } else {
        LINK_PORTS
    };
    if p.pid != oled::RECEIVER && ui.checkbox(&mut global, tr(link_label)).changed() {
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
    for k in SIZE_KEYS
        .into_iter()
        .chain(["Color boost", quick::FPS_KEY, quick::MAP_KEY])
    {
        if let Some(v) = get(k) {
            ed.0.insert(k, v.clone());
        }
    }
    let old = ed.clone();
    ui.push_id(zone, |ui| {
        ed.show_port(ui, presets::quick_field(p.pid));
        let fill = old.name() != ed.name();
        if presets::quick_field(p.pid).is_some_and(|f| f.options.iter().any(|v| v == ed.name())) {
            additional(ui, &mut ed, fill, monitor, strips::spec(p.pid).is_some());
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
    if p.pid == oled::RECEIVER {
        return vec![(0, tr("Headset").into())];
    }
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
impl App {
    pub(super) fn edit_port_effects(&mut self, ui: &mut Ui, p: &Product, form: &mut Form) {
        let target = Output::Product(p.model);
        let map = self
            .studio_map(target)
            .and_then(|m| m.frames.ok().and(m.ports));
        let items = zones(p, form, map.as_ref());
        let before = form.saved.clone();
        let monitor = self.studio.ambient_monitor();
        if !items.is_empty() {
            self.local_gesture(ui, p, form, |ui, form| fields(ui, p, form, &items, monitor));
        }
        let started = self.scene_on_connection(target, p.pid);
        let occupied = self.playing_on(target);
        let arrival = self.hardware.arrival(p.pid);
        let ready = self.scene_ready();
        let can_play = self.can_play_target(target) && !self.catalog_preview(p.pid);
        if started {
            self.studio.live_regions(ui, target);
        }
        if started
            && ui
                .push_id(
                    (
                        "stop-ports",
                        self.studio.playback_scope(),
                        p.pid,
                        target,
                        arrival,
                    ),
                    |ui| primary(ui, tr("Stop live effect"), ready),
                )
                .inner
        {
            self.stop_playing_on(target);
            return;
        }
        if items.is_empty() {
            caption(ui, tr("Connect a strip or fan to edit effects."));
            return;
        }
        let ids = items.iter().map(|(n, _)| *n).collect::<Vec<_>>();
        let mut program = match quick::make(p.pid, &ids, map.as_ref(), |k| form.get(k)) {
            Ok(prog) => prog,
            Err(err) => {
                caption(ui, notice(err.to_string()));
                return;
            }
        };
        let ambient = program.screen();
        crate::ui::style::FeatureDisclosure::software_with_origin(true, false).show(ui);
        if ambient {
            if !self.studio.ambient_source(ui, &mut program) {
                return;
            }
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
        if !can_play
            || (ambient
                && (arrival.is_none()
                    || self.hardware.selected != Some(p.pid)
                    || !self.product.opened(p.pid)
                    || self
                        .prepared_panel(p.model)
                        .is_none_or(|panel| panel.pid != p.pid)))
        {
            if !self.catalog_preview(p.pid)
                && self.hardware.allows_lighting(p.pid)
                && self.studio.show_panel_error(ui, p.pid)
            {
                return;
            }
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
        // The Kraken needs a verified mode change on the hub. Editing a
        // saved color alone must never take control of the headset.
        let auto = (started || (p.pid != oled::RECEIVER && !occupied))
            && ready
            && !ambient
            && !unsaved
            && before != form.saved;
        let start = if ambient {
            crate::ui::studio::requested_regions(ui, std::iter::once(&program), false);
            ui.push_id(
                (
                    self.studio.ambient_start_scope(&program),
                    self.scene_scope(target),
                    p.pid,
                    target,
                    arrival,
                    mapping_scope(form, &ids, map.as_ref()),
                ),
                |ui| primary(ui, tr("Start Ambient"), ready && !unsaved),
            )
            .inner
        } else {
            primary(
                ui,
                if started {
                    tr("Restart effect")
                } else {
                    tr("Play effect")
                },
                ready && !unsaved,
            )
        };
        if start || auto {
            self.run_port_lighting(target, program);
        }
    }
}

#[test]
fn kraken_live_color_card_is_single_zone_and_waits_for_a_verified_hub() {
    let p = &PRODUCTS[&oled::RECEIVER];
    let ctx = Context::default();
    let mut app = App::workspace(&ctx);
    app.open_product(p.pid);
    app.load_error = Some("No library I/O in an offscreen test".into());
    let group = groups(&app, p, "Lighting")
        .into_iter()
        .find(|g| g.name == "Effects")
        .unwrap();
    let mut form = Form {
        saved: Preferences::from([
            (
                port_key(None, "Quick Effect"),
                Preference::Choice("Static".into()),
            ),
            (port_key(None, "Color"), Preference::Color([255, 0, 0])),
        ]),
        ..Default::default()
    };
    assert_eq!(zones(p, &form, None), [(0, tr("Headset").to_owned())]);
    for connected in [false, true] {
        if connected {
            app.hardware.connected.push(p.pid);
            app.hardware.selected = Some(p.pid);
        }
        let frame = crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
            ui.set_width(360.);
            app.render_group(ui, p, "Lighting", &group, &mut form, true);
        });
        let has_label = |label: &str| {
            frame
                .shapes
                .iter()
                .any(|s| matches!(&s.shape, Shape::Text(t) if t.galley.text() == tr(label)))
        };
        assert!(has_label("Static"));
        assert!(has_label(
            "Connect the device and refresh its lighting controls to start playback."
        ));
        assert!(!has_label(LINK_PORTS));
        assert!(!has_label("Play effect"));
        assert!(form.draft.is_empty() && app.pending.is_none());
    }
}

#[test]
fn wayland_ambient_notice_wraps_and_localizes_without_opening_a_portal() {
    use crate::i18n::Language;
    let ctx = Context::default();
    let previous = Language::current();
    Language::English.activate();
    let english = ambient_notice(true);
    assert!(ambient_notice(false).contains("selected display"));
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

#[test]
fn only_strip_quick_effects_offer_a_lamp_map() {
    let ctx = Context::default();
    for pid in [strips::USB, strips::WIRELESS, oled::RECEIVER] {
        let p = &PRODUCTS[&pid];
        let saved = Preferences::from([
            (
                port_key(None, "Quick Effect"),
                Preference::Choice("Ambient".into()),
            ),
            (port_key(None, quick::MAP_KEY), Preference::Toggle(true)),
        ]);
        let mut form = Form {
            saved: saved.clone(),
            ..Default::default()
        };
        let ids = zones(p, &form, None);
        let frame = crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
            ui.set_width(330.);
            fields(ui, p, &mut form, &ids, None);
        });
        let label = |name| {
            frame.shapes.iter().any(|s| {
                matches!(&s.shape,
            Shape::Text(t) if t.galley.text()==tr(name))
            })
        };
        assert!(label("Screen region"));
        assert_eq!(label(quick::MAP_KEY), pid != oled::RECEIVER);
        assert!(form.draft.is_empty());
        assert_eq!(form.saved, saved);
    }
}

#[test]
fn a_start_press_cannot_follow_changed_wiring_with_identical_light_ids() {
    let ports = strips::Ports {
        physical: [12, 0, 0, 0, 0, 0],
        configured: [0; 6],
    };
    for pid in [strips::USB, strips::WIRELESS] {
        let mut wiring = strips::Wiring::default();
        let strip = wiring.layout(pid, Some(&ports)).unwrap();
        wiring.0[0] = strips::Port {
            fan: true,
            lengths: vec![12],
            ..Default::default()
        };
        let fan = wiring.layout(pid, Some(&ports)).unwrap();
        assert_eq!(strip.all(), fan.all());
        let mut form = Form::default();
        let scope = |form: &Form, layout| mapping_scope(form, &[26], Some(layout));
        let base = scope(&form, &strip);
        form.set(port_key(None, quick::MAP_KEY), Preference::Toggle(true));
        let linked = scope(&form, &strip);
        assert_ne!(base, linked);
        assert_ne!(scope(&form, &fan), linked);
        form.set(port_key(None, LINK_PORTS), Preference::Toggle(false));
        assert_ne!(scope(&form, &strip), linked);
    }
}
