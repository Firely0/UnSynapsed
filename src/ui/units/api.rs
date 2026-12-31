//! The main workspace owns the one opt-in local dashboard. Settings
//! revokes it directly, before saving an edit or waiting on other workers.
use super::*;
use crate::local_api::{Config, Server};
use std::time::Instant;

type InventoryEntry = (u16, usize, Option<Unit>, Option<crate::catalog::Battery>);

const API_RETRY_DELAY: Duration = Duration::from_secs(5);

fn api_retry_wait(retry_at: Option<Instant>, now: Instant) -> Duration {
    retry_at.map_or(Duration::ZERO, |deadline| {
        deadline.saturating_duration_since(now)
    })
}

#[derive(Default)]
pub(in crate::ui) struct Host {
    server: Option<Server>,
    applied: Option<Config>,
    retry_at: Option<Instant>,
    next_publish: Option<Instant>,
}

impl Host {
    pub(in crate::ui) fn revoke(&mut self) {
        *self = Self::default();
    }

    pub(in crate::ui) fn configure(&mut self, config: Config) {
        self.revoke();
        self.applied = Some(config);
    }

    pub(in crate::ui) fn serving(&self, config: &Config) -> bool {
        self.applied.as_ref() == Some(config) && self.server.as_ref().is_some_and(Server::running)
    }

    pub(in crate::ui) fn status(&self, game_lighting: bool) -> Option<String> {
        let config = self.applied.as_ref()?;
        Some(if !config.enabled {
            tr("Disabled").to_owned()
        } else if game_lighting && crate::chroma::reserved_port(config.port) {
            trf!(
                "Game lighting uses port {0}. Choose a different Local API port.",
                config.port
            )
        } else if self.serving(config) {
            tr("Running").to_owned()
        } else {
            tr("API unavailable; check port or token").to_owned()
        })
    }

    // Reserve all configured game listeners. Stop a prior listener before
    // starting discovery, even if the settings change came from a second window.
    pub(super) fn reserve_chroma_port(&mut self) {
        if self
            .applied
            .as_ref()
            .is_some_and(|c| crate::chroma::reserved_port(c.port))
        {
            self.server.take();
            self.retry_at = None;
        }
    }

    fn listen(&mut self, ctx: &Context, game_lighting: bool) {
        let Some(config) = &self.applied else { return };
        if !config.enabled
            || !config.valid_token()
            || config.port == 0
            || (game_lighting && crate::chroma::reserved_port(config.port))
        {
            return;
        }
        if self.server.as_ref().is_some_and(|server| !server.running()) {
            self.server.take();
            self.retry_at = Some(Instant::now() + API_RETRY_DELAY);
        }
        if self.server.is_some() {
            return;
        }
        let wait = api_retry_wait(self.retry_at, Instant::now());
        if !wait.is_zero() {
            ctx.request_repaint_after(wait);
            return;
        }
        match Server::start(config) {
            Ok(server) => {
                self.server = Some(server);
                self.next_publish = None;
                self.retry_at = None;
            }
            Err(e) => {
                eprintln!("Local API unavailable: {e}");
                self.retry_at = Some(Instant::now() + API_RETRY_DELAY);
                ctx.request_repaint_after(API_RETRY_DELAY);
            }
        }
    }
}

impl Window {
    pub(super) fn synchronize_api(&mut self, ctx: &Context) {
        if self.main.devices.api.applied.as_ref() != Some(self.main.api_config()) {
            let config = self.main.api_config().clone();
            self.main.devices.api.configure(config);
        }
        if !cfg!(test) {
            self.main
                .devices
                .api
                .listen(ctx, self.main.devices.game_lighting);
        }
    }

    // Cached readings only. Never open a device for the API.
    fn cached_inventory(&self) -> Vec<InventoryEntry> {
        let mut rows = Vec::new();
        for pid in desktop::device_pids(&self.main.hardware) {
            #[cfg(target_os = "linux")]
            if let Some(indices) = desktop::raptor_indices(&self.main.hardware, pid) {
                rows.extend(indices.map(|index| (pid, index + 1, None, None)));
                continue;
            }
            let charge = Self::cached_charge(&self.main, pid);
            rows.push((pid, 0, None, charge));
        }
        for card in &self.main.devices.cards {
            rows.push((card.pid, card.number, Some(card.unit), card.charge));
        }
        rows
    }

    fn cached_performance(&self, pid: u16, unit: Option<Unit>) -> (Option<u16>, Option<[u16; 2]>) {
        use crate::catalog::Value;
        let app = match unit {
            Some(unit) => match self.peers.get(&unit) {
                Some(app) => app,
                None => return (None, None),
            },
            None => &self.main,
        };
        if app.stopped || app.hardware.inventory_failed() {
            return (None, None);
        }
        if matches!(Screen::dedicated(pid), Some(screen) if screen != Screen::Pairing) {
            return if app.online && app.pid == Self::mouse_route(app, pid) {
                (
                    app.snap.hz.or(app.snap.shared_hz),
                    // DPI is a required, independently validated live read.
                    // Polling and the stage table can fail separately.
                    (!app.snap.dpi.contains(&0)).then_some(app.snap.dpi),
                )
            } else {
                (None, None)
            };
        }
        let selected = app.hardware.selected == Some(pid);
        let rate = if let Some(rows) = app.hardware.polling.get(&pid) {
            let slot = app.active_catalog_slot(pid);
            rows.iter()
                .find(|s| s.rule.pid == pid && (s.slot == 0 || Some(s.slot) == slot))
                .filter(|s| s.live_selector)
                .and_then(|s| s.rate)
        } else if selected {
            app.hardware
                .readings
                .iter()
                .find_map(|(c, value, _)| match value {
                    Ok(Value::Polling(hz)) if c.reads_live_polling(pid) => Some(*hz),
                    _ => None,
                })
        } else {
            None
        };
        let dpi = if selected && PRODUCTS.get(&pid).is_some_and(|p| p.family == "Mouse") {
            app.hardware
                .readings
                .iter()
                .find_map(|(_, value, _)| match value {
                    Ok(Value::Dpi(x, y)) => Some([*x, *y]),
                    _ => None,
                })
        } else {
            None
        };
        (rate, dpi)
    }

    pub(super) fn publish_api(&mut self, ctx: &Context) {
        let Some(api) = &self.main.devices.api.server else {
            return;
        };
        if self.main.stopped || !self.main.hardware.inventory_current {
            // Do not publish "zero devices" prematurely or leave an outdated
            // snapshot visible after a failed scan.
            api.publish(serde_json::Value::Null);
            self.main.devices.api.next_publish = None;
            return;
        }
        let now = Instant::now();
        if let Some(next) = self.main.devices.api.next_publish
            && next > now
        {
            ctx.request_repaint_after(next - now);
            return;
        }
        self.main.devices.api.next_publish = Some(now + Duration::from_millis(200));
        let rows: Vec<_> = self
            .cached_inventory()
            .into_iter()
            .filter_map(|(pid, number, unit, charge)| {
                let p = PRODUCTS.get(&pid)?;
                let (rate, dpi) = self.cached_performance(pid, unit);
                Some(serde_json::json!({
                    "pid": format!("{pid:04X}"), "instance": number,
                    "name": p.name, "family": p.family, "variant": p.variant,
                    "battery_percent": charge.map(|(level, _)| level),
                    "charging": charge.and_then(|(_, charging)| charging.active()),
                    "polling_hz": rate, "dpi": dpi,
                }))
            })
            .collect();
        api.publish(serde_json::Value::Array(rows));
    }

    // The Wayland tray can own this session without a native window or GL frame.
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "linux")]
    #[test]
    fn api_numbers_raptors_like_the_dashboard_without_stand_ids() {
        let ctx = Context::default();
        let mut window = Window::create(|| App::workspace(&ctx));
        let pid = crate::catalog::display::FAST;
        let mut scan = crate::worker::Inventory {
            usb: vec![pid],
            ..Default::default()
        };
        scan.raptors.usb = vec!["stand-A".into(), "stand-B".into()];
        window.main.hardware.refresh(Ok(scan), false);
        assert_eq!(
            window.cached_inventory(),
            vec![(pid, 1, None, None), (pid, 2, None, None)]
        );
    }

    #[test]
    fn game_lighting_reserves_only_configured_ports_and_revoke_clears_status() {
        let mut api = Host::default();
        let mut config = Config {
            enabled: true,
            port: crate::chroma::DISCOVERY_PORT,
            token: "synthetic".repeat(4),
        };
        api.configure(config.clone());
        api.retry_at = Some(Instant::now());
        api.reserve_chroma_port();
        assert!(api.retry_at.is_none());
        assert!(api.status(true).unwrap().contains("54235"));
        assert!(!api.serving(&config));
        api.revoke();
        assert_eq!(api.status(false), None);
        let tls = std::env::var_os("UNSYNAPSED_CHROMA_TLS_DIR").is_some();
        let (socket, free) = if tls {
            (crate::chroma::WSS_PORT, crate::chroma::WS_PORT)
        } else {
            (crate::chroma::WS_PORT, crate::chroma::WSS_PORT)
        };
        assert!(!crate::chroma::reserved_port(free));
        config.port = socket;
        api.configure(config.clone());
        api.retry_at = Some(Instant::now());
        api.reserve_chroma_port();
        assert!(api.retry_at.is_none());
        assert!(api.status(true).unwrap().contains(&socket.to_string()));
        assert!(!api.status(false).unwrap().contains(&socket.to_string()));
        assert_eq!(
            crate::chroma::reserved_port(crate::chroma::SECURE_PORT),
            tls
        );
        config.port = 8765;
        api.configure(config);
        api.retry_at = Some(Instant::now());
        api.reserve_chroma_port();
        assert!(api.retry_at.is_some());
        assert!(!api.status(true).unwrap().contains("54235"));
    }

    #[test]
    fn api_keeps_mouse_readings_on_the_current_connection_and_unit() {
        let ctx = Context::default();
        let mut window = Window::create(|| App::workspace(&ctx));
        let pid = WIRED;
        let app = &mut window.main;
        app.pid = DOCK;
        app.online = true;
        app.hardware.connected = vec![DOCK];
        app.hardware.paired_routes.insert(DOCK);
        assert_eq!(
            app.connected_products()
                .iter()
                .map(|p| p.pid)
                .collect::<Vec<_>>(),
            [DOCK, crate::model::DONGLE]
        );
        app.snap.hz = Some(8000);
        app.snap.dpi = [3200, 3200];
        app.snap.battery = Some(78);
        app.snap.charging = crate::catalog::Charge::Known(true);
        assert_eq!(Window::cached_charge(app, DOCK), None);
        assert_eq!(
            Window::cached_charge(app, pid),
            Some((78, crate::catalog::Charge::Known(true)))
        );
        assert_eq!(
            window.cached_performance(pid, None),
            (Some(8000), Some([3200; 2]))
        );
        assert_eq!(
            window.cached_performance(pid, Some(Unit::new(DOCK, b"other", 1))),
            (None, None)
        );
        for field in [
            crate::device::Unavailable::Polling,
            crate::device::Unavailable::Stages,
        ] {
            window.main.snap.unavailable = vec![field];
            assert_eq!(window.cached_performance(pid, None).1, Some([3200; 2]));
        }
        window.main.snap.unavailable.clear();
        window.main.hardware.paired_routes.clear();
        window.main.hardware.connected.push(pid);
        assert_eq!(Window::cached_charge(&window.main, pid), None);
        assert_eq!(window.cached_performance(pid, None), (None, None));
        window.main.pid = pid;
        window.main.snap.dpi = [0, 0];
        assert_eq!(window.cached_performance(pid, None), (Some(8000), None));
        window.main.stopped = true;
        assert_eq!(Window::cached_charge(&window.main, pid), None);
        assert_eq!(window.cached_performance(pid, None), (None, None));
        window.main.stopped = false;
        window
            .main
            .hardware
            .refresh(Err("Scan failed".into()), false);
        assert_eq!(Window::cached_charge(&window.main, pid), None);
        assert_eq!(window.cached_performance(pid, None), (None, None));
    }

    #[test]
    fn api_reports_verified_live_keyboard_rates_and_rejects_saved_selectors() {
        use crate::catalog::{
            Value,
            polling::{Rule, Status},
        };

        let ctx = Context::default();
        let mut window = Window::create(|| App::workspace(&ctx));
        for (pid, live_selector) in [(0x2b4, true), (0xcc, false)] {
            let control = PRODUCTS[&pid]
                .controls
                .iter()
                .copied()
                .find(|c| c.polling_control())
                .unwrap();
            let app = &mut window.main;
            app.hardware.connected = vec![pid];
            app.hardware.selected = Some(pid);
            app.hardware
                .received(pid, Ok(vec![(control, Ok(Value::Polling(500)))]));
            app.switching.observed.insert(pid, 2);
            // The verified editor value is an onboard setting in both cases.
            assert_eq!(window.cached_performance(pid, None).0, None);
            let status = Status {
                rule: Rule {
                    pid,
                    desktop: 500,
                    fullscreen: 1000,
                },
                slot: 2,
                rate: Some(1000),
                live_selector,
            };
            window.main.hardware.polling.insert(pid, vec![status]);
            assert_eq!(
                window.cached_performance(pid, None).0,
                live_selector.then_some(1000)
            );
            window.main.switching.observed.insert(pid, 3);
            assert_eq!(window.cached_performance(pid, None).0, None);
            window.main.switching.observed.insert(pid, 2);
            window.main.hardware.polling.insert(
                pid,
                vec![Status {
                    rate: None,
                    ..status
                }],
            );
            assert_eq!(window.cached_performance(pid, None).0, None);
            window.main.hardware.polling.remove(&pid);
        }
        assert!(window.main.pending.is_none());
    }

    #[test]
    fn api_preserves_ordinary_and_unbanked_polling_but_omits_controller_profiles() {
        use crate::catalog::Value;

        let ctx = Context::default();
        let mut window = Window::create(|| App::workspace(&ctx));
        for (pid, expected) in [(0x6e, Some(1000)), (0x1013, Some(1000)), (0xa45, None)] {
            let control = PRODUCTS[&pid]
                .controls
                .iter()
                .copied()
                .find(|c| c.polling_control())
                .unwrap();
            window.main.hardware.connected = vec![pid];
            window.main.hardware.selected = Some(pid);
            window
                .main
                .hardware
                .received(pid, Ok(vec![(control, Ok(Value::Polling(1000)))]));
            assert_eq!(
                window.cached_performance(pid, None).0,
                expected,
                "{pid:04X}"
            );
        }
        assert!(window.main.pending.is_none());
    }

    #[test]
    fn api_keeps_the_live_mouse_selector_separate_from_profile_and_draft() {
        use crate::catalog::{
            Control, Value,
            polling::{self, Query},
        };
        use crate::pairing::HYPERPOLLING;

        let ctx = Context::default();
        let mut window = Window::create(|| App::workspace(&ctx));
        let pid = 0xb7;
        let receiver = Some((HYPERPOLLING, false));
        let mut control =
            polling::paired_mouse(pid, HYPERPOLLING, false, Some([2, 0, 2, 0])).unwrap();
        let dpi = PRODUCTS[&pid]
            .controls
            .iter()
            .copied()
            .find(|c| matches!(c, Control::Dpi { .. }))
            .unwrap();
        window.main.hardware.connected = vec![pid];
        window.main.hardware.selected = Some(pid);
        window.main.hardware.radios.insert(pid, HYPERPOLLING);
        for (selector, expected) in [
            (Query::Profile { slot: 1, receiver }, None),
            (Query::ShortLive, Some(4000)),
            (
                Query::Both {
                    slot: 1,
                    saved: 500,
                    receiver,
                    live_size: 1,
                },
                Some(4000),
            ),
        ] {
            let Control::FastPolling { query, .. } = &mut control else {
                panic!()
            };
            *query = selector;
            window.main.hardware.readings = vec![
                (
                    control,
                    Ok(Value::Polling(4000)),
                    Some(Value::Polling(2000)),
                ),
                (dpi, Ok(Value::Dpi(1800, 1800)), None),
            ];
            assert_eq!(
                window.cached_performance(pid, None),
                (expected, Some([1800, 1800]))
            );
        }
        window.main.hardware.readings[0].1 = Err("unavailable".into());
        assert_eq!(
            window.cached_performance(pid, None),
            (None, Some([1800, 1800]))
        );
        assert!(window.main.pending.is_none());
    }

    #[test]
    fn api_retry_wait_is_bounded_and_expires() {
        let now = Instant::now();
        let deadline = now + API_RETRY_DELAY;
        assert_eq!(api_retry_wait(None, now), Duration::ZERO);
        assert_eq!(api_retry_wait(Some(deadline), now), API_RETRY_DELAY);
        assert_eq!(
            api_retry_wait(Some(deadline), now + Duration::from_secs(2)),
            Duration::from_secs(3)
        );
        assert_eq!(api_retry_wait(Some(deadline), deadline), Duration::ZERO);
        assert_eq!(
            api_retry_wait(Some(deadline), deadline + Duration::from_secs(1)),
            Duration::ZERO
        );
    }
}
