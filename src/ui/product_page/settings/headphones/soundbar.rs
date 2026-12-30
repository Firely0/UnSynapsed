//! The two base V2 routes select the THXv3 renderer in task 3487.
//! Neither registers useHardwareEqualizer, useEqualizerOBM or
//! enableSwitchFWState. The same bundle's THXv4 firmware hooks and
//! the Pro/X 6259 banks do not authorize a USB EQ command here.
use super::*;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Comparison {
    original: Mix,
    matched: Mix,
    bypass: Mix,
}

impl Comparison {
    fn new(p: &Product, original: Mix) -> Option<Self> {
        let plan = original.headphones?;
        if !matches!(p.pid, 0x532 | 0x5a3)
            || !local_eq(p)
            || original.blade.is_some()
            || original.mic.is_some()
            || original.mute
            || original.master == 0
            || plan.enabled
            || plan.eq == [0; 10]
        {
            return None;
        }
        // Reuse the measured stereo reference without changing Center
        // Focus or any other effect. The matched pair only attenuates.
        let [wet, dry] = original.title_pair(false, [plan.eq, [0; 10]])?;
        Some(Self {
            original,
            matched: Mix {
                master: wet.master,
                ..original
            },
            bypass: Mix {
                master: dry.master,
                headphones: Some(Plan {
                    eq: [0; 10],
                    ..plan
                }),
                ..original
            },
        })
    }

    fn current(self, p: &Product, session: &Session, profile: &str) -> Option<Mix> {
        let route = session.route;
        if !session.opened()
            || session.mode != Mode::Live
            || session.profile != profile
            || route.pid != p.pid
            || route.front.is_some()
            || route.source? == route.rear?
        {
            return None;
        }
        session
            .active_mix()
            .filter(|mix| [self.original, self.matched, self.bypass].contains(mix))
    }
}

pub(super) fn compare(ui: &mut Ui, app: &App, p: &Product, form: &Form, session: &Session) {
    if !matches!(p.pid, 0x532 | 0x5a3) || !session.opened() {
        return;
    }
    let profile = app
        .library
        .products
        .get(&p.model)
        .map_or("Default", |set| set.selected.as_str());
    let Some(pair) = Comparison::new(p, app.tuned(p, form, Mode::Live)) else {
        return;
    };
    let Some(current) = pair.current(p, session, profile) else {
        return;
    };
    caption(
        ui,
        tr(
            "Compare at matched levels. Other effects stay active. Turn off external EQs before comparing.",
        ),
    );
    ui.horizontal_wrapped(|ui| {
        for (label, mix) in [
            ("With local EQ", pair.matched),
            ("Bypass local EQ", pair.bypass),
        ] {
            if ui.selectable_label(current == mix, tr(label)).clicked()
                && current != mix
                && pair.current(p, session, profile) == Some(current)
            {
                session.update(mix);
            }
        }
        if current != pair.original
            && command(ui, tr("End comparison")).clicked()
            && pair.current(p, session, profile) == Some(current)
        {
            session.update(pair.original);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::PRODUCTS;

    fn mix() -> Mix {
        Mix {
            master: 86,
            rear: 100,
            headphones: Some(Plan {
                enabled: false,
                eq: [-7, 4, 3, 2, 8, 12, 3, 7, 1, 3],
                voice: 100,
                ..Default::default()
            }),
            ..Default::default()
        }
    }

    #[test]
    fn soundbar_buttons_change_the_active_monitor_and_leave_the_saved_curve_alone() {
        use crate::{equalizer::Editor, ui::offscreen_frame};
        use egui::{Context, Event, PointerButton, Pos2, RawInput, Rect, Shape, vec2};
        for pid in [0x532, 0x5a3] {
            let ctx = Context::default();
            let app = App::workspace(&ctx);
            let p = &PRODUCTS[&pid];
            let (section, panel) = game_audio::equalizer(p.model).unwrap();
            let mut eq = Editor::open(section, panel, |_| None).unwrap();
            eq.edit(vec![6; 10]);
            let form = Form {
                saved: eq.preferences(),
                ..Default::default()
            };
            let base = app.tuned(p, &form, Mode::Live);
            let pair = Comparison::new(p, base).unwrap();
            assert!(pair.matched.master < base.master);
            let session = Session::simulated_monitor(pid, base);
            let draw = |events| {
                offscreen_frame(
                    &ctx,
                    RawInput {
                        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(760., 200.))),
                        events,
                        ..Default::default()
                    },
                    |ui| compare(ui, &app, p, &form, &session),
                )
                .shapes
                .into_iter()
                .filter_map(|s| match s.shape {
                    Shape::Text(t) => Some((
                        t.galley.text().to_owned(),
                        t.visual_bounding_rect().center(),
                    )),
                    _ => None,
                })
                .collect::<Vec<_>>()
            };
            assert!(!draw(vec![]).iter().any(|(s, _)| s == "End comparison"));
            for (label, expected) in [
                ("Bypass local EQ", pair.bypass),
                ("With local EQ", pair.matched),
                ("End comparison", pair.original),
            ] {
                let labels = draw(vec![]);
                let pos = labels
                    .iter()
                    .find(|(s, _)| s == label)
                    .unwrap_or_else(|| panic!("Missing {label} in {labels:?}"))
                    .1;
                draw(vec![Event::PointerMoved(pos)]);
                for pressed in [true, false] {
                    draw(vec![Event::PointerButton {
                        pos,
                        pressed,
                        button: PointerButton::Primary,
                        modifiers: Default::default(),
                    }]);
                }
                assert_eq!(session.active_mix(), Some(expected), "{label}");
                assert_eq!(app.tuned(p, &form, Mode::Live), base);
                assert_eq!(form.saved, eq.preferences());
            }
            session.stop();
            assert!(draw(vec![]).is_empty());
        }
    }

    #[test]
    fn matched_soundbar_comparison_replaces_only_one_local_curve() {
        for p in PRODUCTS.values() {
            let pair = Comparison::new(p, mix());
            assert_eq!(
                pair.is_some(),
                matches!(p.pid, 0x532 | 0x5a3),
                "{:04X}",
                p.pid
            );
            let Some(pair) = pair else {
                continue;
            };
            let active = mix();
            for m in [pair.matched, pair.bypass] {
                assert!(m.valid() && m.master <= active.master);
                let mut restored = m;
                restored.master = active.master;
                restored.headphones.as_mut().unwrap().eq = active.headphones.unwrap().eq;
                assert_eq!(restored, active);
            }
            assert_eq!(pair.matched.headphones, active.headphones);
            assert_eq!(pair.bypass.headphones.unwrap().eq, [0; 10]);
            assert!(Comparison::new(p, pair.bypass).is_none());
            let mut session = Session::simulated_monitor(p.pid, active);
            for m in [pair.bypass, pair.matched, pair.original] {
                assert!(pair.current(p, &session, "Default").is_some());
                session.update(m);
                assert_eq!(pair.current(p, &session, "Default"), Some(m));
            }
            assert_eq!(pair.current(p, &session, "Other"), None);
            session.update(Mix { rear: 40, ..active });
            assert!(pair.current(p, &session, "Default").is_none());
            session.update(active);
            session.route.rear = session.route.source;
            assert!(pair.current(p, &session, "Default").is_none());
            session.route.rear = Some([2; 32]);
            session.stop();
            assert!(pair.current(p, &session, "Default").is_none());
        }
    }
}
