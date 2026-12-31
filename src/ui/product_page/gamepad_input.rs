//! Opt-in, page-scoped controller snapshots. Never infer legends from
//! indices: drivers may order or combine the same physical inputs differently.
mod clutch;
mod identify;
mod meters;
use super::{App, PRODUCTS, Product, Screen};
use crate::{
    catalog::{
        gamepad::input::{self, Failure, Mapped, Reading, Session},
        units::Unit,
    },
    i18n::tr,
    ui::style::*,
};
use eframe::egui::*;
use std::time::Duration;

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
enum Target {
    #[default]
    Overview,
    Triggers,
    Sticks,
    Dpad,
}

impl Target {
    fn tab(p: &Product, section: &str) -> Option<Self> {
        let has = |group| {
            p.controls
                .iter()
                .any(|c| matches!(c, crate::catalog::Control::Gamepad(s) if s.group() == group))
        };
        match section {
            "Overview" => Some(Self::Overview),
            "Customize" if has("D-pad Directions") || has("SOCD Settings") => Some(Self::Dpad),
            "Thumbsticks" if has("Deadzone") => Some(Self::Sticks),
            "Triggers" if has("Left Trigger Mode") && has("Right Trigger Mode") => {
                Some(Self::Triggers)
            }
            _ => None,
        }
    }
    fn named(self, mapping: Mapped) -> bool {
        match self {
            Self::Overview => false,
            Self::Dpad => mapping.dpad.is_some(),
            Self::Sticks => mapping.sticks.is_some(),
            Self::Triggers => mapping.triggers.is_some(),
        }
    }
    fn label(self) -> &'static str {
        match self {
            Self::Overview => "Test inputs",
            Self::Dpad => "D-pad",
            Self::Sticks => "Thumbsticks",
            Self::Triggers => "Triggers",
        }
    }
}

#[derive(Default)]
pub(super) struct Test {
    target: Target,
    guide: Option<identify::Guide>,
    session: Option<Session>,
    last: Option<Reading>,
    error: Option<(Unit, Failure)>,
}

impl Test {
    fn unit(&self) -> Option<Unit> {
        self.session
            .as_ref()
            .map(|s| s.unit)
            .or(self.error.map(|(u, _)| u))
    }

    fn mapped(&self) -> Option<Mapped> {
        let sample = self.last.as_ref()?;
        if self.target.named(sample.mapped) {
            return Some(sample.mapped);
        }
        self.guide.as_ref()?.confirmed(self.target, sample)
    }

    fn layout_changed(&self, next: &Reading) -> bool {
        self.last.as_ref().is_some_and(|last| {
            last.axes.len() != next.axes.len()
                || last.buttons.len() != next.buttons.len()
                || last.hats.len() != next.hats.len()
                || self.target.named(last.mapped) != self.target.named(next.mapped)
        })
    }

    fn poll(&mut self, ctx: &Context) {
        let Some(session) = &mut self.session else {
            return;
        };
        let unit = session.unit;
        let result = session.poll().and_then(|sample| {
            if sample.as_ref().is_some_and(|s| self.layout_changed(s)) {
                Err(Failure::Changed)
            } else {
                Ok(sample)
            }
        });
        match result {
            Ok(Some(reading)) => {
                if let Some(guide) = &mut self.guide {
                    guide.sample(self.target, &reading);
                }
                self.last = Some(reading);
            }
            Ok(None) => (),
            Err(e) => {
                *self = Self {
                    target: self.target,
                    error: Some((unit, e)),
                    ..Default::default()
                };
                return;
            }
        }
        ctx.request_repaint_after(Duration::from_millis(30));
    }
}

impl App {
    fn pad_target(&self, pid: u16) -> Option<Target> {
        let p = PRODUCTS.get(&pid)?;
        Target::tab(p, p.tabs().get(self.product.section)?)
    }
    fn live_pad_unit(&self, ctx: &Context, pid: u16) -> Option<Unit> {
        if self.page != Screen::Product
            || self.closing
            || self.exit_after_io
            || !self.inventory_available()
            || self.product.preview
            || self.product.assigning()
            || self.catalog_preview(pid)
            || self.product.memory.open
            || self.product.manage
            || self.confirmation.is_some()
            || self.import_modal()
            || self.updates.modal()
            || self.onboard.is_some()
            || self.hardware.selected != Some(pid)
            || !self.product.opened(pid)
            || !self.hardware.connected.contains(&pid)
            || !input::supported(pid)
            || self.pad_target(pid).is_none()
            || !ctx.input(|i| i.focused && i.viewport().minimized != Some(true))
        {
            return None;
        }
        self.hardware.arrival(pid).filter(|u| {
            u.pid == pid
                && !u.bluetooth
                && *u != u.persistent()
                && !self
                    .hardware
                    .units
                    .iter()
                    .any(|other| other.pid == pid && other != u)
        })
    }

    pub(in crate::ui) fn guard_pad_input(&mut self, ctx: &Context) {
        if let Some(unit) = self.product.input_test.unit()
            && (self.live_pad_unit(ctx, unit.pid) != Some(unit)
                || self.pad_target(unit.pid) != Some(self.product.input_test.target))
        {
            self.product.input_test = Test::default();
        }
    }

    pub(super) fn controller_input_test(&mut self, ui: &mut Ui, p: &Product) {
        self.pad_test(ui, p, Target::Overview);
    }

    pub(super) fn controller_tuning_test(&mut self, ui: &mut Ui, p: &Product, section: &str) {
        if let Some(target) = Target::tab(p, section).filter(|target| *target != Target::Overview) {
            card(ui, |ui| {
                heading(
                    ui,
                    &format!("{} · {}", tr("Test inputs"), tr(target.label())),
                );
                self.pad_test(ui, p, target);
            });
        }
    }

    pub(super) fn controller_meter(&self, ui: &mut Ui, p: &Product, group: &str) {
        let test = &self.product.input_test;
        if test.unit().is_none_or(|unit| unit.pid != p.pid) || test.session.is_none() {
            return;
        }
        if group == "SOCD Settings" && p.controls.iter()
            .any(|c| matches!(c, crate::catalog::Control::Gamepad(s) if s.group() == "D-pad Directions")) {
            return;
        }
        if let Some(mapped) = test.mapped() {
            meters::card(ui, group, mapped);
        }
    }

    fn pad_test(&mut self, ui: &mut Ui, p: &Product, target: Target) {
        self.guard_pad_input(ui.ctx());
        let unit = self
            .live_pad_unit(ui.ctx(), p.pid)
            .filter(|_| self.pad_target(p.pid) == Some(target));
        let test = &mut self.product.input_test;
        caption(
            ui,
            tr(
                "Shows the controls your system reports. Leaving this page or switching apps stops the test.",
            ),
        );
        ui.add_space(6.);
        if test.session.is_some() {
            if command(ui, tr("Stop test")).clicked() {
                *test = Test::default();
                return;
            }
        } else if primary(ui, tr("Start test"), unit.is_some())
            && let Some(unit) = unit
        {
            *test = match Session::start(unit) {
                Ok(session) => Test {
                    target,
                    session: Some(session),
                    ..Default::default()
                },
                Err(e) => Test {
                    target,
                    error: Some((unit, e)),
                    ..Default::default()
                },
            };
        }
        test.poll(ui.ctx());
        if let Some((_, error)) = test.error {
            caption(
                ui,
                match error {
                    Failure::Unavailable => tr(
                        "No controller data. Check that your system recognizes just one controller of this model.",
                    ),
                    Failure::Changed => tr("Connection changed. Check again."),
                    Failure::Access => tr("Controller input access is unavailable."),
                },
            );
        } else if let Some(sample) = &test.last {
            if target == Target::Overview {
                meters::preview(ui, sample.mapped);
                values(ui, sample);
            } else if !target.named(sample.mapped) {
                if let Some(guide) = &mut test.guide {
                    if !guide.show(ui, target, sample) {
                        test.guide = None;
                    }
                } else if target.can_identify(sample)
                    && command(ui, tr("Identify controls…")).clicked()
                {
                    test.guide = Some(identify::Guide::default());
                }
                if test.mapped().is_none() {
                    values(ui, sample);
                }
            }
        } else if test.session.is_some() {
            caption(ui, tr("Reading…"));
        } else if !self.hardware.connected.contains(&p.pid) {
            caption(ui, tr("Connect the device by USB or its receiver to test."));
        } else if self.hardware.arrival(p.pid).is_none() {
            caption(ui, tr("Reconnect one compatible USB device, then refresh."));
        } else if self.product.preview {
            caption(ui, tr("Preview"));
        }
    }
}

fn values(ui: &mut Ui, sample: &Reading) {
    ui.add_space(6.);
    if !sample.buttons.is_empty() {
        caption(ui, tr("Buttons"));
        let available = ui.available_width() + 5.;
        let capacity = ((available / 34.) as usize).max(1);
        let count = sample.buttons.len();
        let columns = count.div_ceil(count.div_ceil(capacity));
        let width = (available / columns as f32 - 5.).clamp(1., 50.);
        for (row, buttons) in sample.buttons.chunks(columns).enumerate() {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 5.;
                for (i, &down) in buttons.iter().enumerate() {
                    let (r, _) = ui.allocate_exact_size(vec2(width, 25.), Sense::hover());
                    ui.painter()
                        .rect_filled(r, 4, if down { GREEN } else { TILE });
                    text(
                        ui,
                        r.center(),
                        Align2::CENTER_CENTER,
                        row * columns + i + 1,
                        13.,
                        if down { BLACK } else { INK },
                    );
                }
            });
        }
    }
    if !sample.axes.is_empty() {
        ui.add_space(6.);
        caption(ui, tr("Axes"));
        for (i, &axis) in sample.axes.iter().enumerate() {
            let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 18.), Sense::hover());
            text(ui, row.left_center(), Align2::LEFT_CENTER, i + 1, 13., INK);
            let track = Rect::from_center_size(
                row.center() - vec2(13., 0.),
                vec2((row.width() - 76.).max(1.), 6.),
            );
            ui.painter().rect_filled(track, 3, TILE);
            let mut bar = track;
            bar.set_width(track.width() * axis);
            ui.painter().rect_filled(bar, 3, GREEN);
            text(
                ui,
                row.right_center(),
                Align2::RIGHT_CENTER,
                format!("{:.1}%", axis * 100.),
                13.,
                INK,
            );
        }
    }
    if !sample.hats.is_empty() {
        ui.add_space(6.);
        caption(ui, tr("Directional switches"));
        ui.horizontal_wrapped(|ui| {
            for (i, &hat) in sample.hats.iter().enumerate() {
                let (r, _) = ui.allocate_exact_size(vec2(59., 34.), Sense::hover());
                ui.painter().rect_filled(r, 4, TILE);
                text(
                    ui,
                    r.left_center() + vec2(12., 0.),
                    Align2::CENTER_CENTER,
                    i + 1,
                    13.,
                    INK,
                );
                let center = r.right_center() - vec2(19., 0.);
                if hat == 0 {
                    ui.painter().circle_filled(center, 3., SOFT);
                } else {
                    let angle = (f32::from(hat) - 3.) * std::f32::consts::FRAC_PI_4;
                    let vector = Vec2::angled(angle) * 18.;
                    ui.painter()
                        .arrow(center - vector / 2., vector, Stroke::new(2., GREEN));
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::offscreen_frame;

    fn setup(ctx: &Context, pid: u16) -> (App, Unit) {
        configure(ctx);
        let mut app = App::workspace(ctx);
        let unit = Unit::new(pid, b"pad", 1);
        app.hardware.connected.push(pid);
        app.hardware.arrivals.insert(pid, unit);
        app.open_product(pid);
        app.open_section(PRODUCTS[&pid].tabs().len() - 1);
        (app, unit)
    }

    fn has(frame: &FullOutput, label: &str) -> bool {
        frame
            .shapes
            .iter()
            .any(|s| matches!(&s.shape, Shape::Text(t) if t.galley.text() == label))
    }

    fn sample() -> Reading {
        Reading {
            buttons: (0..14).map(|n| matches!(n, 0 | 1 | 6)).collect(),
            axes: vec![0.21, 0.66, 0.5, 0.5, 0.0, 0.875],
            hats: vec![2],
            mapped: Default::default(),
        }
    }

    #[test]
    fn usb_controller_overview_is_opt_in_and_offline_safe() {
        let ctx = Context::default();
        let (mut app, unit) = setup(&ctx, 0x0a15);
        let render = |app: &mut App| {
            offscreen_frame(
                &ctx,
                RawInput {
                    screen_rect: Some(rect(Pos2::ZERO, 0., 0., 1000., 680.)),
                    ..Default::default()
                },
                |ui| app.product_page(ui),
            )
        };
        let frame = render(&mut app);
        assert!(has(&frame, tr("Start test")));
        assert!(!has(
            &frame,
            tr("This connection supports identification only.")
        ));
        assert_eq!(app.live_pad_unit(&ctx, unit.pid), Some(unit));
        assert!(!app.hardware.pending_read(unit.pid));
        assert!(app.product.input_test.session.is_none());
        app.product.input_test.session = Some(Session::simulated(unit, sample()));
        let until = std::time::Instant::now() + Duration::from_secs(3);
        while app.product.input_test.last.is_none() {
            assert!(std::time::Instant::now() < until);
            let frame = render(&mut app);
            assert!(has(&frame, tr("Stop test")));
            std::thread::sleep(Duration::from_millis(2));
        }
        assert!(has(&render(&mut app), "87.5%"));
        app.hardware.connected.clear();
        let frame = render(&mut app);
        assert!(app.product.input_test.last.is_none());
        assert!(app.product.input_test.session.is_none());
        assert!(has(
            &frame,
            tr("Connect the device by USB or its receiver to test.")
        ));
        assert_eq!(app.live_pad_unit(&ctx, unit.pid), None);
    }

    #[test]
    fn controller_state_cannot_survive_focus_loss_tab_change_or_replug() {
        let ctx = Context::default();
        let (mut app, unit) = setup(&ctx, 0x1013);
        let active = |app: &mut App, focus: bool| {
            app.product.input_test.session = Some(Session::simulated(unit, sample()));
            offscreen_frame(
                &ctx,
                RawInput {
                    focused: focus,
                    ..Default::default()
                },
                |ui| app.guard_pad_input(ui.ctx()),
            );
            app.product.input_test.unit()
        };
        assert_eq!(active(&mut app, true), Some(unit));
        assert_eq!(active(&mut app, false), None);
        assert_eq!(active(&mut app, true), Some(unit));
        app.open_section(0);
        assert!(app.product.input_test.unit().is_none());
        assert_eq!(active(&mut app, true), None);
        app.open_section(PRODUCTS[&unit.pid].tabs().len() - 1);
        app.hardware
            .arrivals
            .insert(unit.pid, Unit::new(unit.pid, b"pad", 2));
        assert_eq!(active(&mut app, true), None);
        app.hardware.arrivals.insert(unit.pid, unit);
        app.product.preview = true;
        assert_eq!(active(&mut app, true), None);
        app.product.preview = false;
        app.page = Screen::Devices;
        assert_eq!(active(&mut app, true), None);
    }

    fn named() -> Reading {
        Reading {
            mapped: Mapped {
                sticks: Some([[0.125, -0.75], [0., 1.]]),
                triggers: Some([0.375, 0.875]),
                dpad: Some([true, false, true, false]),
            },
            ..sample()
        }
    }

    #[test]
    fn settings_tests_are_limited_to_the_corresponding_pc_cards() {
        let mut counts = [0; 3];
        for p in PRODUCTS.values() {
            for section in p.tabs() {
                match Target::tab(p, section) {
                    Some(Target::Triggers) => {
                        counts[0] += 1;
                        assert_eq!(section, "Triggers");
                        assert_ne!(p.pid, 0xa5a);
                    }
                    Some(Target::Sticks) => {
                        counts[1] += 1;
                        assert_eq!(section, "Thumbsticks");
                    }
                    Some(Target::Dpad) => {
                        counts[2] += 1;
                        assert_eq!(section, "Customize");
                    }
                    _ => continue,
                }
                assert!(input::supported(p.pid) && !p.controller_mode_only());
            }
        }
        assert_eq!(counts, [14, 15, 16]);
    }

    #[test]
    fn live_meters_follow_the_card_and_stop_on_tab_focus_or_identity_change() {
        let ctx = Context::default();
        let (mut app, unit) = setup(&ctx, 0xa74);
        let p = &PRODUCTS[&unit.pid];
        for (target, section, group, expected) in [
            (
                Target::Sticks,
                "Thumbsticks",
                "Deadzone",
                "X +12.5%   Y -75.0%",
            ),
            (Target::Triggers, "Triggers", "Left Trigger Mode", "37.5%"),
            (Target::Triggers, "Triggers", "Right Trigger Mode", "87.5%"),
            (Target::Dpad, "Customize", "D-pad Directions", "D-pad"),
        ] {
            app.open_section(p.tabs().iter().position(|s| *s == section).unwrap());
            assert!(app.product.input_test.unit().is_none());
            let render = |app: &mut App, focused| {
                offscreen_frame(
                    &ctx,
                    RawInput {
                        focused,
                        screen_rect: Some(rect(Pos2::ZERO, 0., 0., 450., 900.)),
                        ..Default::default()
                    },
                    |ui| {
                        app.controller_tuning_test(ui, p, section);
                        app.controller_meter(ui, p, group);
                    },
                )
            };
            let frame = render(&mut app, true);
            assert!(has(&frame, tr("Start test")));
            assert!(!has(&frame, tr(expected)));
            let start = |app: &mut App, sample: Reading| {
                app.product.input_test = Test {
                    target,
                    session: Some(Session::simulated(unit, sample.clone())),
                    last: Some(sample),
                    ..Default::default()
                };
            };
            start(&mut app, named());
            let frame = render(&mut app, true);
            assert!(has(&frame, tr("Stop test")));
            assert!(has(&frame, tr(expected)), "{group}");
            assert!(!has(&frame, tr("Identify controls…")));
            render(&mut app, false);
            assert!(app.product.input_test.last.is_none());
            start(&mut app, sample());
            let raw = render(&mut app, true);
            assert!(has(&raw, tr("Identify controls…")) && has(&raw, tr("Axes")));
            app.product.input_test.guide = Some(Default::default());
            app.hardware.units.push(Unit::new(unit.pid, b"other", 2));
            render(&mut app, true);
            assert!(
                app.product.input_test.unit().is_none() && app.product.input_test.guide.is_none()
            );
            app.hardware.units.clear();
            start(&mut app, named());
            app.product.selected_catalog_profile();
            assert!(app.product.input_test.unit().is_none());
            start(&mut app, named());
            app.open_section(p.tabs().len() - 1);
            assert!(app.product.input_test.unit().is_none());
        }
    }

    #[test]
    fn the_real_settings_cards_include_live_values_without_starting_a_job() {
        let ctx = Context::default();
        let (mut app, unit) = setup(&ctx, 0x1027);
        let p = &PRODUCTS[&unit.pid];
        let (worker, script) = crate::ui::Worker::scripted();
        app.worker = worker;
        app.hardware.discard_read(unit.pid);
        for (section, label) in [
            ("Customize", "D-pad"),
            ("Triggers", "37.5%"),
            ("Thumbsticks", "X +12.5%   Y -75.0%"),
        ] {
            app.open_section(p.tabs().iter().position(|t| *t == section).unwrap());
            app.product.input_test = Test {
                target: app.pad_target(unit.pid).unwrap(),
                session: Some(Session::simulated(unit, named())),
                last: Some(named()),
                ..Default::default()
            };
            let out = offscreen_frame(
                &ctx,
                RawInput {
                    focused: true,
                    screen_rect: Some(rect(Pos2::ZERO, 0., 0., 1050., 2250.)),
                    ..Default::default()
                },
                |ui| app.setting_cards(ui, p, section, section == "Customize"),
            );
            assert!(has(&out, tr("Stop test")), "{section}");
            assert!(has(&out, tr(label)), "{section} {label}");
            if section == "Thumbsticks" {
                assert!(has(&out, tr("Assign a control…")));
            }
            assert!(script.next_request().is_none());
        }
    }

    #[test]
    fn a_mapping_or_layout_change_invalidates_session_labels() {
        let current = Test {
            target: Target::Sticks,
            last: Some(sample()),
            ..Default::default()
        };
        assert!(!current.layout_changed(&sample()));
        assert!(current.layout_changed(&named()));
        let mut changed = sample();
        changed.axes.remove(0);
        assert!(current.layout_changed(&changed));
    }

    #[test]
    fn narrow_controller_meters_show_localized_names_and_keep_raw_values() {
        use crate::i18n::Language;
        let ctx = Context::default();
        configure(&ctx);
        for &language in Language::ALL {
            language.activate();
            configure_fonts(&ctx);
            let result = offscreen_frame(
                &ctx,
                RawInput {
                    screen_rect: Some(rect(Pos2::ZERO, 0., 0., 230., 1000.)),
                    ..Default::default()
                },
                |ui| {
                    meters::preview(ui, named().mapped);
                    assert!(ui.min_rect().width() <= 231., "{language:?}");
                },
            );
            for label in [
                "Left Trigger",
                "Right Trigger",
                "Left Thumbstick",
                "Right Thumbstick",
                "D-pad",
            ] {
                assert!(has(&result, tr(label)), "{language:?} {label}");
            }
            assert!(has(&result, "87.5%") && has(&result, "37.5%"));
            if language == Language::Japanese {
                assert_ne!(tr("Identify controls…"), "Identify controls…");
            }
        }
        Language::English.activate();
    }

    #[test]
    fn readout_shows_only_the_supplied_controls() {
        let ctx = Context::default();
        configure(&ctx);
        let render = |sample| {
            offscreen_frame(
                &ctx,
                RawInput {
                    screen_rect: Some(rect(Pos2::ZERO, 0., 0., 350., 680.)),
                    ..Default::default()
                },
                |ui| values(ui, &sample),
            )
        };
        let frame = render(Reading {
            buttons: vec![true, false],
            axes: vec![0.625],
            hats: vec![0, 7],
            mapped: Default::default(),
        });
        for label in ["Buttons", "Axes", "Directional switches", "62.5%"] {
            assert!(has(&frame, tr(label)), "{label}");
        }
        let frame = render(Reading {
            buttons: vec![false; 12],
            axes: vec![],
            hats: vec![],
            mapped: Default::default(),
        });
        assert!(has(&frame, "12"));
        assert!(!has(&frame, tr("Axes")));
        assert!(!has(&frame, tr("Directional switches")));
    }
}
