//! Request one capability on an explicit click. Launch, discovery and
//! background playback never request access or post a test event.
use super::*;
mod host;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Access {
    Listen,
    Post,
}

#[cfg(target_os = "macos")]
pub(super) fn show(ui: &mut Ui) {
    use objc2_core_graphics::{
        CGPreflightListenEventAccess, CGPreflightPostEventAccess, CGRequestListenEventAccess,
        CGRequestPostEventAccess,
    };
    let access = |access, request| {
        if unsynapsed_engine::TEST_SUPPORT {
            return false;
        }
        match access {
            Access::Listen => {
                CGPreflightListenEventAccess() || (request && CGRequestListenEventAccess())
            }
            Access::Post => CGPreflightPostEventAccess() || (request && CGRequestPostEventAccess()),
        }
    };
    panel(
        ui,
        host::current(),
        access,
        crate::foreground::macos::trusted,
    );
}

const FOCUS: &str =
    "Accessibility identifies the focused game window and lets UnSynapsed send local input.";
const EXCLUSIVE: &str = "Keypad replacement also needs exclusive access. If macOS refuses, the original controls stay active.";

fn identity(ui: &mut Ui, app: Option<&str>) {
    if let Some(bundle) = app
        && let Some(name) = bundle.rsplit('/').next()
    {
        caption(
            ui,
            trf!(
                "macOS may list {0}. Check the app named in the prompt.",
                name
            ),
        );
        ui.add(Label::new(bundle).wrap().selectable(true));
    }
}

#[cfg(target_os = "macos")]
pub(in crate::ui) fn local_input(ui: &mut Ui) {
    caption(ui, tr(FOCUS));
    identity(ui, host::current());
}

#[derive(Clone, Copy, Default)]
struct Status {
    granted: bool,
    enabled: bool,
    asked: bool,
}

fn panel(
    ui: &mut Ui,
    app: Option<&str>,
    mut access: impl FnMut(Access, bool) -> bool,
    trusted: impl Fn() -> bool,
) {
    let id = ui.make_persistent_id("mac-permissions");
    let permissions = [Access::Listen, Access::Post];
    let mut update = |state: &mut Status, permission, request| {
        state.asked |= request;
        state.granted = access(permission, request);
        // Playback also needs AX access to identify its focused window.
        // A second Quartz request cannot fix an already granted Post right.
        state.enabled = state.granted && (permission == Access::Listen || trusted());
    };
    let mut status = ui
        .data(|d| d.get_temp::<[Status; 2]>(id))
        .unwrap_or_else(|| {
            permissions.map(|permission| {
                let mut state = Status::default();
                update(&mut state, permission, false);
                state
            })
        });
    card(ui, |ui| {
        heading(ui, tr("macOS permissions"));
        identity(ui, app);
        caption(
            ui,
            tr(
                "Only approve a trusted app. If macOS lists Terminal, access can extend to other commands.",
            ),
        );
        for (permission, state) in permissions.into_iter().zip(&mut status) {
            let (button, help) = match permission {
                Access::Listen => (
                    tr("Request Input Monitoring…"),
                    tr("Read device inputs. This can include typing in other apps."),
                ),
                Access::Post => (
                    tr("Request Accessibility…"),
                    tr("Send local shortcuts. Lighting does not need this permission."),
                ),
            };
            ui.add_space(10.);
            ui.horizontal_wrapped(|ui| {
                if ui
                    .add_enabled(!state.granted && !state.asked, Button::new(button).wrap())
                    .clicked()
                {
                    update(state, permission, true);
                }
                if state.enabled {
                    ui.colored_label(GREEN, tr("Enabled"));
                } else if state.granted || state.asked {
                    ui.label(tr("Unavailable"));
                }
            });
            caption(ui, help);
            match permission {
                Access::Listen => caption(ui, tr(EXCLUSIVE)),
                Access::Post => caption(ui, tr(FOCUS)),
            }
        }
        ui.add_space(10.);
        caption(
            ui,
            tr(
                "If no prompt appears, check System Settings → Privacy & Security. Quit and reopen UnSynapsed after changes.",
            ),
        );
        if command(ui, tr("Check again")).clicked() {
            for (permission, state) in permissions.into_iter().zip(&mut status) {
                update(state, permission, false);
            }
            ui.ctx().request_repaint();
        }
    });
    ui.data_mut(|d| d.insert_temp(id, status));
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};

    #[test]
    fn requests_only_the_clicked_permission_once_and_rechecks_without_a_prompt() {
        let ctx = Context::default();
        let calls = RefCell::new(Vec::new());
        let granted = Cell::new(false);
        let trusted = Cell::new(false);
        let frame = |events| {
            offscreen_frame(
                &ctx,
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(720., 650.))),
                    events,
                    ..Default::default()
                },
                |ui| {
                    panel(
                        ui,
                        None,
                        |which, ask| {
                            calls.borrow_mut().push((which, ask));
                            which == Access::Post && granted.get()
                        },
                        || trusted.get(),
                    )
                },
            )
        };
        let center = |label: &str| {
            frame(Vec::new())
                .shapes
                .into_iter()
                .find_map(|s| match s.shape {
                    Shape::Text(t) if t.galley.text() == label => {
                        Some(t.pos + t.galley.size() * 0.5)
                    }
                    _ => None,
                })
                .unwrap()
        };
        let click = |label: &str| {
            let pos = center(label);
            frame(vec![Event::PointerMoved(pos)]);
            for pressed in [true, false] {
                frame(vec![Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed,
                    modifiers: Modifiers::default(),
                }]);
            }
        };
        frame(Vec::new());
        assert_eq!(
            calls.take(),
            [(Access::Listen, false), (Access::Post, false)]
        );
        click("Request Accessibility…");
        click("Request Accessibility…");
        assert_eq!(calls.take(), [(Access::Post, true)]);
        granted.set(true);
        click("Check again");
        center("Unavailable");
        click("Request Accessibility…");
        assert_eq!(
            calls.take(),
            [(Access::Listen, false), (Access::Post, false)]
        );
        trusted.set(true);
        click("Check again");
        center("Enabled");
        click("Request Accessibility…");
        assert_eq!(
            calls.take(),
            [(Access::Listen, false), (Access::Post, false)]
        );
        click("Request Input Monitoring…");
        assert_eq!(calls.take(), [(Access::Listen, true)]);
        granted.set(false);
        trusted.set(false);
        click("Check again");
        assert_eq!(
            calls.take(),
            [(Access::Listen, false), (Access::Post, false)]
        );
        let output = frame(Vec::new());
        assert!(
            !output
                .shapes
                .iter()
                .any(|s| { matches!(&s.shape, Shape::Text(t) if t.galley.text() == "Enabled") })
        );
    }

    #[test]
    fn accessibility_needs_both_event_posting_and_focused_window_access() {
        for post in [false, true] {
            for trusted in [false, true] {
                let ctx = Context::default();
                let frame = offscreen_frame(&ctx, RawInput::default(), |ui| {
                    panel(
                        ui,
                        Some("/Applications/UnSynapsed.app"),
                        |which, ask| {
                            assert!(!ask);
                            which == Access::Post && post
                        },
                        || trusted,
                    )
                });
                let visible = |label: &str| {
                    frame
                        .shapes
                        .iter()
                        .any(|s| matches!(&s.shape, Shape::Text(t) if t.galley.text() == label))
                };
                assert_eq!(visible("Enabled"), post && trusted);
                assert_eq!(visible("Unavailable"), post && !trusted);
                assert!(visible("/Applications/UnSynapsed.app"));
                assert!(visible(
                    "If no prompt appears, check System Settings → Privacy & Security. Quit and reopen UnSynapsed after changes."
                ));
            }
        }
    }

    #[test]
    fn mac_permissions_show_both_scopes_and_the_terminal_warning_in_every_language() {
        for &language in Language::ALL {
            language.activate();
            let ctx = Context::default();
            configure(&ctx);
            for scale in [1., 1.5, 2.] {
                let mut input = RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(390., 800.))),
                    ..Default::default()
                };
                input
                    .viewports
                    .get_mut(&ViewportId::ROOT)
                    .unwrap()
                    .native_pixels_per_point = Some(scale);
                let frame = offscreen_frame(&ctx, input, |ui| {
                    panel(
                        ui,
                        Some("/System/Applications/Utilities/Terminal.app"),
                        |which, ask| {
                            assert!(!ask);
                            which == Access::Listen
                        },
                        || panic!("Input Monitoring does not require Accessibility"),
                    )
                });
                let mut labels = Vec::new();
                for shape in &frame.shapes {
                    if let Shape::Text(t) = &shape.shape {
                        assert!(
                            shape
                                .clip_rect
                                .expand(1.)
                                .contains_rect(t.visual_bounding_rect()),
                            "{language:?} {}",
                            t.galley.text()
                        );
                        labels.push(t.galley.text());
                    }
                }
                assert!(labels.contains(&tr("Request Input Monitoring…")));
                assert!(labels.contains(&tr("Request Accessibility…")));
                assert!(labels.contains(&"/System/Applications/Utilities/Terminal.app"));
                assert!(labels.contains(&tr(FOCUS)));
                assert!(labels.contains(&tr(EXCLUSIVE)));
                assert!(labels.contains(&tr("Only approve a trusted app. If macOS lists Terminal, access can extend to other commands.")));
                assert!(labels.contains(&tr("Enabled")));
            }
        }
        Language::English.activate();
    }
}
