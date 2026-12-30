//! Game controls belong to the desktop, not a USB arrival. A game title is
//! a display string and preference key. It never selects a file or process.
use super::*;
use crate::catalog::units::Unit;
use crate::chroma::{self, Feed, Kind, Policy, Rules};
use std::collections::{BTreeMap, BTreeSet};
mod bridge;
mod clips;
mod commands;
mod output;
mod reactive;
pub(in crate::ui) use clips::native_limit;

#[derive(Default)]
pub(super) struct State {
    pub rules: Rules,
    pub request: Option<Rules>,
    bridge: bridge::Panel,
    clips: clips::Manager,
    meter: output::Meter,
    reactive: reactive::Choice,
    pub(super) confirm_exit: bool,
}

impl hardware::Browser {
    fn independent_game_dock(&self) -> bool {
        let Some(slots) = self.receiver_slots.get(&DOCK) else {
            return false;
        };
        if !slots.complete_dock()
            || self.radios.contains_key(&DOCK)
            || self.connected.iter().filter(|&&p| p == DOCK).count() != 1
        {
            return false;
        }
        #[cfg(windows)]
        if slots
            .devices()
            .any(|d| crate::catalog::dynamic_lighting::blocked(&self.owners, d.pid).is_some())
        {
            return false;
        }
        true
    }

    // Match the worker's physical route. A PID can still be listed after
    // the separate USB identity scan loses sight of that device.
    fn sdk_arrival(&self, pid: u16, current: Option<Unit>) -> Option<Unit> {
        let unit = self.lighting_arrival(pid)?;
        let receiver = self.radios.get(&pid).copied();
        if unit.pid != receiver.unwrap_or(pid)
            || current.is_some_and(|expected| expected != unit)
            || !self.allows_lighting(pid)
            || receiver.is_some_and(|master| {
                !self.allows_lighting(master) || !crate::pairing::carries(master, pid)
            })
        {
            return None;
        }
        Some(unit)
    }

    fn sdk_physical(
        &self,
        current: Option<Unit>,
        active: Option<u16>,
        inventory: &mut chroma::Inventory,
        seen: &mut BTreeSet<(Unit, u16)>,
    ) {
        let mut products = BTreeMap::new();
        for &pid in &self.connected {
            let Some(unit) = self.sdk_arrival(pid, current) else {
                continue;
            };
            if self.game_lighting_holds.contains(&(pid, unit)) {
                continue;
            }
            if crate::catalog::scenes::classic::candidate(pid)
                && (unit.pid != pid
                    || self.radios.contains_key(&pid)
                    || self
                        .classic_lights
                        .get(&unit)
                        .is_none_or(|r| r.unit() != unit))
            {
                continue;
            }
            if ROUTES.iter().any(|r| r.pid == pid) {
                // The selected dock editor owns both canvases. Never
                // bypass its sleep, slot or owner checks with a second
                // base player. A different active cable only owns a mouse.
                if let Some(r) = ROUTES.iter().find(|r| Some(r.id) == active && r.pid == pid)
                    && (r.paired().is_none() || self.paired_routes.contains(&r.id))
                {
                    #[cfg(windows)]
                    if r.paired().is_some_and(|mouse| {
                        crate::catalog::dynamic_lighting::blocked(&self.owners, mouse).is_some()
                    }) {
                        continue;
                    }
                    if seen.insert((unit, r.paired().unwrap_or(pid))) {
                        inventory.add_endpoint(Kind::Mouse);
                    }
                    if r.paired().is_some() && seen.insert((unit, pid)) {
                        inventory.add_endpoint(Kind::Link);
                    }
                } else if pid == DOCK
                    && active != Some(DOCK)
                    && self.independent_game_dock()
                    && seen.insert((unit, DOCK))
                {
                    inventory.add_endpoint(Kind::Link);
                }
            } else if crate::catalog::scenes::game_candidate(pid)
                && !self.power_rules.contains_key(&pid)
                && !self.lighting_rules.contains_key(&pid)
                && let Some(p) = crate::catalog::PRODUCTS.get(&pid)
            {
                // Like Session::game_lights, one worker can only drive one
                // connection per model. Never pick a cable over a receiver.
                let route = products.entry(p.model).or_insert(Some((unit, p)));
                if route.is_some_and(|(_, prior)| prior.pid != pid) {
                    *route = None;
                }
            }
        }
        // Separate editors can each have an unambiguous physical device.
        // Count shared observations once, keeping distinct radio children.
        for (unit, product) in products.into_values().flatten() {
            if seen.insert((unit, product.pid)) {
                if let Some(&ready) = self
                    .classic_lights
                    .get(&unit)
                    .filter(|r| r.unit() == unit && unit.pid == product.pid)
                {
                    inventory.add_classic(ready);
                } else {
                    inventory.add(product);
                }
            }
        }
    }
}

impl App {
    /// Inventory only. Do not open hardware or revive an offline receiver
    /// on behalf of a game asking which device types are present.
    pub(super) fn sdk_devices(
        &self,
        inventory: &mut chroma::Inventory,
        seen: &mut BTreeSet<(Unit, u16)>,
    ) {
        if self.hardware.lighting_disabled {
            return;
        }
        if self.streaming_link() || self.bridge_streaming() {
            inventory.include(Kind::Link);
        }
        if !self.inventory_available() {
            return;
        }
        self.hardware.sdk_physical(
            self.devices.current.map(|(unit, _)| unit),
            (self.online && self.snap.slot != 0).then_some(self.pid),
            inventory,
            seen,
        );
    }

    pub(super) fn animation_dirty(&self) -> bool {
        self.game_lights.clips.dirty() || self.game_haptics.dirty()
    }
    pub(super) fn stop_animation_preview(&mut self) {
        self.game_lights.clips.stop_preview();
    }
    pub(super) fn animation_exit_dialog(&mut self, ctx: &Context) {
        if !self.game_lights.confirm_exit || self.desk.message.is_some() {
            return;
        }
        let decision = Modal::new(Id::new("chroma-clip-exit")).show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 48.).clamp(180., 420.));
            if self.game_lights.clips.mapping_dirty() {
                heading(ui, tr("Game events"));
                ui.label(tr("Discard changes to this game event?"));
            } else if self.game_lights.clips.dirty() {
                heading(ui, tr("Chroma animations"));
                ui.label(tr("Discard your changes to the Chroma animation and exit?"));
            }
            if self.game_haptics.dirty() {
                heading(ui, tr("Game haptics"));
                ui.label(tr("Discard changes to this game event?"));
            }
            ui.horizontal_wrapped(|ui| {
                if command(ui, tr("Cancel")).clicked() {
                    Some(false)
                } else if command(ui, tr("Discard and close")).clicked() {
                    Some(true)
                } else {
                    None
                }
            })
            .inner
        });
        if let Some(exit) = decision
            .inner
            .or_else(|| decision.should_close().then_some(false))
        {
            self.game_lights.confirm_exit = false;
            // Preserve the draft if a later macro or Studio prompt vetoes exit.
            if exit {
                self.exit_after_animation(ctx);
            }
        }
    }
    pub(super) fn game_library_pending(&self) -> bool {
        self.game_lights.clips.pending() || self.game_haptics.pending()
    }
    pub(super) fn poll_game_library(&mut self, ctx: &Context, enabled: bool) {
        self.poll_bridge(ctx, enabled);
        self.poll_game_reactive(ctx, enabled);
        self.game_haptics.poll(ctx);
        if self.freyja.game_active()
            && (!enabled || ctx.input(|i| i.viewport().minimized == Some(true)))
        {
            self.freyja.stop();
        }
        if let Some(feed) = self.worker.chroma.get() {
            let visible = self.page == Screen::LightingSettings
                && !ctx.input(|i| i.viewport().minimized == Some(true));
            self.game_lights.clips.poll(ctx, feed, enabled, visible);
        }
    }
}

pub(super) fn kind_name(kind: Kind) -> &'static str {
    match kind {
        Kind::Mouse => tr("Mouse"),
        Kind::Keyboard => tr("Keyboard"),
        Kind::Keypad => tr("Keypad"),
        Kind::Mousepad => tr("Mouse mat"),
        Kind::Headset => tr("Headset"),
        Kind::Link => "Chroma Link",
    }
}
fn classes(mask: u8) -> String {
    Kind::ALL
        .into_iter()
        .filter(|k| mask & k.bit() != 0)
        .map(kind_name)
        .collect::<Vec<_>>()
        .join(" · ")
}

fn session_details(ui: &mut Ui, app: &chroma::AppInfo) {
    for (name, mask) in [
        (tr("Registered devices"), app.requested),
        (tr("Allowed devices"), app.allowed),
        (tr("Available outputs"), app.available),
        (tr("Controlling now"), app.controlling),
    ] {
        let labels = if mask == 0 {
            tr("None").to_owned()
        } else {
            classes(mask)
        };
        caption(ui, format!("{name} · {labels}"));
    }
    if !app.models.is_empty() {
        let models = app
            .models
            .iter()
            .map(|model| crate::catalog::PRODUCTS[model].name)
            .collect::<Vec<_>>()
            .join(" · ");
        caption(ui, format!("{} · {models}", tr("Model overrides")));
    }
    if let Some(report) = &app.last_event {
        commands::report(ui, report, tr("Last event"));
    }
    if let Some(age) = app.last_frame_age {
        caption(ui, trf!("Last accepted frame · {0} s ago", age.as_secs()));
    } else {
        caption(ui, tr("No frames received"));
    }
}

fn session_row(ui: &mut Ui, app: &chroma::AppInfo) {
    ui.horizontal_wrapped(|ui| {
        let category = if app.game { tr("Game") } else { tr("App") };
        caption(
            ui,
            format!(
                "{} · {category}",
                trf!("Session {0} · Rank {1}", app.session, app.rank)
            ),
        );
        if app.foreground {
            ui.colored_label(GREEN, tr("In focus"));
        } else if app.focus_reported {
            caption(ui, tr("In the background"));
        } else {
            caption(ui, tr("Focus not reported"));
        }
    });
    if app.sending == 0 {
        caption(ui, tr("Connected"));
    } else {
        caption(ui, trf!("Sending colors · {0}", classes(app.sending)));
    }
    if let Some(warning) = &app.warning {
        ui.label(notice(warning.clone()));
    }
    CollapsingHeader::new(tr("Live lighting details"))
        .id_salt(("chroma-session", app.session))
        .show(ui, |ui| session_details(ui, app));
}

impl State {
    pub(super) fn library_card(&mut self, ui: &mut Ui, feed: Option<&Feed>) {
        self.clips.ui(ui, feed);
    }
    fn update(&mut self, title: &str, policy: Policy) -> bool {
        let mut rules = self.rules.clone();
        if policy == Policy::default() {
            rules.remove(title);
        } else {
            rules.insert(title.to_owned(), policy);
        }
        if !chroma::valid_rules(&rules) {
            return false;
        }
        self.request = Some(rules);
        true
    }
    pub(super) fn applications(&mut self, ui: &mut Ui, feed: &Feed) -> Vec<reactive::Candidate> {
        let mut candidates = Vec::new();
        ui.ctx().request_repaint_after(Duration::from_millis(500));
        if !feed.listening() {
            caption(ui, notice(feed.status()));
            return candidates;
        }
        let ports = feed.ports();
        let mut ready = vec!["REST"];
        if ports.https {
            ready.push("HTTPS");
        }
        if ports.wss {
            ready.push("WSS");
        }
        if ports.websocket {
            ready.push("WebSocket");
        }
        ui.horizontal_wrapped(|ui| {
            ui.colored_label(GREEN, tr("Running"));
            caption(ui, ready.join(" · "));
        });
        if ports.tls_requested && (!ports.https || !ports.wss) {
            caption(
                ui,
                tr(
                    "Secure game lighting is unavailable. Check the local certificate and ports 54236 and 13339.",
                ),
            );
        }
        if !ports.websocket {
            caption(ui, tr("WebSocket is unavailable. Check port 13337."));
        }
        if ports.browser {
            caption(ui, tr("An approved website can use secure game lighting."));
        }
        let mut active = BTreeMap::<String, Vec<chroma::AppInfo>>::new();
        for client in feed.applications() {
            if client.reactive_source {
                candidates.push(reactive::Candidate::from(&client));
            }
            active.entry(client.title.clone()).or_default().push(client);
        }
        if active.is_empty() {
            caption(ui, tr("Waiting for a compatible game on this computer."));
        }
        let mut names: Vec<_> = active.keys().cloned().collect();
        names.extend(
            self.rules
                .keys()
                .filter(|name| !active.contains_key(*name))
                .cloned(),
        );
        if !names.is_empty() {
            caption(
                ui,
                tr(
                    "Settings apply to apps with the same title. Priority takes precedence over focus.",
                ),
            );
        }
        for name in &names {
            let prior = self.rules.get(name).copied().unwrap_or_default();
            let mut policy = prior;
            let connected = active.get(name);
            let requested = connected.map_or(63, |apps| {
                apps.iter().fold(0, |mask, app| mask | app.requested)
            });
            ui.push_id(("chroma-app", name), |ui| {
                ui.separator();
                ui.add(Label::new(RichText::new(name).strong()).wrap());
                if let Some(apps) = connected {
                    for app in apps {
                        session_row(ui, app);
                    }
                } else {
                    caption(ui, tr("Offline"));
                }
                ui.horizontal_wrapped(|ui| {
                    ui.checkbox(&mut policy.paused, tr("Pause"));
                    ui.checkbox(&mut policy.priority, tr("Priority"));
                    if prior != Policy::default() && ui.link(tr("Reset")).clicked() {
                        policy = Policy::default();
                    }
                });
                ui.collapsing(tr("Allowed devices"), |ui| {
                    ui.horizontal_wrapped(|ui| {
                        for k in Kind::ALL {
                            let bit = k.bit();
                            if requested & bit == 0 {
                                continue;
                            }
                            let mut enabled = policy.excluded & bit == 0;
                            if ui.checkbox(&mut enabled, kind_name(k)).changed() {
                                policy.excluded ^= bit;
                            }
                        }
                    });
                });
            });
            if policy != prior && !self.update(name, policy) {
                caption(ui, tr("Reset a saved app before adding more."));
            }
        }
        candidates
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chroma::testing::{registration, send, with_server};
    use serde_json::Value;

    #[derive(Default)]
    struct Editor {
        hardware: hardware::Browser,
        current: Option<Unit>,
        active: Option<u16>,
    }

    impl Editor {
        fn sdk_devices(&self, inventory: &mut chroma::Inventory, seen: &mut BTreeSet<(Unit, u16)>) {
            self.hardware
                .sdk_physical(self.current, self.active, inventory, seen);
        }
    }

    #[test]
    fn legacy_model_queries_follow_real_arrival_filters_for_every_connection() {
        use serde_json::json;
        let mut guids = BTreeSet::new();
        let mut available = BTreeSet::new();
        let mut cases = 0;
        with_server(|feed, discovery| {
            let instance = send(
                discovery,
                "POST",
                "/razer/chromasdk",
                &registration("Model queries", "game"),
            );
            let port = instance["sessionid"].as_u64().unwrap() as u16;
            for (&pid, device) in crate::catalog::PRODUCTS.iter() {
                let Some(guid) = chroma::model_guid(device.model) else {
                    continue;
                };
                guids.insert(guid);
                cases += 1;
                let expected = matches!(
                    pid,
                    0x021e
                        | 0x0227
                        | 0x0228
                        | 0x005c
                        | 0x0504
                        | 0x0510
                        | 0x0f19
                        | 0x0f09
                        | 0x0517
                        | 0x0518
                );
                let path = format!("/chromasdk/devid={guid}");
                let kind = Kind::for_product(device);
                let mut app = Editor::default();
                let unit = Unit::new(pid, b"tested USB unit", 1);
                app.hardware.connected = vec![pid];
                app.hardware.arrivals.insert(pid, unit);
                app.current = Some(unit);
                let check = |inventory, expected: bool| {
                    feed.configure(inventory, &Rules::new());
                    let result = send(port, "GET", &path, &Value::Null);
                    assert_eq!(result["result"], 0, "{pid:04X}");
                    assert_eq!(result["connected"], u8::from(expected), "{pid:04X}");
                };
                // Even a caller providing the bare product cannot turn a
                // registered name into permission to drive a preset-only lamp.
                let mut inventory = chroma::Inventory::default();
                inventory.add(device);
                check(inventory, expected);
                let arrive = |app: &Editor, expected: bool| {
                    let mut inventory = chroma::Inventory::default();
                    let mut seen = BTreeSet::new();
                    app.sdk_devices(&mut inventory, &mut seen);
                    app.sdk_devices(&mut inventory, &mut seen);
                    assert_eq!(seen.contains(&(unit, pid)), expected, "{pid:04X}");
                    check(inventory, expected);
                };
                arrive(&app, expected);
                let needs_read = matches!(pid, 0x0043 | 0x003e | 0x0208);
                if needs_read {
                    let mut new = Unit::new(pid, b"tested USB unit", 2);
                    app.hardware
                        .classic_lights
                        .insert(unit, crate::catalog::scenes::classic::Ready::simulated(new));
                    arrive(&app, false);
                    app.hardware.classic_lights.insert(
                        unit,
                        crate::catalog::scenes::classic::Ready::simulated(unit),
                    );
                    arrive(&app, true);
                    new.bluetooth = true;
                    app.hardware.arrivals.insert(pid, new);
                    arrive(&app, false);
                    app.hardware.arrivals.insert(pid, unit);
                }
                let expected = expected || needs_read;
                arrive(&app, expected);
                let status = send(port, "GET", "/chromasdk/status", &Value::Null);
                assert_eq!(
                    status["connected_mask"],
                    if expected { kind.bit() } else { 0 }
                );
                if !expected {
                    continue;
                }
                available.insert(guid);
                let color = json!({"effect":"CHROMA_STATIC","param":0x010203});
                assert_eq!(send(port, "PUT", &path, &color)["result"], 0, "{pid:04X}");
                let snapshot = feed.snapshot();
                assert!(snapshot.get(kind).is_none());
                let frame = &snapshot.product(device).unwrap().frame;
                assert_eq!(frame.kind, kind);
                assert_eq!(frame.zone(0, 0, 1), [3, 2, 1]);
                app.hardware.game_lighting_holds.insert((pid, unit));
                arrive(&app, false);
                app.hardware.game_lighting_holds.clear();
                app.hardware
                    .arrivals
                    .insert(pid, Unit::new(pid, b"tested USB unit", 2));
                arrive(&app, false);
                app.hardware.arrivals.clear();
                arrive(&app, false);
            }
            assert_eq!(
                send(port, "DELETE", "/chromasdk", &Value::Null)["result"],
                0
            );
            assert!(!feed.snapshot().active());
        });
        assert_eq!((cases, guids.len(), available.len()), (43, 34, 13));
    }

    #[test]
    fn blade_guid_queries_cannot_count_or_recolor_an_unrelated_keyboard() {
        use serde_json::json;
        let keyboard = &crate::catalog::PRODUCTS[&0x021e];
        let mut app = Editor::default();
        let mut paths = BTreeSet::new();
        for pid in [
            0x0205,
            0x0220,
            0x022d,
            0x0232,
            0x020f,
            0x0224,
            0x0210,
            0x0225,
            0x022f,
            keyboard.pid,
        ] {
            app.hardware.connected.push(pid);
            app.hardware
                .arrivals
                .insert(pid, Unit::new(pid, b"test unit", 1));
            if pid != keyboard.pid {
                let guid = chroma::model_guid(pid).unwrap();
                paths.insert(format!("/chromasdk/devid={guid}"));
            }
        }
        assert_eq!(paths.len(), 3);
        with_server(|feed, discovery| {
            let mut inventory = chroma::Inventory::default();
            let mut seen = BTreeSet::new();
            app.sdk_devices(&mut inventory, &mut seen);
            assert_eq!(
                seen,
                [(app.hardware.arrivals[&keyboard.pid], keyboard.pid)].into()
            );
            feed.configure(inventory, &Rules::new());
            let session = send(
                discovery,
                "POST",
                "/razer/chromasdk",
                &registration("Blade test", "game"),
            );
            let port = session["sessionid"].as_u64().unwrap() as u16;
            let status = send(port, "GET", "/chromasdk/status", &Value::Null);
            assert_eq!(status["count_system"], 0);
            assert_eq!(status["count_keyboard"], 1);
            for path in paths {
                let result = send(port, "GET", &path, &Value::Null);
                assert_eq!(result, json!({"result":0,"type":6,"connected":0}));
                // Logical colors may be submitted for an absent device.
                let color = json!({"effect":"CHROMA_STATIC","param":0x010203});
                assert_eq!(send(port, "PUT", &path, &color)["result"], 0);
                assert!(feed.snapshot().product(keyboard).is_none());
            }
            assert_eq!(
                send(port, "DELETE", "/chromasdk", &Value::Null)["result"],
                0
            );
            assert!(!feed.snapshot().active());
        });
    }

    #[test]
    fn same_name_clients_are_separate_and_translated_even_on_a_narrow_panel() {
        use crate::i18n::Language;
        use serde_json::json;
        with_server(|feed, discovery| {
            let open = || {
                let result = send(
                    discovery,
                    "POST",
                    "/razer/chromasdk",
                    &registration("Example", "game"),
                );
                result["sessionid"].as_u64().unwrap() as u16
            };
            let first = open();
            let second = open();
            send(
                first,
                "PUT",
                "/chromasdk/heartbeat",
                &json!({"foreground":true}),
            );
            send(
                first,
                "PUT",
                "/chromasdk/devid=F85E7473-8F03-45B6-A16E-CE26CB8D2441",
                &json!({"effect":"CHROMA_STATIC","param":7}),
            );
            let apps = feed.applications();
            assert_eq!(apps.len(), 2);
            assert!(apps[0].foreground && !apps[1].focus_reported);
            assert_eq!(apps[0].models, [0x0227]);
            let before = Language::current();
            let ctx = Context::default();
            ctx.set_pixels_per_point(1.5);
            for &lang in Language::ALL {
                lang.activate();
                crate::ui::configure_fonts(&ctx);
                let frame = crate::ui::offscreen_frame(
                    &ctx,
                    RawInput {
                        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(300., 1850.))),
                        ..Default::default()
                    },
                    |ui| {
                        ui.set_width(254.);
                        for app in &apps {
                            session_row(ui, app);
                            session_details(ui, app);
                        }
                    },
                );
                let labels = frame
                    .shapes
                    .iter()
                    .filter_map(|s| match &s.shape {
                        Shape::Text(t) => Some(&t.galley),
                        _ => None,
                    })
                    .collect::<Vec<_>>();
                for app in &apps {
                    let label = trf!("Session {0} · Rank {1}", app.session, app.rank);
                    assert!(
                        labels.iter().any(|t| t.text().contains(&label)),
                        "{lang:?} {label}"
                    );
                }
                for name in [
                    "Focus not reported",
                    "In focus",
                    "Registered devices",
                    "Available outputs",
                    "Controlling now",
                    "Model overrides",
                    "No frames received",
                ] {
                    assert!(
                        labels.iter().any(|t| t.text().contains(tr(name))),
                        "{lang:?} {name}"
                    );
                }
                if lang == Language::German {
                    assert!(labels.iter().any(|t| {
                        t.text()
                            .contains(&format!("Sitzung {} · Rang 1", apps[0].session))
                    }));
                }
                assert!(
                    labels
                        .iter()
                        .any(|t| t.text().contains(crate::catalog::PRODUCTS[&0x0227].name))
                );
                for text in labels {
                    assert!(
                        text.size().x <= 255.,
                        "{lang:?} {:?} {}",
                        text.size(),
                        text.text()
                    );
                }
            }
            before.activate();
            for port in [first, second] {
                send(port, "DELETE", "/chromasdk", &Value::Null);
            }
        });
    }

    #[test]
    fn sdk_access_requires_the_workers_lighting_arrival() {
        let mut app = Editor::default();
        with_server(|feed, discovery| {
            let instance = send(
                discovery,
                "POST",
                "/razer/chromasdk",
                &registration("Game", "game"),
            );
            let port = instance["sessionid"].as_u64().unwrap() as u16;
            let check = |app: &Editor, mask: u8| {
                let mut inventory = chroma::Inventory::default();
                let mut seen = BTreeSet::new();
                app.sdk_devices(&mut inventory, &mut seen);
                // The same endpoint can be visible in two editors.
                app.sdk_devices(&mut inventory, &mut seen);
                feed.configure(inventory, &Rules::new());
                let status = send(port, "GET", "/chromasdk/status", &Value::Null);
                assert_eq!(status["connected_mask"], mask);
                assert_eq!(status["access"], mask != 0);
            };
            let huntsman = || {
                send(
                    port,
                    "GET",
                    "/chromasdk/devid=F85E7473-8F03-45B6-A16E-CE26CB8D2441",
                    &Value::Null,
                )["connected"]
                    .as_u64()
                    .unwrap()
            };
            let keyboard = Kind::Keyboard.bit();
            let mouse = Kind::Mouse.bit();
            let pid = 0x0227;
            app.hardware.connected = vec![pid];
            check(&app, 0);
            assert_eq!(huntsman(), 0);
            app.hardware.arrivals.insert(pid, Unit::paired(pid, b"bt"));
            check(&app, 0);
            let unit = Unit::new(pid, b"keyboard", 1);
            app.hardware.arrivals.insert(pid, unit);
            app.current = Some(Unit::new(pid, b"keyboard", 2));
            check(&app, 0);
            app.current = Some(unit);
            check(&app, keyboard);
            assert_eq!(huntsman(), 1);
            app.hardware.game_lighting_holds.insert((pid, unit));
            check(&app, 0);
            assert_eq!(huntsman(), 0);
            // A manual lighting edit releases the worker hold, even while
            // startup still remembers not to revive the previous effect.
            app.hardware.game_lighting_holds.clear();
            check(&app, keyboard);
            assert_eq!(huntsman(), 1);
            app.current = None;
            app.hardware.lighting_excluded.insert(unit.folder());
            check(&app, 0);
            assert_eq!(huntsman(), 0);

            // Radio children use their receiver's arrival, never a child PID
            // treated as an independently verified USB endpoint.
            let dock = Unit::new(DOCK, b"dock", 1);
            app.hardware.connected = vec![DOCK, 0x025c, 0x00a8];
            app.hardware.radios = [(0x025c, DOCK), (0x00a8, DOCK)].into();
            app.hardware.arrivals = [(DOCK, dock.endpoint(0x025c))].into();
            check(&app, 0);
            app.hardware.arrivals.insert(DOCK, dock);
            check(&app, keyboard | mouse);
            #[cfg(windows)]
            {
                use crate::catalog::dynamic_lighting::Owner;
                app.hardware.owners.insert(DOCK, Owner::Windows);
                check(&app, 0);
                app.hardware.owners.clear();
            }
            app.hardware.lighting_excluded.insert(dock.folder());
            check(&app, 0);
            app.hardware.lighting_excluded.clear();

            // The dedicated editor has separate mouse and dock canvases.
            app.hardware.connected = vec![DOCK];
            app.hardware.radios.clear();
            app.hardware.paired_routes.insert(default_route().id);
            check(&app, 0);
            app.active = Some(default_route().id);
            check(&app, mouse | Kind::Link.bit());
            #[cfg(windows)]
            {
                use crate::catalog::dynamic_lighting::Owner;
                app.hardware.owners.insert(DONGLE, Owner::Unverified);
                check(&app, 0);
                app.hardware.owners.clear();
            }
            app.hardware.arrivals.clear();
            check(&app, 0);
            assert_eq!(
                send(port, "DELETE", "/chromasdk", &Value::Null)["result"],
                0
            );
        });
    }

    #[test]
    fn the_independent_base_counts_once_with_empty_slots_a_v2_or_a_cabled_v3() {
        use unsynapsed_engine::simulation;
        let unit = Unit::new(DOCK, b"dock", 1);
        let mut app = Editor::default();
        app.hardware.connected = vec![DOCK];
        app.hardware.arrivals.insert(DOCK, unit);
        let slots = |data| crate::pairing::Inventory::read(&mut simulation::dock(data)).unwrap();
        with_server(|feed, discovery| {
            let client = send(
                discovery,
                "POST",
                "/razer/chromasdk",
                &registration("Room", "game"),
            );
            let port = client["sessionid"].as_u64().unwrap() as u16;
            let count = |apps: &[&Editor]| {
                let mut inventory = chroma::Inventory::default();
                let mut seen = BTreeSet::new();
                for editor in apps {
                    editor.sdk_devices(&mut inventory, &mut seen);
                }
                feed.configure(inventory, &Rules::new());
                let status = send(port, "GET", "/chromasdk/status", &Value::Null);
                ["count_link", "count_mouse"].map(|key| status[key].as_u64().unwrap())
            };
            assert_eq!(count(&[&app]), [0, 0]);
            app.hardware
                .receiver_slots
                .insert(DOCK, slots([2, 1, 0, 0xa8, 1, 0, 0xe3]));
            assert_eq!(count(&[&app]), [0, 0]);
            for inventory in [
                [2, 0, 255, 255, 0, 255, 255],
                [2, 1, 0, 0xa8, 0, 2, 0x5c],
                [2, 1, 0, 0xe8, 0, 255, 255],
            ] {
                app.hardware.receiver_slots.insert(DOCK, slots(inventory));
                assert_eq!(count(&[&app, &app]), [1, 0]);
            }
            app.hardware.connected.push(WIRED);
            app.hardware
                .arrivals
                .insert(WIRED, Unit::new(WIRED, b"cable", 1));
            app.active = Some(WIRED);
            assert_eq!(count(&[&app]), [1, 1]);
            app.hardware.lighting_excluded.insert(unit.folder());
            assert_eq!(count(&[&app]), [0, 1]);
            app.hardware.lighting_excluded.clear();
            app.hardware.game_lighting_holds.insert((DOCK, unit));
            assert_eq!(count(&[&app]), [0, 1]);
            app.hardware.game_lighting_holds.clear();
            #[cfg(windows)]
            {
                app.hardware
                    .owners
                    .insert(DONGLE, crate::catalog::dynamic_lighting::Owner::Unverified);
                assert_eq!(count(&[&app]), [0, 1]);
                app.hardware.owners.clear();
            }
            app.active = Some(DOCK);
            assert_eq!(count(&[&app]), [0, 0]);
            app.hardware.paired_routes.insert(DOCK);
            assert_eq!(count(&[&app]), [1, 1]);
            let mut second = Editor::default();
            second.hardware.connected = vec![DOCK];
            second.hardware.arrivals.insert(DOCK, unit);
            second
                .hardware
                .receiver_slots
                .clone_from(&app.hardware.receiver_slots);
            assert_eq!(count(&[&second, &app, &app]), [1, 1]);
            assert_eq!(
                send(port, "DELETE", "/chromasdk", &Value::Null)["result"],
                0
            );
        });
    }

    #[test]
    fn sdk_counts_each_verified_dock_and_its_awake_children_once() {
        let keys = 0x025c;
        let editor = |unit| {
            let mut e = Editor {
                current: Some(unit),
                active: Some(DOCK),
                ..Default::default()
            };
            e.hardware.connected = vec![DOCK, keys];
            e.hardware.arrivals.insert(DOCK, unit);
            e.hardware.radios.insert(keys, DOCK);
            e.hardware.paired_routes.insert(DOCK);
            e
        };
        let a = editor(Unit::new(DOCK, b"first", 1));
        let second = Unit::new(DOCK, b"second", 2);
        let mut b = editor(second);
        with_server(|feed, discovery| {
            let instance = send(
                discovery,
                "POST",
                "/razer/chromasdk",
                &registration("Game", "game"),
            );
            let port = instance["sessionid"].as_u64().unwrap() as u16;
            let count = |b: &Editor| {
                let mut inventory = chroma::Inventory::default();
                let mut seen = BTreeSet::new();
                for editor in [&a, b, &a, b] {
                    editor.sdk_devices(&mut inventory, &mut seen);
                }
                feed.configure(inventory, &Rules::new());
                let status = send(port, "GET", "/chromasdk/status", &Value::Null);
                ["count_mouse", "count_keyboard", "count_link"]
                    .map(|key| status[key].as_u64().unwrap())
            };
            assert_eq!(count(&b), [2, 2, 2]);
            b.hardware.paired_routes.clear();
            assert_eq!(count(&b), [1, 2, 1]);
            b.hardware.paired_routes.insert(DOCK);
            assert_eq!(count(&b), [2, 2, 2]);
            b.hardware.game_lighting_holds.insert((DOCK, second));
            assert_eq!(count(&b), [1, 2, 1]);
            b.hardware.game_lighting_holds.clear();
            b.hardware.arrivals.clear();
            assert_eq!(count(&b), [1, 1, 1]);
            let next = Unit::new(DOCK, b"second", 3);
            b.hardware.arrivals.insert(DOCK, next);
            assert_eq!(count(&b), [1, 1, 1]);
            b.current = Some(next);
            assert_eq!(count(&b), [2, 2, 2]);
            assert_eq!(
                send(port, "DELETE", "/chromasdk", &Value::Null)["result"],
                0
            );
        });
    }

    #[test]
    fn ambiguous_cable_and_receiver_are_excluded_per_worker() {
        let mut app = Editor::default();
        let mut peer = Editor::default();
        let wired = Unit::new(0x00aa, b"wired", 1);
        let receiver = Unit::new(0x00ab, b"receiver", 1);
        app.hardware.connected = vec![wired.pid, receiver.pid];
        app.hardware.arrivals = [(wired.pid, wired), (receiver.pid, receiver)].into();
        with_server(|feed, discovery| {
            let instance = send(
                discovery,
                "POST",
                "/razer/chromasdk",
                &registration("Game", "game"),
            );
            let port = instance["sessionid"].as_u64().unwrap() as u16;
            let check = |apps: &[&Editor], mice: u32| {
                let mut inventory = chroma::Inventory::default();
                let mut seen = BTreeSet::new();
                for app in apps {
                    app.sdk_devices(&mut inventory, &mut seen);
                }
                feed.configure(inventory, &Rules::new());
                let status = send(port, "GET", "/chromasdk/status", &Value::Null);
                assert_eq!(status["count_mouse"], mice);
                assert_eq!(
                    status["connected_mask"],
                    if mice == 0 { 0 } else { Kind::Mouse.bit() }
                );
                assert_eq!(status["access"], mice != 0);
            };
            check(&[&app], 0);
            app.hardware.connected.reverse();
            check(&[&app], 0);
            // The worker filters reserved routes before checking ambiguity.
            app.hardware.lighting_rules.insert(
                wired.pid,
                crate::catalog::scenes::adaptive::Settings {
                    profile: "Default".into(),
                    slot: None,
                    options: crate::catalog::scenes::adaptive::Options {
                        display: true,
                        ..Default::default()
                    },
                },
            );
            check(&[&app], 1);
            app.hardware.lighting_rules.clear();
            app.hardware.lighting_excluded.insert(receiver.folder());
            check(&[&app], 1);
            app.hardware.lighting_excluded.clear();
            app.current = Some(wired);
            peer.current = Some(receiver);
            peer.hardware.connected = vec![receiver.pid];
            peer.hardware.arrivals.insert(receiver.pid, receiver);
            check(&[&app, &peer, &app], 2);
            assert_eq!(
                send(port, "DELETE", "/chromasdk", &Value::Null)["result"],
                0
            );
        });
    }

    #[test]
    fn rules_are_per_title_and_reset_removes_inactive_entries() {
        let mut s = State::default();
        let paused = Policy {
            paused: true,
            ..Default::default()
        };
        assert!(s.update("Save", paused));
        s.rules = s.request.take().unwrap();
        assert_eq!(s.rules["Save"], paused);
        assert!(!s.update("Invalid\nTitle", paused));
        assert!(s.request.is_none());
        assert!(s.update("Save", Policy::default()));
        assert!(s.request.unwrap().is_empty());
    }
}
