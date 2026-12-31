//! A keypad can follow a native mouse modifier without borrowing an F-key.
//! Require a fresh press and release on this connection before remembering
//! the link. The same live observer can serve more than one keypad.
use super::*;
use crate::catalog::{
    onboard::local::mouse_shift::{
        Check as Progress, Hold, MAX_READS_PER_SECOND, Problem, Source, Status, Watch,
    },
    units::Unit,
};
use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};

struct Check {
    target: Unit,
    profile: String,
    mouse: Source,
    started: Instant,
    progress: Progress,
}
#[derive(Default)]
pub(in crate::ui) struct MouseShifts {
    watching: BTreeMap<Source, Watch>,
    check: Option<Check>,
}

fn source_name(pid: u16, usb: u16) -> String {
    let (Some(product), Some(endpoint)) = (PRODUCTS.get(&pid), PRODUCTS.get(&usb)) else {
        return "—".to_owned();
    };
    let mouse = product.name;
    if pid == usb {
        let connection = if product.variant == "Receiver" {
            tr("Receiver")
        } else {
            "USB"
        };
        format!("{mouse} · {connection} {usb:04X}")
    } else {
        format!("{mouse} · {} {usb:04X}", endpoint.name)
    }
}

fn direct_notice(ui: &mut Ui) {
    caption(
        ui,
        trf!(
            "Direct reads are experimental. During the check and while linked, UnSynapsed reads the mouse buttons up to {0} times per second. This may reduce battery life.",
            MAX_READS_PER_SECOND
        ),
    );
}

fn check_problem(ui: &mut Ui, problem: Problem) {
    caption(
        ui,
        tr(match problem {
            Problem::Open => {
                "No compatible input reports available. Check the connection, device mode and input permissions."
            }
            Problem::Lost => {
                "Cannot read the mouse buttons. Check USB access and reconnect the mouse."
            }
            Problem::Direct => "The mouse did not return a valid button report in time.",
            Problem::Unchanged => "The mouse answered, but Hypershift did not change.",
            Problem::Silent => {
                "The mouse button interface opened, but no special button reports arrived."
            }
            Problem::OtherButton => "Button reports arrived, but none confirmed Hypershift.",
            Problem::NoRelease => {
                "Hypershift was pressed, but no release was detected. Release the button and retry."
            }
            #[cfg(target_os = "linux")]
            Problem::Denied(_) => {
                "Linux denied access to this mouse’s button reports. Check USB input permissions."
            }
            #[cfg(target_os = "linux")]
            Problem::Driver => {
                "OpenRazer may be converting the mouse button reports to keystrokes."
            }
        }),
    );
    #[cfg(target_os = "linux")]
    if let Problem::Denied(Some(rule)) = problem {
        ui.collapsing(tr("Linux device permissions"), |ui| {
            caption(ui, tr("This optional rule lets apps in your desktop session read keystrokes and mouse input from this USB interface. Only use it on a trusted computer. Reconnect the device after running the command."));
            App::usb_access_command(ui, None, rule.command());
        });
    }
}

impl App {
    pub(in crate::ui::product_page) fn keypad_shift_hint(&self, p: &Product) -> &'static str {
        if (p.model == 0x2eb && self.local_stick_mode(p))
            || !p.layout().buttons.iter().any(|b| {
                crate::catalog::onboard::inputs::route(p, b)
                    .is_some_and(|r| r.local_modifier(p.model))
            })
        {
            return "To hold this layer, assign Hold Hypershift in App Shortcuts or link a mouse in Local playback.";
        }
        if crate::catalog::onboard::inputs::layer_target(p.model)
            && !self.hardware.radios.contains_key(&p.pid)
            && self.hardware.arrivals.contains_key(&p.pid)
            && (self
                .local_approvals()
                .get(&p.pid)
                .is_some_and(|a| a.mouse_shift.is_some())
                || !self.shift_sources().is_empty())
        {
            "Hold Hypershift on this device or a linked mouse. Manage links under Local playback."
        } else {
            "Hold a Standard key mapped to Hypershift to use this layer."
        }
    }

    fn shift_sources(&self) -> Vec<Source> {
        if !self.hardware.inventory_current {
            return Vec::new();
        }
        self.hardware
            .arrivals
            .iter()
            .filter_map(|(&id, &unit)| {
                if unit.pid != id || !self.hardware.connected.contains(&id) {
                    return None;
                }
                Source::identify(unit, self.hardware.receiver_slots.get(&id))
            })
            .collect()
    }

    fn shift_target(&self, pid: u16) -> Option<(&local::Automatic, &str)> {
        let p = PRODUCTS.get(&pid)?;
        if !crate::catalog::onboard::inputs::layer_target(p.model)
            || self.hardware.radios.contains_key(&pid)
            || !self.hardware.connected.contains(&pid)
        {
            return None;
        }
        let plan = self.local_approvals().get(&pid)?;
        let set = self.library.products.get(&p.model)?;
        plan.has_shift(set).then_some((plan, plan.target(set)))
    }

    pub(in crate::ui::product_page) fn mouse_hold(&self, pid: u16) -> Option<Hold> {
        let (plan, _) = self.shift_target(pid)?;
        let link = plan.mouse_shift.filter(|_| !plan.paused)?;
        self.mouse_shifts
            .watching
            .values()
            .find_map(|w| w.hold(link))
    }

    pub(super) fn opening_mouse_link(&self, pid: u16) -> bool {
        self.shift_target(pid)
            .and_then(|(a, _)| a.mouse_shift)
            .is_some_and(|link| {
                self.mouse_shifts
                    .watching
                    .iter()
                    .any(|(source, w)| source.matches(link) && w.status() == Status::Opening)
            })
    }

    pub(super) fn poll_mouse_shifts(&mut self, ctx: &Context) {
        if self.mouse_shifts.check.is_none()
            && self.mouse_shifts.watching.is_empty()
            && self
                .local_approvals()
                .values()
                .all(|a| a.mouse_shift.is_none())
        {
            return;
        }
        if self.closing
            || self.stopped
            || self.load_error.is_some()
            || self.recorder.is_some()
            || self.editor.game_take.is_some()
            || self.import_modal()
            || self.pair.busy()
            || !self.hardware.inventory_current
        {
            self.mouse_shifts = MouseShifts::default();
            return;
        }
        let sources = self.shift_sources();
        let mut needed = BTreeMap::new();
        if let Some(mut test) = self.mouse_shifts.check.take() {
            let pid = test.target.pid;
            let active = self.page == Screen::Product
                && self.product.opened(pid)
                && !self.product.preview
                && PRODUCTS[&pid].tabs().get(self.product.section) == Some(&"Customize")
                && ctx.input(|i| {
                    i.focused
                        && i.viewport().focused != Some(false)
                        && i.viewport().minimized != Some(true)
                })
                && !self.foreground_inputs(pid)
                && self
                    .playback
                    .get(&pid)
                    .is_none_or(local::Session::automatic)
                && self.hardware.arrivals.get(&pid) == Some(&test.target)
                && self.shift_target(pid).is_some_and(|(a, name)| {
                    !a.paused && a.mouse_shift.is_none() && name == test.profile
                })
                && sources.contains(&test.mouse.with_direct_read(false));
            if active {
                if !test.progress.finished()
                    && let Some(w) = self.mouse_shifts.watching.get(&test.mouse)
                {
                    test.progress = w.check(test.started);
                }
                // Keep the result on this arrival and profile, not the input
                // handle. An existing link on another keypad may still need it.
                if !test.progress.finished() {
                    needed.insert(test.mouse, None);
                    ctx.request_repaint_after(Duration::from_millis(65));
                }
                self.mouse_shifts.check = Some(test);
            }
        }
        for (&pid, plan) in self.local_approvals() {
            if let Some(link) = plan.mouse_shift
                && !plan.paused
                && self.shift_target(pid).is_some()
                && !self.foreground_inputs(pid)
                && !self.local_playback_inactive(pid)
                && self.playback_error(&PRODUCTS[&pid]).is_none()
                && !(self.product.opened(pid) && self.product.preview && self.product.edit_locally)
                && self
                    .playback
                    .get(&pid)
                    .is_none_or(local::Session::automatic)
                && let Some(s) = sources.iter().find_map(|s| s.for_link(link))
            {
                needed.insert(s, Some(link));
            }
        }
        self.mouse_shifts
            .watching
            .retain(|s, watch| needed.get(s).is_some_and(|&link| watch.accepts(link)));
        for (source, link) in needed {
            let w = self
                .mouse_shifts
                .watching
                .entry(source)
                .or_insert_with(|| Watch::start(source, link));
            if w.status() == Status::Opening {
                ctx.request_repaint_after(Duration::from_millis(65));
            }
        }
    }

    fn save_mouse_link(&mut self, pid: u16, plan: local::Automatic) {
        if self.stop_playback(pid) && self.save_local_approval(pid, plan) {
            self.playback_errors.remove(&pid);
            self.mouse_shifts.check = None;
        }
    }

    pub(super) fn mouse_shift_panel(&mut self, ui: &mut Ui, p: &Product) {
        let pid = p.pid;
        let Some((plan, name)) = self.shift_target(pid) else {
            return;
        };
        let candidates = self.shift_sources();
        let link = plan.mouse_shift;
        let asleep =
            self.hardware.inventory_current
                && self.hardware.receiver_slots.iter().any(|(&id, slots)| {
                    self.hardware.connected.contains(&id)
                        && self.hardware.arrivals.get(&id).is_some_and(|&unit| {
                            unit.pid == id && Source::asleep(unit, slots, link)
                        })
                });
        if candidates.is_empty() && link.is_none() && !asleep {
            return;
        }
        if link.is_none()
            && (plan.paused
                || self.product.preview
                || self.foreground_inputs(pid)
                || !self.hardware.arrivals.contains_key(&pid)
                || self.playback.get(&pid).is_some_and(|s| !s.automatic()))
        {
            return;
        }
        let (mut plan, profile) = (plan.clone(), name.to_owned());
        overline(ui, tr("Mouse Hypershift"));
        if asleep && !plan.paused {
            caption(ui, tr("Wake the mouse and refresh the device list."));
        }
        if let Some(link) = link {
            let row = self
                .mouse_shifts
                .watching
                .iter()
                .find(|(s, _)| s.matches(link));
            let status = match row.map(|(_, w)| w.status()) {
                _ if plan.paused => "Paused",
                _ if asleep => "Asleep",
                None if candidates.iter().any(|s| s.for_link(link).is_some()) => "Unavailable",
                None => "Disconnected",
                Some(Status::Opening) => "Reading…",
                Some(Status::Waiting | Status::Released) => "Linked",
                Some(Status::Held) => "Hypershift held",
                Some(Status::Expired) => "Release the mouse button and try again.",
                Some(Status::Unavailable) => "Unavailable",
            };
            let label = source_name(link.mouse(), link.usb());
            ui.label(format!("{label} · {}", tr(status)));
            if link.direct_read() {
                direct_notice(ui);
            }
            if let Some((&source, watch)) = row
                && watch.status() == Status::Unavailable
            {
                if let Progress::Failed(reason) = watch.check(Instant::now()) {
                    check_problem(ui, reason);
                }
                if command(ui, tr("Retry")).clicked() {
                    self.mouse_shifts.watching.remove(&source);
                }
            }
            if command(ui, tr("Unlink Hypershift")).clicked() {
                plan.mouse_shift = None;
                self.save_mouse_link(pid, plan);
            }
        } else if let Some(test) = self.mouse_shifts.check.as_ref().filter(|t| {
            t.target.pid == pid
                && self.hardware.arrivals.get(&pid) == Some(&t.target)
                && t.profile == profile
                && candidates.contains(&t.mouse.with_direct_read(false))
        }) {
            ui.label(source_name(test.mouse.mouse(), test.mouse.usb()));
            if test.mouse.direct_read() {
                direct_notice(ui);
            }
            match test.progress {
                Progress::Verified(link) => {
                    if primary(
                        ui,
                        tr("Link Hypershift"),
                        !self.product.preview && self.pending.is_none(),
                    ) {
                        plan.mouse_shift = Some(link);
                        self.save_mouse_link(pid, plan);
                    }
                }
                Progress::Opening => caption(ui, tr("Opening the mouse button interface…")),
                Progress::Ready => caption(
                    ui,
                    tr("Press and release the mouse’s own Hypershift button within 20 seconds."),
                ),
                Progress::ReleaseFirst => {
                    caption(ui, tr("Release the mouse button and try again."))
                }
                Progress::Held => caption(ui, tr("Hypershift held")),
                Progress::Failed(problem) => {
                    check_problem(ui, problem);
                    let direct = if problem == Problem::Silent && !test.mouse.direct_read() {
                        direct_notice(ui);
                        command(ui, tr("Try a direct read")).clicked()
                    } else {
                        false
                    };
                    if (command(ui, tr("Retry")).clicked() || direct)
                        && let Some(test) = self.mouse_shifts.check.as_mut()
                    {
                        if direct {
                            test.mouse = test.mouse.with_direct_read(true);
                        }
                        test.started = Instant::now();
                        test.progress = Progress::Opening;
                        if self
                            .mouse_shifts
                            .watching
                            .get(&test.mouse)
                            .is_some_and(|w| w.status() == Status::Unavailable)
                        {
                            self.mouse_shifts.watching.remove(&test.mouse);
                        }
                    }
                }
            }
            if command(ui, tr("Cancel")).clicked() {
                self.mouse_shifts.check = None;
            }
        } else if !candidates.is_empty()
            && let Some(&target) = self.hardware.arrivals.get(&pid)
        {
            caption(
                ui,
                tr(
                    "Check whether this device can follow the mouse’s Hypershift button without remapping it.",
                ),
            );
            for mouse in candidates {
                if ui
                    .add_enabled(
                        self.pending.is_none(),
                        Button::new(trf!("Check {0}", source_name(mouse.mouse(), mouse.usb()))),
                    )
                    .clicked()
                {
                    self.mouse_shifts.check = Some(Check {
                        target,
                        profile,
                        mouse,
                        started: Instant::now(),
                        progress: Progress::Opening,
                    });
                    break;
                }
            }
        }
        ui.separator();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn labels(ctx: &Context, app: &mut App, pid: u16) -> String {
        let frame = crate::ui::offscreen_frame(
            ctx,
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(375., 720.))),
                ..Default::default()
            },
            |ui| app.mouse_shift_panel(ui, &PRODUCTS[&pid]),
        );
        frame
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                Shape::Text(t) => {
                    assert!(t.galley.size().x <= 375., "{}", t.galley.text());
                    Some(t.galley.text())
                }
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn link_check_is_local_translated_and_limited_to_saved_keypad_layers() -> anyhow::Result<()> {
        let ctx = Context::default();
        ctx.set_pixels_per_point(1.5);
        configure(&ctx);
        let dir = tempfile::tempdir()?;
        let mut app = App::workspace(&ctx);
        app.test_desktop(&dir);
        let pid = 0x022b;
        let mouse = 0x00e8;
        let p = &PRODUCTS[&pid];
        let target = Unit::new(pid, b"keypad", 1);
        let receiver = Unit::new(mouse, b"receiver", 2);
        app.hardware.inventory_current = true;
        app.hardware.connected = vec![pid, mouse];
        app.hardware.arrivals = [(pid, target), (mouse, receiver)].into();
        let set = app.library.products.entry(p.model).or_default();
        set.entries.get_mut("Default").unwrap()[1].insert(
            "KEY_5".into(),
            Assignment {
                binding: Binding {
                    value: 8,
                    ..Binding::new(ActionKind::Shortcut)
                },
                name: None,
            },
        );
        // An imported layer alone must not launch a listener or show an approval.
        assert!(labels(&ctx, &mut app, pid).is_empty());
        let mut plan = local::Automatic::default();
        plan.record_layer(p, &app.library, false, &["KEY_5"], true)?;
        assert!(app.save_local_approval(pid, plan));
        let before = std::fs::read(dir.path().join("desktop.json"))?;
        for &language in Language::ALL {
            language.activate();
            configure_fonts(&ctx);
            assert!(tr(app.keypad_shift_hint(p)).contains(tr("Local playback")));
            let shown = labels(&ctx, &mut app, pid);
            assert!(
                shown.contains("Naga V3 Pro") && shown.contains("00E8"),
                "{shown}"
            );
            assert!(shown.contains(tr("Mouse Hypershift")));
            assert!(!shown.contains(tr("Link Hypershift")));
            assert!(!shown.contains(tr("Try a direct read")));
            app.mouse_shifts.check = Some(Check {
                target,
                profile: "Default".into(),
                mouse: app.shift_sources()[0],
                started: Instant::now(),
                progress: Progress::Opening,
            });
            let shown = labels(&ctx, &mut app, pid);
            assert!(shown.contains(tr("Opening the mouse button interface…")));
            assert!(!shown.contains(tr(
                "Press and release the mouse’s own Hypershift button within 20 seconds."
            )));
            app.mouse_shifts.check.as_mut().unwrap().progress = Progress::Ready;
            let shown = labels(&ctx, &mut app, pid);
            assert!(shown.contains(tr(
                "Press and release the mouse’s own Hypershift button within 20 seconds."
            )));
            assert!(!shown.contains(tr("Link Hypershift")));
            assert!(app.mouse_hold(pid).is_none());
            for issue in [
                Problem::Open,
                Problem::Silent,
                Problem::OtherButton,
                Problem::NoRelease,
                Problem::Lost,
                #[cfg(target_os = "linux")]
                Problem::Denied(None),
                #[cfg(target_os = "linux")]
                Problem::Driver,
            ] {
                app.mouse_shifts.check.as_mut().unwrap().progress = Progress::Failed(issue);
                let failed = labels(&ctx, &mut app, pid);
                assert!(failed.contains(tr("Retry")));
                assert!(!failed.contains(tr("Link Hypershift")));
                assert_eq!(
                    failed.contains(tr("Try a direct read")),
                    issue == Problem::Silent,
                    "{failed}"
                );
                if issue == Problem::Silent {
                    assert!(failed.contains("40"), "{failed}");
                    if language != Language::English {
                        assert!(!failed.contains("Direct reads are experimental"));
                        assert_ne!(tr("Try a direct read"), "Try a direct read");
                    }
                }
            }
            for (problem, message) in [
                (
                    Problem::Direct,
                    "The mouse did not return a valid button report in time.",
                ),
                (
                    Problem::Unchanged,
                    "The mouse answered, but Hypershift did not change.",
                ),
            ] {
                let test = app.mouse_shifts.check.as_mut().unwrap();
                test.mouse = test.mouse.with_direct_read(true);
                test.progress = Progress::Failed(problem);
                let failed = labels(&ctx, &mut app, pid);
                assert!(
                    failed.contains(tr(message)) && failed.contains("40"),
                    "{failed}"
                );
                if language != Language::English {
                    assert_ne!(tr(message), message);
                }
                assert!(!failed.contains(tr("Try a direct read")));
                assert!(!failed.contains(tr("Link Hypershift")));
            }
            app.mouse_shifts.check = None;
        }
        Language::English.activate();
        assert_eq!(before, std::fs::read(dir.path().join("desktop.json"))?);
        app.page = Screen::Product;
        app.product.pid = Some(pid);
        app.product
            .switch(p.tabs().iter().position(|&t| t == "Customize").unwrap());
        app.mouse_shifts.check = Some(Check {
            target,
            profile: "Default".into(),
            mouse: app.shift_sources()[0],
            started: Instant::now() - Duration::from_secs(65),
            progress: Progress::Failed(Problem::Silent),
        });
        app.poll_mouse_shifts(&ctx);
        assert!(app.mouse_shifts.check.is_some());
        assert!(app.mouse_shifts.watching.is_empty());
        assert!(labels(&ctx, &mut app, pid).contains("no special button reports"));
        let slots = |awake| {
            crate::pairing::Inventory::read(&mut unsynapsed_engine::simulation::receiver(
                mouse,
                [2, awake, 0, 0xe8, 0, 2, 0xd5],
            ))
        };
        app.hardware.receiver_slots.insert(mouse, slots(0)?);
        app.poll_mouse_shifts(&ctx);
        assert!(app.mouse_shifts.check.is_none() && app.mouse_shifts.watching.is_empty());
        assert!(app.shift_sources().is_empty());
        let shown = labels(&ctx, &mut app, pid);
        assert!(shown.contains("Wake the mouse and refresh the device list."));
        assert!(!shown.contains("Check Naga") && !shown.contains("Link Hypershift"));
        app.hardware.receiver_slots.insert(mouse, slots(1)?);
        assert_eq!(app.shift_sources().len(), 1);
        let shown = labels(&ctx, &mut app, pid);
        assert!(shown.contains("Naga V3 Pro") && !shown.contains("Wake the mouse"));
        app.mouse_shifts.check = Some(Check {
            target,
            profile: "Default".into(),
            mouse: app.shift_sources()[0],
            started: Instant::now(),
            progress: Progress::Failed(Problem::Silent),
        });
        app.hardware
            .arrivals
            .insert(mouse, Unit::new(mouse, b"receiver", 3));
        app.poll_mouse_shifts(&ctx);
        assert!(app.mouse_shifts.check.is_none());
        assert!(app.mouse_shifts.watching.is_empty());
        assert!(app.local_approvals()[&pid].mouse_shift.is_none());
        // A pending direct check cannot continue after switching to a game.
        app.mouse_shifts.check = Some(Check {
            target,
            profile: "Default".into(),
            mouse: app.shift_sources()[0].with_direct_read(true),
            started: Instant::now(),
            progress: Progress::Ready,
        });
        let _ = crate::ui::offscreen_frame(
            &ctx,
            RawInput {
                focused: false,
                ..Default::default()
            },
            |ui| app.poll_mouse_shifts(ui.ctx()),
        );
        assert!(app.mouse_shifts.check.is_none() && app.mouse_shifts.watching.is_empty());
        app.hardware.arrivals.remove(&mouse);
        assert!(!app.keypad_shift_hint(p).contains("mouse"));
        Ok(())
    }
}
