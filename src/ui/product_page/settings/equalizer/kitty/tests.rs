use super::*;
use crate::catalog::{ble::equalizer::Side, units::Unit};
use crate::ui::offscreen_frame;
use crate::worker::{Reply, Worker, script::Script};
use eframe::egui::{Context, Event, PointerButton, Pos2, RawInput, Rect, Shape, vec2};

type Pair = [(u8, [i8; 10]); 2];
const FLAT: Pair = [(0, [0; 10]); 2];

fn rows(pair: Pair) -> Readings {
    Side::ALL
        .map(|side| {
            (
                side.control(),
                Ok(Value::BluetoothEq(Curve::simulated(side, pair))),
            )
        })
        .into()
}

struct View {
    ctx: Context,
    app: App,
    script: Script,
    form: Form,
    pid: u16,
    side: Side,
    _dir: tempfile::TempDir,
}

impl View {
    fn new(pid: u16, side: Side) -> Self {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        let (worker, script) = Worker::scripted();
        let dir = tempfile::tempdir().unwrap();
        app.worker = worker;
        app.test_desktop(&dir);
        app.hardware.connected.push(pid);
        app.hardware
            .arrivals
            .insert(pid, Unit::paired(pid, b"headset"));
        app.open_product(pid);
        app.hardware.started(pid);
        app.hardware.received(pid, Ok(rows(FLAT)));
        Self {
            ctx,
            app,
            script,
            form: Form::default(),
            pid,
            side,
            _dir: dir,
        }
    }

    fn panel(&self) -> &'static panels::Panel {
        let c = self.side.control();
        panels::for_tab(self.pid, c.tab_for(self.pid))
            .iter()
            .find(|g| g.title == c.label())
            .unwrap()
    }

    fn preview(&mut self, name: &str, gains: Option<[i32; 10]>) {
        let c = self.side.control();
        let mut eq = Editor::open(c.tab_for(self.pid), self.panel(), |_| None).unwrap();
        assert!(eq.select("", name));
        if let Some(levels) = gains {
            eq.edit(levels.to_vec());
        }
        self.form.saved = eq.preferences();
    }

    fn frame(&mut self, events: Vec<Event>) -> Vec<(String, Pos2)> {
        let panel = self.panel();
        let product = &PRODUCTS[&self.pid];
        let section = self.side.control().tab_for(self.pid);
        offscreen_frame(
            &self.ctx,
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(416., 960.))),
                events,
                focused: true,
                ..Default::default()
            },
            |ui| {
                self.app
                    .equalizer_card(ui, product, &mut self.form, section, panel)
            },
        )
        .shapes
        .into_iter()
        .filter_map(|item| {
            let Shape::Text(t) = item.shape else {
                return None;
            };
            Some((
                t.galley.text().to_owned(),
                t.visual_bounding_rect().center(),
            ))
        })
        .collect()
    }

    fn has(&mut self, label: &str) -> bool {
        self.frame(vec![]).iter().any(|(name, _)| name == label)
    }

    fn down(&mut self, label: &str) -> Pos2 {
        let labels = self.frame(vec![]);
        let pos = labels
            .iter()
            .find(|(name, _)| name == label)
            .unwrap_or_else(|| panic!("Missing {label} in {labels:?}"))
            .1;
        self.frame(vec![Event::PointerMoved(pos)]);
        self.button(pos, true);
        pos
    }

    fn button(&mut self, pos: Pos2, pressed: bool) {
        self.frame(vec![Event::PointerButton {
            pos,
            pressed,
            button: PointerButton::Primary,
            modifiers: Default::default(),
        }]);
    }

    fn click(&mut self, label: &str) {
        let pos = self.down(label);
        self.button(pos, false);
    }

    fn apply(&mut self, label: &str, previous: Pair, after: Pair) -> Curve {
        self.click(label);
        let Some((id, Job::Change(edit), unit)) = self.script.next_request() else {
            panic!("Expected a single EQ action for {label}")
        };
        assert_eq!(edit.pid, self.pid);
        assert_eq!(edit.control, self.side.control());
        assert_eq!(
            edit.previous,
            Value::BluetoothEq(Curve::simulated(self.side, previous))
        );
        assert_eq!(unit, Some(Unit::paired(self.pid, b"headset")));
        assert!(self.has(tr("Waiting for the device…")));
        self.script
            .deliver(Some(id), Reply::Controls(self.pid, Ok(rows(after))));
        self.app.replies();
        assert!(self.app.pending.is_none() && self.script.next_request().is_none());
        let Value::BluetoothEq(target) = edit.next else {
            panic!()
        };
        target
    }
}

#[test]
fn both_cards_recall_review_apply_and_restore_only_their_own_bank() {
    for pid in [0x309, 0x530, 0x534] {
        for side in Side::ALL {
            let mut view = View::new(pid, side);
            let original = view.app.library.clone();
            let mut active = FLAT;
            active[side as usize] = (255, [-2; 10]);
            let mut edited = active;
            edited[side as usize].1 = [4; 10];
            view.preview("Custom", Some([4; 10]));
            assert!(view.has(tr("Recall Custom")));
            assert!(!view.has(tr("Write preview to device")));
            assert!(view.script.next_request().is_none());
            let selection = view.apply(tr("Recall Custom"), FLAT, active);
            assert_eq!(selection.levels(), None);
            assert!(selection.custom());
            let actual = view.apply(tr("Write preview to device"), active, edited);
            assert_eq!(actual.levels(), Some([4; 10]));
            assert!(!view.has(tr("Write preview to device")));
            view.apply(tr("Restore headset EQ"), edited, active);
            view.apply(tr("Restore headset EQ"), active, FLAT);
            assert!(!view.has(tr("Restore headset EQ")));
            assert!(view.app.library == original);
        }
    }
}

#[test]
fn profile_gestures_stay_local_and_missing_companions_block_device_actions() {
    let mut view = View::new(0x534, Side::Mic);
    let before = view.app.library.clone();
    view.click(tr("Broadcast"));
    assert!(view.app.library != before);
    assert!(view.script.next_request().is_none());
    let name = trf!("Apply {0} on headset", tr("Broadcast"));
    let pos = view.down(&name);
    let mut changed = FLAT;
    changed[0] = (255, [1; 10]);
    view.app.hardware.received(view.pid, Ok(rows(changed)));
    view.button(pos, false);
    assert!(view.script.next_request().is_none());
    let mut missing = rows(FLAT);
    missing[0].1 = Err("timeout".into());
    view.app.hardware.received(view.pid, Ok(missing));
    assert!(!view.has(&name));
    view.click(tr("Read controls"));
    let Some((id, Job::Inspect(pid), arrival)) = view.script.next_request() else {
        panic!()
    };
    assert_eq!(arrival, Some(Unit::paired(pid, b"headset")));
    view.script
        .deliver(Some(id), Reply::Controls(pid, Ok(rows(FLAT))));
    view.app.replies();
    let after = [(0, [0; 10]), (2, [1; 10])];
    let chosen = view.apply(&name, FLAT, after);
    assert_eq!(chosen.name(), "Broadcast");
    assert_eq!(chosen.levels(), None);
    assert!(view.has(tr("Restore headset EQ")));
    view.app.hardware.discovered(Ok(vec![]));
    assert!(view.app.hardware.bluetooth_eq.is_none());
    assert!(!view.has(tr("Restore headset EQ")));
}

#[test]
fn a_recovery_read_never_arms_restore_and_a_usb_arrival_cannot_use_bluetooth_eq() {
    let mut v = View::new(0x530, Side::Playback);
    v.preview("Amplified", None);
    let label = trf!("Apply {0} on headset", tr("Amplified"));
    v.click(&label);
    let Some((id, Job::Change(_), _)) = v.script.next_request() else {
        panic!()
    };
    let active = [(1, [0; 10]), (0, [0; 10])];
    v.script.deliver(
        Some(id),
        Reply::RefreshedAfterError(v.pid, rows(active), "Lost ack".into()),
    );
    v.app.replies();
    assert!(v.app.hardware.bluetooth_eq.is_none());
    assert!(!v.has(tr("Restore headset EQ")));
    v.app
        .hardware
        .arrivals
        .insert(v.pid, Unit::new(v.pid, b"headset", 2));
    v.app.hardware.received(v.pid, Ok(rows(FLAT)));
    assert!(!v.has(&label));
    assert!(!v.has(tr("Read controls")));
    assert!(v.script.next_request().is_none());
}

#[test]
fn importing_one_custom_curve_survives_reopening_local_preferences_without_hardware_settings() {
    let mut view = View::new(0x309, Side::Playback);
    let mut live = [(255, [-3; 10]), (255, [4; 10])];
    for side in Side::ALL {
        view.side = side;
        view.form = Form::default();
        view.app.hardware.received(view.pid, Ok(rows(live)));
        view.click(tr("Use device curve"));
        assert!(view.script.next_request().is_none());
    }
    let saved = view.app.library.products.get(&view.pid).unwrap();
    let preferences = &saved.preferences[&saved.selected];
    for side in Side::ALL {
        view.side = side;
        let panel = view.panel();
        let eq = Editor::open(side.control().tab_for(view.pid), panel, |k| {
            preferences.get(k)
        })
        .unwrap();
        assert_eq!(eq.title(), "Custom");
        assert_eq!(eq.gains(), live[side as usize].1.map(i32::from));
    }
    assert!(saved.settings.values().all(|v| v.is_empty()));
    live[1] = (1, [1; 10]);
    view.app.hardware.received(view.pid, Ok(rows(live)));
    view.frame(vec![]);
    assert!(view.app.hardware.bluetooth_eq.is_none());
    assert!(view.script.next_request().is_none());
}

#[test]
fn translated_headset_actions_fit_a_narrow_card() {
    use crate::ui::style::{configure, configure_fonts};
    use eframe::egui::ViewportId;
    let mut v = View::new(0x530, Side::Playback);
    configure(&v.ctx);
    let initial = Language::current();
    let p = &PRODUCTS[&v.pid];
    let panel = v.panel();
    for &language in Language::ALL {
        language.activate();
        configure_fonts(&v.ctx);
        for (preset, action) in [
            ("Custom", tr("Recall Custom").to_owned()),
            (
                "Enhanced Clarity",
                trf!("Apply {0} on headset", tr("Enhanced Clarity")),
            ),
        ] {
            v.preview(preset, None);
            let mut input = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(340., 1400.))),
                ..Default::default()
            };
            input
                .viewports
                .get_mut(&ViewportId::ROOT)
                .unwrap()
                .native_pixels_per_point = Some(1.5);
            let frame = offscreen_frame(&v.ctx, input, |ui| {
                v.app.equalizer_card(ui, p, &mut v.form, "Sound", panel);
            });
            let mut found = false;
            for item in frame.shapes {
                if let Shape::Text(t) = item.shape
                    && t.galley.text() == action
                {
                    found = true;
                    assert!(
                        item.clip_rect
                            .expand(2.)
                            .contains_rect(t.visual_bounding_rect()),
                        "{language:?} {action} clipped at {:?}",
                        t.visual_bounding_rect()
                    );
                }
            }
            assert!(found, "{language:?} {action}");
        }
        assert!(v.script.next_request().is_none());
    }
    initial.activate();
}
