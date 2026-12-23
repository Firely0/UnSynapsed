//! Opt in to foreground-only game rules for one profile and executable.
//! Linked Games can remember explicitly reviewed mappings. Device tests are temporary.
mod linked;
use super::*;
use crate::{
    catalog::{PRODUCTS, Product},
    game_input::{Config, Session},
};
use std::time::{Duration, Instant};

pub(super) const LEGACY_MACRO_HINT: &str = "M1–M5 normally send F13–F17 during playback. Those keys on other keyboards may trigger the same actions. Some Fn shortcuts may change while the program has focus.";

#[derive(Default)]
pub(super) struct State {
    selected: Option<String>,
    armed: Option<Session>,
    linked: Vec<Session>,
    session_only: bool,
    retry_link: Option<(String, Instant)>,
    last_mouse_open: Option<(u16, Instant)>,
    failed_link: Option<String>,
    tester: Option<PadTest>,
    check: Option<Instant>,
    pub(super) blocks: Option<crate::game_input::blocking::Session>,
}
impl App {
    pub(in crate::ui) fn foreground_inputs(&self, pid: u16) -> bool {
        self.game_keys
            .armed
            .iter()
            .chain(self.game_keys.linked.iter().filter(|s| {
                s.active()
                    || (!self.linked_inputs_paused()
                        && self
                            .games
                            .focus
                            .as_deref()
                            .is_some_and(|p| crate::programs::same_path(p, &s.path)))
            }))
            .any(|s| s.pid == pid || s.config.includes(pid))
            || self.game_keys.tester.as_ref().is_some_and(|t| t.pid == pid)
    }
    fn stop_local_keys(&mut self) {
        if let Some(mut s) = self.game_keys.armed.take()
            && let Err(e) = s.stop()
        {
            self.info(format!("Keyboard session ended. {e:#}"));
        }
    }
    fn conflicting_shortcut(&self, c: &Config) -> Option<String> {
        self.shortcut_using(|u| c.conflicts_with(u))
    }
    fn applicable(&self, session: &Session) -> bool {
        if self.closing
            || self.conflicting_shortcut(&session.config).is_some()
            || self.stopped
            || self.recorder.is_some()
            || self.editor.game_take.is_some()
            || self.playback.contains_key(&session.pid)
            || !self.hardware.connected.contains(&session.pid)
            || self.catalog_inactive(session.pid, false)
        {
            return false;
        }
        if !self
            .game_links()
            .get(&session.game)
            .is_some_and(|g| !g.removed && g.program.as_ref() == Some(&session.path))
        {
            return false;
        }
        let product = &PRODUCTS[&session.pid];
        let set = self.library.products.get(&product.model);
        set.is_some_and(|s| s.selected == session.profile)
            && Config::reviewed(product, set, &self.library.macros)
                .is_ok_and(|c| c == session.config)
    }
    pub(super) fn poll_game_keys(&mut self, ctx: &Context) {
        self.poll_keyboard_blocks(ctx);
        self.poll_pad_test(ctx);
        self.poll_linked_keys(ctx);
        let Some(s) = self.game_keys.armed.as_ref() else {
            return;
        };
        if !self.applicable(s) {
            self.stop_local_keys();
            return;
        }
        let (pid, name) = (s.pid, s.profile.clone());
        if crate::game_input::typing::supported(pid) {
            let flip = s.typing_requested();
            let mut typing = self
                .library
                .products
                .get(&pid)
                .and_then(|set| set.preferences.get(&name))
                .is_some_and(|prefs| {
                    crate::game_input::typing::enabled(
                        prefs.get(&crate::game_input::typing::field()),
                    )
                });
            if flip {
                typing = !typing;
                let mut next = self.library.clone();
                let prefs = next
                    .products
                    .entry(pid)
                    .or_default()
                    .preferences
                    .entry(name)
                    .or_default();
                let label = crate::game_input::typing::mode(typing);
                prefs.insert(
                    crate::game_input::typing::field(),
                    crate::product::Preference::Choice(label.into()),
                );
                if !self.update_library(next) {
                    self.stop_local_keys();
                    return;
                }
                self.notify_typing(pid, label);
            }
            if let Some(s) = &mut self.game_keys.armed {
                s.set_typing(typing);
            }
        }
        let delay = Duration::from_millis(120);
        ctx.request_repaint_after(delay);
        if self.game_keys.check.is_some_and(|at| at.elapsed() < delay) {
            return;
        }
        self.game_keys.check = Some(Instant::now());
        if let Some(session) = self.game_keys.armed.as_mut()
            && let Err(e) = session.poll()
        {
            self.game_keys.armed = None;
            self.info(format!("Local key playback stopped. {e:#}"));
        }
    }
    pub(in crate::ui) fn game_key_status(&mut self, ui: &mut Ui) {
        if let Some(s) = &self.game_keys.armed {
            let testing = s.testing();
            let title = self
                .game_links()
                .get(&s.game)
                .map_or(s.game.as_str(), |g| g.title(&s.game));
            let status = if testing.is_some() {
                "Testing switches"
            } else if s.typing_mode() {
                "Typing Mode"
            } else if s.active() {
                "On"
            } else {
                "Waiting for focus"
            };
            let desc = format!("Local key playback · {title} · {} · {status}", s.profile);
            let mut stop = false;
            ui.horizontal_wrapped(|ui| {
                ui.colored_label(GREEN, desc);
                if command(ui, "Stop").clicked() {
                    stop = true;
                }
            });
            if stop {
                self.stop_local_keys();
                return;
            }
            if let Some(test) = testing {
                caption(
                    ui,
                    "Press and release each key below. Playback stays off until you enable it. The test ends after 90 seconds.",
                );
                ui.horizontal_wrapped(|ui| {
                    for (name, verified, raw) in &test {
                        let mm = f32::from(crate::game_keys::pad::physical(s.pid, *raw)) / 10000.;
                        let text = if *verified {
                            format!("{name}   Ready")
                        } else {
                            format!("{name}   {mm:.1} mm")
                        };
                        ui.colored_label(if *verified { GREEN } else { SOFT }, text);
                        ui.add_space(8.);
                    }
                });
                if ui
                    .add_enabled(
                        test.iter().all(|(_, ok, _)| *ok),
                        Button::new("Enable for this session"),
                    )
                    .clicked()
                    && let Some(s) = &mut self.game_keys.armed
                {
                    s.enable();
                }
            }
        }
    }
    pub(in crate::ui) fn key_session_card(&mut self, ui: &mut Ui, p: &Product) {
        let mouse = crate::game_keys::assignments::mouse(p);
        if self.game_keys.tester.is_some()
            || !(mouse || matches!(p.family, "Keyboard" | "Keypad" | "Laptop"))
        {
            return;
        }
        let set = self.library.products.get(&p.model);
        let config = match Config::reviewed(p, set, &self.library.macros) {
            Ok(c) if c.empty() && c.skipped().is_empty() => return,
            Ok(c) => c,
            Err(e) => {
                caption(ui, format!("Local key playback · {e}"));
                return;
            }
        };
        let Some(set) = set else {
            return;
        };
        let profile = set.selected.clone();
        let content = |ui: &mut Ui| {
            heading(
                ui,
                if mouse {
                    "Local button playback"
                } else {
                    "Local key playback"
                },
            );
            if !self.game_keys.linked.is_empty() {
                self.linked_key_status(ui);
                return;
            }
            if self.game_keys.armed.is_some() {
                self.game_key_status(ui);
                return;
            }
            if !config.assigned().is_empty() {
                let count = config.assigned().len();
                CollapsingHeader::new(format!("Key assignments  ·  {count}"))
                    .default_open(count <= 6)
                    .show(ui, |ui| {
                        for label in config.assigned() {
                            ui.label(label);
                        }
                    });
            }
            if !config.skipped().is_empty() {
                ui.collapsing(
                    format!("Unavailable assignments  ·  {}", config.skipped().len()),
                    |ui| {
                        for msg in config.skipped() {
                            caption(ui, msg);
                        }
                    },
                );
                if config.empty() {
                    return;
                }
            }
            if let Some(label) = self.conflicting_shortcut(&config) {
                caption(
                    ui,
                    format!(
                        "Change or disable the global shortcut {label} before using these keys."
                    ),
                );
                return;
            }
            if self.playback.contains_key(&p.pid) {
                caption(ui, "Stop the other local input session before testing.");
                return;
            }
            let summary = if config.pairs.is_empty() {
                String::new()
            } else {
                let rows = config
                    .pairs
                    .iter()
                    .map(|[a, b]| {
                        format!(
                            "{} + {}",
                            crate::bindings::key_name(*a),
                            crate::bindings::key_name(*b)
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("    ·    ");
                format!("Snap Tap    {rows}")
            };
            if !summary.is_empty() {
                ui.label(summary);
            }
            if let Some(plan) = &config.travel {
                let ports = plan.ports();

                if !ports.is_empty() {
                    caption(
                        ui,
                        "Testing opens the selected virtual devices in neutral. Only the focused game receives movement after you enable playback.",
                    );
                    let mut hints = std::collections::BTreeSet::new();
                    for port in ports {
                        if hints.insert(port.backend()) {
                            caption(ui, port.backend());
                        }
                    }
                }
                let rows = plan.descriptions();
                if rows.len() > 5 {
                    CollapsingHeader::new(format!("{}  ·  {} switches", plan.label(), rows.len()))
                        .id_salt(("local-travel", p.pid))
                        .show(ui, |ui| {
                            ScrollArea::vertical()
                                .id_salt("switches")
                                .max_height(240.)
                                .auto_shrink([false, true])
                                .show(ui, |ui| {
                                    for line in rows {
                                        ui.label(line);
                                    }
                                });
                        });
                } else {
                    ui.label(plan.label());
                    for line in rows {
                        ui.label(line);
                    }
                }
                caption(
                    ui,
                    if p.pid == 0x244 {
                        "Testing temporarily reads keypad travel. Stop to restore the standard input mode."
                    } else {
                        "Testing temporarily reads switch travel. Stop to return to onboard mode. Saved keys stay on the keyboard."
                    },
                );
                let quiet = plan
                    .quiet_keys()
                    .map(crate::bindings::key_name)
                    .collect::<Vec<_>>();
                if !quiet.is_empty() {
                    ui.colored_label(Color32::from_rgb(243,185,76),"Keyboard Input Passthrough is off. This also mutes ordinary keys on other keyboards while the game has focus.");
                    ui.collapsing(
                        format!("Show {} additional muted keys", quiet.len()),
                        |ui| {
                            ui.label(quiet.join("   "));
                        },
                    );
                }
            }
            #[cfg(windows)]
            if let Some(labels) = config.blocked_labels() {
                ui.label(format!("Disabled    {labels}"));
            }
            caption(ui, config.warning(mouse));
            if config.legacy_macros().is_some() {
                caption(ui, LEGACY_MACRO_HINT);
            }
            caption(
                ui,
                "Games using raw input may ignore these changes. Editing these rules, switching profiles or quitting stops playback.",
            );
            if !self.hardware.connected.contains(&p.pid) || self.catalog_preview(p.pid) {
                caption(
                    ui,
                    "Connect the device and select the active profile first.",
                );
                return;
            }
            let links = self.game_links();
            let mut games = links
                .iter()
                .filter_map(|(id, game)| {
                    let path = game.program.as_ref()?;
                    (!game.removed && path.is_absolute())
                        .then(|| (id.clone(), game.title(id).to_owned(), path.clone()))
                })
                .collect::<Vec<_>>();
            games.sort_by_cached_key(|g| g.1.to_lowercase());
            if games.is_empty() {
                if command(ui, "Add an executable in Linked Games").clicked() {
                    self.go(Screen::Games);
                }
                return;
            }
            let current = &mut self.game_keys.selected;
            let selection = |id: &Option<String>| games.iter().find(|g| id.as_ref() == Some(&g.0));
            let mut start = false;
            ui.horizontal_wrapped(|ui| {
                ComboBox::from_id_salt(("game-key-target", p.pid))
                    .width(248.)
                    .truncate()
                    .selected_text(selection(current).map_or("Choose a game", |g| &g.1))
                    .show_ui(ui, |ui| {
                        for (id, title, path) in &games {
                            ui.selectable_value(current, Some(id.clone()), title)
                                .on_hover_text(path.display().to_string());
                        }
                    });
                start = ui
                    .add_enabled(
                        selection(current).is_some(),
                        Button::new(if config.travel.is_some() {
                            "Test switches"
                        } else {
                            "Enable for this session"
                        }),
                    )
                    .clicked();
            });
            if let Some((id, _, path)) = selection(current) {
                caption(ui, path.display().to_string());
                if start {
                    match Session::new(
                        p.pid,
                        profile,
                        id.clone(),
                        path.clone(),
                        config,
                        &self.worker,
                    ) {
                        Ok(s) => {
                            self.game_keys.armed = Some(s);
                            self.game_keys.check = None;
                        }
                        Err(e) => self.info(e.to_string()),
                    }
                }
            }
        };
        if p.model == 0x02B3 {
            content(ui);
        } else {
            card(ui, content);
        }
        ui.add_space(12.);
    }
}

// A short test can run with no linked executable and no virtual driver. It is
// held here rather than by the page so it shuts down before the device worker.
struct PadTest {
    pid: u16,
    profile: String,
    sensor: crate::game_input::Tester,
    frame: crate::game_keys::pad::Frame,
}
impl App {
    fn end_pad_test(&mut self) {
        if let Some(mut test) = self.game_keys.tester.take()
            && let Err(e) = test.sensor.stop()
        {
            self.info(format!("Controller test stopped. {e:#}"));
        }
    }

    fn poll_pad_test(&mut self, ctx: &Context) {
        let Some(test) = &self.game_keys.tester else {
            return;
        };
        let pid = test.pid;
        let valid = ctx.input(|i| i.focused)
            && self.page == Screen::Product
            && self.product.shows_controller(pid)
            && !self.stopped
            && !self.closing
            && self.game_keys.armed.is_none()
            && self.game_keys.linked.is_empty()
            && self.recorder.is_none()
            && self.editor.game_take.is_none()
            && self.hardware.connected.contains(&pid)
            && !self.catalog_inactive(pid, false)
            && !self.playback.contains_key(&pid)
            && self
                .library
                .products
                .get(&PRODUCTS[&pid].model)
                .is_some_and(|set| {
                    set.selected == test.profile
                        && Config::saved(&PRODUCTS[&pid], Some(set)).is_ok_and(|c| {
                            c.travel.as_ref().is_some_and(|p| test.sensor.matches(p))
                        })
                });
        if !valid {
            self.end_pad_test();
            return;
        }
        ctx.request_repaint_after(Duration::from_millis(24));
        let test = self.game_keys.tester.as_mut().unwrap();
        match test.sensor.sample() {
            Ok(f) => test.frame = f,
            Err(e) => {
                self.game_keys.tester = None;
                self.info(format!("Controller test stopped. {e:#}"));
            }
        }
    }

    pub(super) fn pad_observation(&self, pid: u16) -> Option<crate::game_keys::pad::Frame> {
        self.game_keys
            .tester
            .as_ref()
            .filter(|t| t.pid == pid)
            .map(|t| t.frame)
    }

    pub(super) fn controller_test(&mut self, ui: &mut Ui, p: &Product) {
        use crate::game_keys::pad::Port;
        if self.game_keys.tester.is_some() {
            if command(ui, "Stop test").clicked() {
                self.end_pad_test();
            }
            caption(
                ui,
                "Press the assigned keys. Leaving this view or switching apps ends the test.",
            );
            return;
        }
        let Some(set) = self.library.products.get(&p.model) else {
            caption(ui, "Assign a controller action to a key to test it.");
            return;
        };
        let plan = match Config::saved(p, Some(set)) {
            Ok(c) => c.travel,
            Err(e) => {
                caption(ui, e.to_string());
                return;
            }
        };
        let Some(plan) = plan.filter(|v| v.ports().contains(&Port::Controller)) else {
            caption(ui, "Assign a controller action to a key to test it.");
            return;
        };
        if !self.hardware.connected.contains(&p.pid)
            || self.catalog_preview(p.pid)
            || self.catalog_inactive(p.pid, false)
        {
            caption(
                ui,
                "Connect the keyboard by USB and select the active profile to test it.",
            );
            return;
        }
        if self.game_keys.armed.is_some()
            || !self.game_keys.linked.is_empty()
            || self.playback.contains_key(&p.pid)
            || self.recorder.is_some()
            || self.editor.game_take.is_some()
        {
            caption(ui, "Stop playback or recording before starting the test.");
            return;
        }
        caption(
            ui,
            "Read key travel for 90 seconds in temporary software mode. No virtual controller is opened. Stop restores onboard mode.",
        );
        if ui
            .add_enabled(
                self.pending.is_none() && !self.product.assigning(),
                Button::new("Start test"),
            )
            .clicked()
        {
            match crate::game_input::Tester::start(&plan, &self.worker) {
                Ok(sensor) => {
                    self.game_keys.tester = Some(PadTest {
                        pid: p.pid,
                        profile: set.selected.clone(),
                        sensor,
                        frame: Default::default(),
                    })
                }
                Err(e) => self.info(e.to_string()),
            }
        }
    }
}
