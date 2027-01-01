use super::*;
use crate::studio::Timeline;

pub(super) struct Editor<'a> {
    pub controls: &'a Controls,
    pub light: Light,
    pub preview: &'a mut Option<Setting>,
    pub room: &'a mut Room,
    pub advanced: bool,
    pub options: &'a mut Options,
    pub job: &'a mut Option<Action>,
}
impl Editor<'_> {
    pub fn draw(&mut self, ui: &mut Ui, saved: &BTreeMap<String, Timeline>) {
        let c = self.controls;
        if !lighting::begin_edit(ui, "room") {
            *self.preview = None;
            self.room.rules_preview = None;
        }
        let mut on = c.power.unwrap_or(true);
        let pid = self.light.pid;
        let chroma = c.color_ready(pid);
        let choice = c.can_switch(pid);
        ui.columns(2, |columns| {
            let [left, right] = columns else { return };
            card(left, |ui| {
                heading(
                    ui,
                    if pid == 0x30c {
                        tr("Panel light")
                    } else if pid == crate::catalog::room_lights::STRIP || pid == 0x317 {
                        tr("Power")
                    } else {
                        tr("White light")
                    },
                );
                if let Some(old) = c.power {
                    field_switch(ui, &mut on, tr("Power"));
                    if on != old {
                        *self.preview = Some(Setting::Power(on));
                    }
                    ui.add_space(10.);
                }
                lighting::temperature_warning(ui, pid, c);
                ui.add_enabled_ui(on, |ui| {
                    if choice {
                        if let Some(i) =
                            option_strip(ui, &[tr("White light"), "Chroma"], usize::from(chroma))
                        {
                            *self.preview = Some(Setting::ColorMode(i as u8));
                        }
                        ui.add_space(12.);
                    }
                    if let (Some(k), Some(range)) = (c.temperature, wifi::kelvin(pid)) {
                        ui.add_enabled_ui(c.white_ready(pid), |ui| {
                            ui.label(if pid == 0x30c {
                                tr("WARMTH")
                            } else {
                                tr("COLOR TEMPERATURE")
                            });
                            let mut v = match self.preview {
                                Some(Setting::Temperature(k)) => *k,
                                _ => k,
                            };
                            if amount(ui, "temperature", &mut v, range, 100, " K", true) {
                                *self.preview = Some(Setting::Temperature(v));
                            }
                            ui.horizontal(|ui| {
                                caption(ui, tr("Warm"));
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    caption(ui, tr("Cool"))
                                });
                            });
                        });
                    }
                    if pid == 0x30c {
                        self.level(ui, true);
                    }
                    if (pid == crate::catalog::room_lights::STRIP || pid == 0x317)
                        && let Some(n) = c.strip
                    {
                        caption(ui, trf!("{0} LEDs detected", n));
                    }
                });
            });
            if pid == 0x316 {
                self.policy(left);
            }
            if c.white.is_some() || c.chroma.is_some() {
                card(right, |ui| {
                    heading(
                        ui,
                        if pid == 0x30c {
                            tr("Chroma brightness")
                        } else {
                            tr("Brightness")
                        },
                    );
                    ui.add_enabled_ui(on, |ui| {
                        if pid != 0x30c && c.white.is_some() && c.white_ready(pid) {
                            self.level(ui, true);
                        }
                        if chroma {
                            self.level(ui, false);
                        }
                    });
                });
            }
            if c.effects.is_some() || pid != 0x30c {
                card(right, |ui| {
                    heading(ui, tr("Effects"));
                    ui.add_enabled_ui(on && chroma, |ui| self.effects(ui, saved));
                });
            }
        });
        if let Some(s) = lighting::take_preview(ui, self.preview)
            && self.job.is_none()
            && lighting::changed(s, pid, c)
        {
            *self.job = Some(Action::Set(s));
        }
    }
    fn level(&mut self, ui: &mut Ui, white: bool) {
        let c = self.controls;
        let Some(current) = (if white { c.white } else { c.chroma }) else {
            return;
        };
        let mut v = match (*self.preview, white) {
            (Some(Setting::White(n)), true) | (Some(Setting::Chroma(n)), false) => n,
            _ => current,
        };
        let limit = c.limits[usize::from(!white)];
        let id = if white { "White light" } else { "Chroma" };
        ui.label(tr(id));
        if amount(ui, id, &mut v, 0..=limit, 1, "%", limit > 0) {
            *self.preview = Some(if white {
                Setting::White(v)
            } else {
                Setting::Chroma(v)
            });
        }
        if limit < 100 {
            caption(ui, trf!("Maximum {0}% on this power source.", limit));
        }
    }
    fn effects(&mut self, ui: &mut Ui, saved: &BTreeMap<String, Timeline>) {
        let room = &mut self.room;
        let current = room
            .controllers
            .get(&self.light.key())
            .and_then(|c| c.playing.clone());
        if let Some(track) = &current {
            projection::playing(ui, track);
            caption(
                ui,
                format!("{} · {}%", tr("Global brightness"), track.level()),
            );
        }
        if self.light.pid != 0x30c {
            ui.horizontal_wrapped(|ui| {
                for (tab, label) in [
                    (RoomTab::Quick, "Quick Effects"),
                    (RoomTab::Live, "Live effects"),
                    (RoomTab::Ambient, "Ambient"),
                    (RoomTab::Studio, "Advanced Effects"),
                ] {
                    if ui.selectable_value(&mut room.tab, tab, tr(label)).clicked() {
                        room.review = None;
                        if tab == RoomTab::Quick && current.is_some() {
                            *self.job = Some(Action::Quick);
                        }
                    }
                }
            });
            ui.add_space(10.);
            if room.tab == RoomTab::Ambient {
                return;
            }
            if room.tab == RoomTab::Live {
                room.live_panel(ui, self.light, current.as_ref(), self.advanced, self.job);
                return;
            }
            if room.tab == RoomTab::Quick {
                live::wave_hint(ui, self.light.pid);
            }
        }
        if self.light.pid != 0x30c && room.tab == RoomTab::Studio {
            if !self.advanced {
                caption(
                    ui,
                    tr("Turn on UnSynapsed override to stream a Studio effect."),
                );
            }
            let mut usable = 0;
            for (name, timeline) in saved {
                let Some(review) = wifi::scenes::Review::new(timeline) else {
                    continue;
                };
                usable += 1;
                let selected = current.as_ref().is_some_and(|track| track.matches(name));
                let play = ui
                    .push_id(name, |ui| {
                        if review.mixed() {
                            let expanded = room.review.as_deref() == Some(name.as_str());
                            let label = format!("{} · {}", name, tr("Review"));
                            if ui.selectable_label(selected || expanded, label).clicked() {
                                room.review = (!expanded).then(|| name.clone());
                            }
                            if expanded {
                                projection::review(ui, review);
                                return primary(ui, tr("Play global layers"), self.advanced);
                            }
                            false
                        } else {
                            ui.add_enabled_ui(self.advanced, |ui| {
                                ui.selectable_label(selected, name).clicked()
                            })
                            .inner
                        }
                    })
                    .inner;
                if play {
                    *self.job = Some(Action::Play(room.scenes.reviewed(name, review)));
                    room.review = None;
                }
            }
            if self.advanced && current.is_some() && command(ui, tr("Stop effect")).clicked() {
                *self.job = Some(Action::Quick);
            }
            if usable == 0 {
                caption(
                    ui,
                    tr("In Chroma Studio, save a Studio effect with layers set to all devices."),
                );
            }
        } else if let Some(effects) = self.controls.effects {
            let prev = match *self.preview {
                Some(Setting::Effect(old, v)) if old == effects => v,
                _ => effects
                    .current
                    .unwrap_or(crate::catalog::Value::Effect(8, [0; 3])),
            };
            let mut next = prev;
            crate::ui::preset::zone(ui, self.light.pid, effects.mask, &mut next);
            if prev != next {
                *self.preview = Some(Setting::Effect(effects, next));
            }
        } else {
            caption(ui, tr("No quick effects reported by this light."));
        }
    }
    fn policy(&mut self, ui: &mut Ui) {
        card(ui, |ui| {
            begin_card_header(ui);
            software_heading(ui, tr("Switch off lighting"));
            let tip = tr("These rules run while override is on and your system reports activity.");
            crate::ui::device_pages::header_help(ui, tip);
            let mut opts = self.room.rules_preview.unwrap_or(*self.options);
            let old = opts;
            let mut n = opts.minutes.clamp(1, 15);
            let mut changed = false;
            crate::ui::product_page::settings::switch_off_rows(
                ui,
                None,
                None,
                Some(&mut opts.display),
                Some(&mut opts.idle),
                |ui, enabled| {
                    changed = amount(ui, "room-idle", &mut n, 1..=15, 1, " min", enabled);
                },
            );
            if changed {
                opts.minutes = n;
            }
            #[cfg(windows)]
            check_option(
                ui,
                &mut opts.shutdown,
                tr("When Windows shuts down or restarts"),
            );
            if old != opts {
                self.room.rules_preview = Some(opts);
            }
            if let Some(v) = lighting::take_preview(ui, &mut self.room.rules_preview) {
                *self.options = v;
            }
            caption(
                ui,
                tr("These rules run while override is on and your system reports activity."),
            );
        });
    }
}

#[test]
fn mixed_room_playback_requires_the_review_button_and_an_owned_light() {
    use crate::studio::{Kind, Layer, Output};
    let ctx = Context::default();
    let light: Light =
        serde_json::from_str(r#"{"pid":781,"ip":"192.168.8.12","mac":[2,3,4,5,6,7]}"#).unwrap();
    let mut mouse = Layer::new(Kind::Static, 4000);
    mouse.target = Some(Output::Mouse);
    mouse.name = "Logo".into();
    let t = Timeline {
        layers: vec![mouse, Layer::new(Kind::Tidal, 4000)],
        ..Default::default()
    };
    let saved = BTreeMap::from([("Desk".into(), t)]);
    let mut room = Room {
        tab: RoomTab::Studio,
        ..Default::default()
    };
    let mut click = |label: &str, owns| {
        let mut job = None;
        let mut draw = |events| {
            crate::ui::offscreen_frame(
                &ctx,
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(375., 610.))),
                    events,
                    ..Default::default()
                },
                |ui| {
                    Editor {
                        controls: &Controls::default(),
                        light,
                        preview: &mut None,
                        room: &mut room,
                        advanced: owns,
                        options: &mut Options::default(),
                        job: &mut job,
                    }
                    .effects(ui, &saved);
                },
            )
        };
        draw(vec![]);
        let result = draw(vec![]);
        let pos = result
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                Shape::Text(t) if t.galley.text() == label => {
                    Some(t.visual_bounding_rect().center())
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("Missing {label}"));
        for pressed in [true, false] {
            draw(vec![
                eframe::egui::Event::PointerMoved(pos),
                eframe::egui::Event::PointerButton {
                    pos,
                    pressed,
                    button: PointerButton::Primary,
                    modifiers: Modifiers::NONE,
                },
            ]);
        }
        job
    };
    assert!(click(&format!("Desk · {}", tr("Review")), false).is_none());
    assert!(click(tr("Play global layers"), false).is_none());
    let Some(Action::Play(show)) = click(tr("Play global layers"), true) else {
        panic!()
    };
    assert_eq!(show.timeline().layers, [saved["Desk"].layers[1].clone()]);
    assert!(show.track().unwrap().matches("Desk"));
}

#[cfg(test)]
fn light_edit(
    ui: &mut Ui,
    setup: bool,
    draft: &mut Option<Setting>,
    room: &mut Room,
) -> Option<Action> {
    let light: Light =
        serde_json::from_str(r#"{"pid":781,"ip":"192.168.8.12","mac":[2,3,4,5,6,7]}"#).unwrap();
    let controls = Controls {
        kind: Some(0),
        power: Some(true),
        white: Some(40),
        limits: [100, 100],
        ..Default::default()
    };
    if setup {
        return lighting::edit(ui, light.pid, &controls, draft).map(Action::Set);
    }
    let mut job = None;
    Editor {
        controls: &controls,
        light,
        preview: draft,
        room,
        advanced: false,
        options: &mut Options::default(),
        job: &mut job,
    }
    .draw(ui, &BTreeMap::new());
    job
}

#[test]
fn light_editors_discard_gestures_that_lose_focus() {
    use crate::ui::test_input;
    for setup in [true, false] {
        for power in [true, false] {
            for loss in [None, Some(1), Some(2), Some(3)] {
                let ctx = Context::default();
                let mut draft = None;
                let mut room = Room::default();
                let sent = std::cell::Cell::new(0);
                let mut frame = |focused, events| {
                    crate::ui::offscreen_frame(
                        &ctx,
                        RawInput {
                            events,
                            focused,
                            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(920., 800.))),
                            ..Default::default()
                        },
                        |ui| {
                            let job = light_edit(ui, setup, &mut draft, &mut room);
                            sent.set(sent.get() + usize::from(job.is_some()));
                        },
                    )
                };
                let out = frame(true, vec![]);
                let (from, delta) = if power {
                    (
                        test_input::label(&out, tr(if setup { "Turn off" } else { "Power" })),
                        Vec2::ZERO,
                    )
                } else {
                    (test_input::handle(&out, 8.), vec2(52., 0.))
                };
                let events = test_input::drag(from, from + delta, PointerButton::Primary);
                for (index, event) in events.into_iter().enumerate() {
                    frame(Some(index) != loss, vec![event]);
                }
                frame(true, vec![]);
                assert_eq!(
                    sent.get(),
                    usize::from(loss.is_none()),
                    "setup={setup}, power={power}, loss={loss:?}"
                );
                // A fresh gesture after cancellation must still work.
                sent.set(0);
                for event in test_input::drag(from, from + delta, PointerButton::Primary) {
                    frame(true, vec![event]);
                }
                assert_eq!(sent.get(), 1, "fresh gesture, setup={setup}, power={power}");
                assert!(draft.is_none());
            }
        }
    }
}

#[test]
fn light_editors_drop_interrupted_brightness_before_release() {
    use crate::ui::test_input;
    for setup in [false, true] {
        let ctx = Context::default();
        let mut draft = None;
        let mut room = Room::default();
        let mut draw = |events| {
            test_input::frame(&ctx, 920., events, |ui| {
                assert!(light_edit(ui, setup, &mut draft, &mut room).is_none());
            })
        };
        let from = test_input::handle(&draw(vec![]), 8.);
        let to = from + vec2(52., 0.);
        for events in test_input::interruptions(to) {
            let [hover, press, drag, release] = test_input::drag(from, to, PointerButton::Primary);
            draw(vec![hover, press]);
            draw(vec![drag]);
            draw(events);
            draw(vec![release]);
            draw(vec![]);
        }
        assert!(draft.is_none());
    }
}

#[test]
fn disabled_light_editors_cannot_replay_an_old_brightness_drag() {
    for setup in [false, true] {
        let ctx = Context::default();
        let mut draft = None;
        let mut room = Room::default();
        crate::ui::test_input::frame(&ctx, 920., vec![], |ui| {
            assert!(light_edit(ui, setup, &mut draft, &mut room).is_none());
        });
        draft = Some(Setting::White(65));
        for busy in [true, false] {
            crate::ui::test_input::frame(&ctx, 920., vec![], |ui| {
                if busy {
                    ui.disable();
                }
                assert!(
                    light_edit(ui, setup, &mut draft, &mut room).is_none(),
                    "setup={setup}, disabled={busy}"
                );
            });
        }
        assert!(draft.is_none());
    }
}

#[test]
fn hidden_light_editors_cannot_replay_a_release_from_another_page() {
    use crate::ui::test_input;
    for setup in [false, true] {
        let ctx = Context::default();
        let mut draft = None;
        let mut room = Room::default();
        let mut draw = |ui: &mut Ui| {
            assert!(
                light_edit(ui, setup, &mut draft, &mut room).is_none(),
                "setup={setup}"
            );
        };
        let out = test_input::frame(&ctx, 920., vec![], &mut draw);
        let start = test_input::handle(&out, 8.);
        let [hover, press, move_to, release] =
            test_input::drag(start, start + vec2(65., 0.), PointerButton::Primary);
        for event in [hover, press, move_to] {
            test_input::frame(&ctx, 920., vec![event], &mut draw);
        }
        test_input::frame(&ctx, 920., vec![release], |_| {});
        test_input::frame(&ctx, 920., vec![], &mut draw);
        assert!(draft.is_none());
    }
}

#[test]
fn shutdown_is_a_separate_monitor_bar_rule_on_supported_desktops() {
    let ctx = Context::default();
    let previous = Language::current();
    let controls = Controls {
        power: Some(true),
        kind: Some(2),
        ..Default::default()
    };
    for &lang in Language::ALL {
        lang.activate();
        crate::ui::configure_fonts(&ctx);
        for pid in [0x30d, 0x310, 0x316, 0x317] {
            let light: Light = serde_json::from_value(serde_json::json!({
                "pid":pid,"ip":"192.168.8.11","mac":[2,3,4,5,6,7]
            }))
            .unwrap();
            let mut options = Options::default();
            let mut job = None;
            let output = crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
                Editor {
                    controls: &controls,
                    light,
                    preview: &mut None,
                    room: &mut Room::default(),
                    advanced: false,
                    options: &mut options,
                    job: &mut job,
                }
                .draw(ui, &BTreeMap::new());
            });
            let has = |label: &str| {
                output.shapes.iter().any(|s| {
                    matches!(&s.shape,
                Shape::Text(t) if t.galley.text()==label)
                })
            };
            assert_eq!(
                has(tr("When display is turned off")),
                pid == 0x316,
                "{lang:?}"
            );
            assert_eq!(
                has(tr("When Windows shuts down or restarts")),
                pid == 0x316 && cfg!(windows),
                "{lang:?}"
            );
            assert_eq!(options, Options::default());
            assert!(job.is_none());
        }
    }
    previous.activate();
}

pub(super) fn bends(
    ui: &mut Ui,
    c: &Controls,
    opts: &mut Options,
    owns: bool,
    job: &mut Option<Action>,
    lighting_tab: &mut bool,
) {
    card(ui, |ui| {
        heading(ui, tr("Device layout"));
        ui.label(tr(
            "Set bends on the LED strip and how many LEDs are assigned to each section.",
        ));
        let Some(n) = c.strip else {
            caption(
                ui,
                tr("No LED count reported. Check the strip connection and read settings."),
            );
            return;
        };
        let mut layout = opts.bends.for_count(n);
        let before = layout;
        ui.add_space(14.);
        ui.horizontal_wrapped(|ui| {
            for count in 0..4u8 {
                let selected = layout.lengths().len() == usize::from(count) + 1;
                let (r, res) = ui.allocate_exact_size(vec2(90., 72.), Sense::click());
                if n > count && res.clicked() {
                    layout = strip::Layout::split(n, count);
                }
                let points = [
                    pos2(15., 15.),
                    pos2(75., 15.),
                    pos2(75., 43.),
                    pos2(15., 43.),
                    pos2(15., 19.),
                ];
                let col = if selected { GREEN } else { INK };
                border(ui, r, 4, if selected { GREEN } else { EDGE });
                ui.painter().add(Shape::line(
                    points[..usize::from(count) + 2]
                        .iter()
                        .map(|p| *p + r.min.to_vec2())
                        .collect(),
                    Stroke::new(2., col),
                ));
                text(
                    ui,
                    r.center_bottom() - vec2(0., 5.),
                    Align2::CENTER_BOTTOM,
                    if count == 1 {
                        tr("1 bend").into()
                    } else {
                        trf!("{0} bends", count)
                    },
                    12.,
                    col,
                );
            }
        });
        ui.add_space(16.);
        for idx in 0..layout.lengths().len() {
            ui.push_id(idx, |ui| {
                let max = layout.max_length(idx, n).unwrap_or(1).max(1);
                let mut len = layout.lengths()[idx];
                ui.horizontal_wrapped(|ui| {
                    ui.label(trf!("Section {0}", idx + 1));
                    let response = ui.add(numeric_drag(&mut len, 1..=max, |field| {
                        field
                            .suffix(format!(" {}", tr("LEDs")))
                            .update_while_editing(false)
                    }));
                    if response.changed() {
                        layout.set(idx, n, len);
                    }
                    if ui
                        .add_enabled(owns && c.power == Some(true), Button::new(tr("Identify")))
                        .on_hover_text(tr("Flash this section white three times"))
                        .clicked()
                    {
                        *job = Some(Action::Flash {
                            segment: idx,
                            expected: n,
                        });
                    }
                });
            });
        }
        ui.add_space(15.);
        ui.label(trf!(
            "{0} LEDs configured     ·     {1} LEDs detected",
            layout.configured(),
            n
        ));
        if before != layout {
            opts.bends = layout;
        }
        if !owns || c.power != Some(true) {
            ui.horizontal_wrapped(|ui| {
                caption(
                    ui,
                    tr("Turn on the light and UnSynapsed override to identify a section."),
                );
                if ui.link(tr("Lighting")).clicked() {
                    *lighting_tab = true;
                }
            });
        }
    });
}
