//! A keypad can follow a native mouse modifier without borrowing an F-key.
//! Require a fresh press and release on this connection before remembering
//! the link. The same live observer can serve more than one keypad.
use super::*;
use crate::catalog::{
    onboard::local::mouse_shift::{Hold, Source, Status, Watch},
    units::Unit,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    time::{Duration, Instant},
};

const CHECK_TIME: Duration = Duration::from_secs(20);
struct Check {
    target: Unit,
    profile: String,
    mouse: Source,
    started: Instant,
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
        format!("{mouse} · {}", endpoint.name)
    }
}

impl App {
    pub(in crate::ui::product_page) fn keypad_shift_hint(&self, p: &Product) -> &'static str {
        if crate::product::keymaps::supported(p.model)
            && !self.hardware.radios.contains_key(&p.pid)
            && self.hardware.arrivals.contains_key(&p.pid)
            && (self
                .local_approvals()
                .get(&p.pid)
                .is_some_and(|a| a.mouse_shift.is_some())
                || !self.shift_sources().is_empty())
        {
            "Hold Hypershift on the keypad or a linked mouse. Manage links under Local playback."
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
        if !crate::product::keymaps::supported(p.model)
            || self.hardware.radios.contains_key(&pid)
            || !self.hardware.connected.contains(&pid)
        {
            return None;
        }
        let plan = self.local_approvals().get(&pid)?;
        let set = self.library.products.get(&p.model)?;
        plan.has_shift(set).then_some((plan, &set.selected))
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
            || !self.hardware.inventory_current
        {
            self.mouse_shifts = MouseShifts::default();
            return;
        }
        let sources = self.shift_sources();
        let mut needed = BTreeSet::new();
        if let Some(test) = &self.mouse_shifts.check {
            let pid = test.target.pid;
            let active = self.page == Screen::Product
                && self.product.opened(pid)
                && !self.product.preview
                && !self.foreground_inputs(pid)
                && self
                    .playback
                    .get(&pid)
                    .is_none_or(local::Session::automatic)
                && self.hardware.arrivals.get(&pid) == Some(&test.target)
                && self
                    .shift_target(pid)
                    .is_some_and(|(a, name)| !a.paused && name == test.profile)
                && sources.contains(&test.mouse);
            if !active || test.started.elapsed() >= CHECK_TIME {
                self.mouse_shifts.check = None;
                if active {
                    self.info("No complete mouse Hypershift press and release was confirmed. The link is unchanged.");
                }
            } else {
                needed.insert(test.mouse);
                ctx.request_repaint_after(Duration::from_millis(65));
            }
        }
        for (&pid, plan) in self.local_approvals() {
            if let Some(link) = plan.mouse_shift
                && !plan.paused
                && self.shift_target(pid).is_some()
                && !self.foreground_inputs(pid)
                && !self.catalog_inactive(pid, false)
                && self.playback_error(&PRODUCTS[&pid]).is_none()
                && !(self.product.opened(pid) && self.product.preview && self.product.edit_locally)
                && self
                    .playback
                    .get(&pid)
                    .is_none_or(local::Session::automatic)
                && let Some(&s) = sources.iter().find(|s| s.matches(link))
            {
                needed.insert(s);
            }
        }
        self.mouse_shifts.watching.retain(|s, _| needed.contains(s));
        for source in needed {
            let w = self
                .mouse_shifts
                .watching
                .entry(source)
                .or_insert_with(|| Watch::start(source));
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
        if candidates.is_empty() && link.is_none() {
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
        if let Some(link) = link {
            let row = self
                .mouse_shifts
                .watching
                .iter()
                .find(|(s, _)| s.matches(link));
            let status = match row.map(|(_, w)| w.status()) {
                _ if plan.paused => "Paused",
                None if candidates.iter().any(|s| s.matches(link)) => "Unavailable",
                None => "Disconnected",
                Some(Status::Opening) => "Reading…",
                Some(Status::Waiting | Status::Released) => "Linked",
                Some(Status::Held) => "Hypershift held",
                Some(Status::Expired) => "Release the mouse button and try again.",
                Some(Status::Unavailable) => "Unavailable",
            };
            let label = source_name(link.mouse(), link.usb());
            ui.label(format!("{label} · {}", tr(status)));
            if let Some((&source, watch)) = row
                && watch.status() == Status::Unavailable
                && command(ui, tr("Retry")).clicked()
            {
                self.mouse_shifts.watching.remove(&source);
            }
            if command(ui, tr("Unlink Hypershift")).clicked() {
                plan.mouse_shift = None;
                self.save_mouse_link(pid, plan);
            }
        } else if let Some(test) = self
            .mouse_shifts
            .check
            .as_ref()
            .filter(|t| t.target.pid == pid)
        {
            ui.label(source_name(test.mouse.mouse(), test.mouse.usb()));
            let watch = self.mouse_shifts.watching.get(&test.mouse);
            let verified = watch.and_then(|w| w.verified(test.started));
            if let Some(link) = verified {
                if primary(
                    ui,
                    tr("Link Hypershift"),
                    !self.product.preview && self.pending.is_none(),
                ) {
                    plan.mouse_shift = Some(link);
                    self.save_mouse_link(pid, plan);
                }
            } else if watch.is_some_and(|w| w.status() == Status::Unavailable) {
                caption(
                    ui,
                    tr("Cannot read the mouse buttons. Check USB access and reconnect the mouse."),
                );
            } else {
                caption(
                    ui,
                    tr("Press and release the mouse’s own Hypershift button within 20 seconds."),
                );
            }
            if command(ui, tr("Cancel")).clicked() {
                self.mouse_shifts.check = None;
            }
        } else if let Some(&target) = self.hardware.arrivals.get(&pid) {
            caption(
                ui,
                tr(
                    "Check whether this keypad can follow the mouse’s Hypershift button without remapping it.",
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
            app.mouse_shifts.check = Some(Check {
                target,
                profile: "Default".into(),
                mouse: app.shift_sources()[0],
                started: Instant::now(),
            });
            let shown = labels(&ctx, &mut app, pid);
            assert!(shown.contains(tr(
                "Press and release the mouse’s own Hypershift button within 20 seconds."
            )));
            assert!(!shown.contains(tr("Link Hypershift")));
            assert!(app.mouse_hold(pid).is_none());
            app.mouse_shifts.check = None;
        }
        Language::English.activate();
        assert_eq!(before, std::fs::read(dir.path().join("desktop.json"))?);
        app.page = Screen::Product;
        app.product.pid = Some(pid);
        app.mouse_shifts.check = Some(Check {
            target,
            profile: "Default".into(),
            mouse: app.shift_sources()[0],
            started: Instant::now(),
        });
        app.hardware
            .arrivals
            .insert(mouse, Unit::new(mouse, b"receiver", 3));
        app.poll_mouse_shifts(&ctx);
        assert!(app.mouse_shifts.check.is_none());
        assert!(app.mouse_shifts.watching.is_empty());
        assert!(app.local_approvals()[&pid].mouse_shift.is_none());
        app.hardware.arrivals.remove(&mouse);
        assert!(!app.keypad_shift_hint(p).contains("mouse"));
        Ok(())
    }
}
