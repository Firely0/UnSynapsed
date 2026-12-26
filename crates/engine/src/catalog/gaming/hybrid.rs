//! Connection eligibility, local Hybrid preferences and read-only diagnostics.
//! Production follows the native Gaming Mode indicator; Fn+F10 stays in
//! firmware. The older experimental decoder below is not used for activation.

#[cfg(windows)]
pub mod listener;
pub mod routing;
pub mod session;

use crate::product::{Preference, Preferences, preference_key};

/// Stable, untranslated profile key. A saved preference is not permission
/// to enter driver mode; activation must independently validate capability.
pub const ENABLED: &str = "Hybrid Enabled";
pub const WIRELESS_ENABLED: &str = "Hybrid Wireless Enabled";

/// Registration is per connection, not per keyboard family. The existing
/// wired route is hardware-tested; the receiver remains a separate beta.
/// Adding a candidate here requires physical mode/LED and restoration evidence.
struct RegisteredRoute {
    pid: u16,
    model: u16,
    variant: &'static str,
    mode_tx: u8,
    preference: &'static str,
}

const REGISTERED: &[RegisteredRoute] = &[
    RegisteredRoute {
        pid: 0x02b3,
        model: 0x02b3,
        variant: "Main",
        mode_tx: 0,
        preference: ENABLED,
    },
    RegisteredRoute {
        pid: 0x02b4,
        model: 0x02b3,
        variant: "Receiver",
        mode_tx: 0,
        preference: WIRELESS_ENABLED,
    },
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Eligibility {
    /// Existing, explicitly registered (possibly beta) connection.
    Registered,
    /// Native shortcut selection is declared in the catalog, not hardware-verified.
    NativeSelection,
    /// Has a live indicator and mode protocol; read-only investigation only.
    ProbeCandidate,
    /// No suitable registered live indicator or mode protocol.
    Unsupported,
}

fn registered(pid: u16) -> Option<&'static RegisteredRoute> {
    REGISTERED.iter().find(|route| route.pid == pid)
}

/// Catalog-backed eligibility. A live indicator and mode protocol can
/// identify a diagnostic candidate, but do not authorize a driver-mode write.
pub fn eligibility(pid: u16) -> Eligibility {
    use super::super::{Control, PRODUCTS, onboard};
    let Some(p) = PRODUCTS.get(&pid) else {
        return Eligibility::Unsupported;
    };
    if p.family != "Keyboard" || p.bluetooth || p.dedicated() {
        return Eligibility::Unsupported;
    }
    if !matches!(p.variant, "Main" | "USB" | "Receiver")
        || !p.controls.contains(&Control::GameMode { live: true })
    {
        return Eligibility::Unsupported;
    }
    let Some(tx) = onboard::inputs::mode_tx(pid) else {
        return Eligibility::Unsupported;
    };
    if registered(pid)
        .is_some_and(|r| r.model == p.model && r.variant == p.variant && r.mode_tx == tx)
    {
        Eligibility::Registered
    } else if onboard::actuation::gaming::available(pid) {
        Eligibility::NativeSelection
    } else {
        Eligibility::ProbeCandidate
    }
}

/// Native-selection declarations do not prove the filter works on hardware.
/// Allow read-only diagnostics on those live routes too, without authorizing SETs.
pub fn can_read_probe(pid: u16) -> bool {
    matches!(
        eligibility(pid),
        Eligibility::Registered | Eligibility::ProbeCandidate | Eligibility::NativeSelection
    )
}

pub fn test_connection(pid: u16) -> bool {
    eligibility(pid) == Eligibility::Registered
}

pub fn opt_in_key(pid: u16) -> Option<&'static str> {
    registered(pid)
        .filter(|_| test_connection(pid))
        .map(|r| r.preference)
}

/// The actual live state is distinct from stored Gaming Mode. Diagnostics
/// require the exact selector echo before a sample can count as evidence.
#[cfg(any(windows, test))]
fn probe_indicator(link: &mut crate::link::Link) -> anyhow::Result<bool> {
    let data = link.request(0x1f, 3, 0x80, 3, &[0, 8])?;
    match data.as_slice() {
        [0, 8, flag @ 0..=1] => Ok(*flag == 1),
        _ => anyhow::bail!("Unexpected live Gaming Mode selector or value: {data:02x?}"),
    }
}

/// Only GET reports; never acquires a Guard, changes the LED, installs an
/// input hook or authorizes a candidate. A short mode reply is reported as
/// evidence, not accepted as a new write protocol.
#[derive(Debug, PartialEq, Eq)]
pub struct ReadProbe {
    pub slot: Option<u8>,
    pub mode_tx: u8,
    pub mode_reply: Vec<u8>,
    pub gaming_active: bool,
}

#[cfg(any(windows, test))]
fn read_probe_on(link: &mut crate::link::Link) -> anyhow::Result<ReadProbe> {
    use super::super::onboard;
    use anyhow::{Context, ensure};
    ensure!(
        can_read_probe(link.pid),
        "No eligible Advanced Shortcut Control read-only route"
    );
    let tx = onboard::inputs::mode_tx(link.pid).context("Unknown input protocol")?;
    let slot = onboard::baseline(link)?;
    let mode_reply = link.request(tx, 0, 0x84, 2, &[])?;
    let gaming_active = probe_indicator(link)?;
    onboard::guard(link, slot)?;
    ensure!(
        link.request(tx, 0, 0x84, 2, &[])? == mode_reply,
        "Device mode changed during the read-only probe"
    );
    onboard::guard(link, slot)?;
    Ok(ReadProbe {
        slot,
        mode_tx: tx,
        mode_reply,
        gaming_active,
    })
}

#[cfg(windows)]
pub fn read_probe(pid: u16) -> anyhow::Result<ReadProbe> {
    use super::super::{PRODUCTS, units};
    use anyhow::ensure;
    ensure!(
        !crate::TEST_SUPPORT,
        "The live probe is not available in test builds"
    );
    ensure!(
        can_read_probe(pid),
        "No eligible Advanced Shortcut Control read-only route"
    );
    let unit = units::unique_usb(pid)?;
    let scope = units::Scope::Device(unit);
    scope.run(|| {
        let mut link = PRODUCTS[&pid].open_controls()?;
        // Even if this diagnostic is extended later, its transport refuses SETs.
        link.io = Box::new(crate::link::ReadOnly(link.io));
        let probe = read_probe_on(&mut link)?;
        ensure!(
            units::discover()?.usb.contains(&pid),
            "Device arrival changed"
        );
        Ok(probe)
    })
}

pub fn enabled_for(pid: u16, prefs: &Preferences) -> bool {
    opt_in_key(pid).is_some_and(|label| {
        matches!(
            prefs.get(&preference_key("Customize", super::TITLE, label)),
            Some(Preference::Toggle(true))
        )
    })
}
pub const ALT_TAB: &str = "Hybrid Disable Alt + Tab";
pub const ALT_F4: &str = "Hybrid Disable Alt + F4";

pub fn shortcuts(prefs: &Preferences) -> (bool, bool) {
    let on = |label| {
        matches!(
            prefs.get(&preference_key("Customize", super::TITLE, label)),
            Some(Preference::Toggle(true))
        )
    };
    (on(ALT_TAB), on(ALT_F4))
}

pub fn enabled(prefs: &Preferences) -> bool {
    matches!(
        prefs.get(&preference_key("Customize", super::TITLE, ENABLED)),
        Some(Preference::Toggle(true))
    )
}

/// Store only the opt-in preference. No hardware or runtime side effects.
pub fn set_enabled(prefs: &mut Preferences, on: bool) {
    let key = preference_key("Customize", super::TITLE, ENABLED);
    if on {
        prefs.insert(key, Preference::Toggle(true));
    } else {
        prefs.remove(&key);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    ToggleGaming,
}

/// Session-local edge tracking. No writes, hooks or synthetic input.
#[derive(Debug, Default)]
pub struct Decoder {
    fn_down: bool,
    f10_down: bool,
    synchronized: bool,
}

impl Decoder {
    /// Discard state on disconnect, profile transition or lost input.
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// Accept only the observed 22-byte snapshots. Report 5 and wheel
    /// reports are deliberately ignored. The F10 bit is capture-derived,
    /// not a generic HID layout assumption.
    pub fn observe(&mut self, report: &[u8]) -> Option<Event> {
        if report.len() != 22 {
            return None;
        }
        match report[0] {
            4 => {
                match report[1] {
                    0 => self.fn_down = false,
                    1 => self.fn_down = true,
                    _ => {
                        self.reset();
                        return None;
                    }
                }
                if report[1] == 0 && !self.f10_down {
                    self.synchronized = true;
                }
                None
            }
            1 => {
                let down = report[10] & 8 != 0;
                let toggle = self.synchronized && self.fn_down && down && !self.f10_down;
                self.f10_down = down;
                toggle.then_some(Event::ToggleGaming)
            }
            _ => None,
        }
    }
}

/// Session-local event routing. The caller must supply reports only from
/// the verified physical collection owned by the active Hybrid guard.
/// No device writes are performed here.
#[derive(Debug, Default)]
pub struct EventSession {
    decoder: Decoder,
    active: bool,
}

impl EventSession {
    /// Start a fresh session only after opt-in and guard validation.
    pub fn start(&mut self, opted_in: bool, guard_valid: bool, collection_verified: bool) {
        self.decoder.reset();
        self.active = opted_in && guard_valid && collection_verified;
    }

    /// Stop on profile change, disconnect or loss of guard ownership.
    pub fn stop(&mut self) {
        self.active = false;
        self.decoder.reset();
    }

    /// Return a requested LED state, based on a fresh observed state.
    /// The caller must acknowledge the hardware write before updating state.
    pub fn observe(&mut self, report: &[u8], observed: Option<bool>) -> Option<bool> {
        if !self.active {
            return None;
        }
        match self.decoder.observe(report) {
            Some(Event::ToggleGaming) => observed.map(|on| !on),
            None => None,
        }
    }
}

/// A fresh indicator read determines whether a later write is needed.
/// An unavailable session never authorizes a read or a write.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LedPlan {
    Unchanged,
    Change { observed: bool, target: bool },
}

pub fn plan_led(observed: bool, target: bool) -> LedPlan {
    if observed == target {
        LedPlan::Unchanged
    } else {
        LedPlan::Change { observed, target }
    }
}

impl EventSession {
    /// Coordinate a decoded toggle with a verified LED transition and the
    /// caller-owned shortcut blocker. On failure, invalidate this event
    /// session and request blocker release. The caller must drop its lease.
    pub fn synchronize_toggle(
        &mut self,
        guard_valid: bool,
        report: &[u8],
        observed: Option<bool>,
        apply_led: impl FnOnce(bool) -> anyhow::Result<Option<LedPlan>>,
        mut blocker: impl FnMut(bool) -> anyhow::Result<()>,
    ) -> anyhow::Result<Option<bool>> {
        if !self.active {
            return Ok(None);
        }
        if !guard_valid {
            self.stop();
            if let Err(release) = blocker(false) {
                anyhow::bail!(
                    "Advanced Shortcut Control device lease lost. Could not release Advanced Shortcut Control blocker: {release:#}"
                );
            }
            anyhow::bail!("Advanced Shortcut Control device lease lost");
        }
        let Some(target) = self.observe(report, observed) else {
            return Ok(None);
        };
        let result: anyhow::Result<Option<bool>> = (|| {
            match apply_led(target)? {
                Some(LedPlan::Unchanged) => (),
                Some(LedPlan::Change { target: actual, .. }) if actual == target => (),
                _ => anyhow::bail!("Advanced Shortcut Control LED transition not verified"),
            }
            blocker(target)?;
            Ok(Some(target))
        })();
        match result {
            Ok(value) => Ok(value),
            Err(error) => {
                self.stop();
                if let Err(release) = blocker(false) {
                    anyhow::bail!(
                        "{error:#}. Could not release Advanced Shortcut Control blocker: {release:#}"
                    );
                }
                Err(error)
            }
        }
    }

    #[cfg(test)]
    fn sync_with(
        &self,
        guard_valid: bool,
        apply: impl FnOnce() -> anyhow::Result<LedPlan>,
    ) -> anyhow::Result<Option<LedPlan>> {
        if !self.active || !guard_valid {
            return Ok(None);
        }
        apply().map(Some)
    }

    #[cfg(test)]
    fn plan_with(
        &self,
        guard_valid: bool,
        target: bool,
        read: impl FnOnce() -> anyhow::Result<bool>,
    ) -> anyhow::Result<Option<LedPlan>> {
        if !self.active || !guard_valid {
            return Ok(None);
        }
        Ok(Some(plan_led(read()?, target)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_registered_routes_can_activate_hybrid() {
        for pid in [0x02b3, 0x02b4] {
            assert_eq!(eligibility(pid), Eligibility::Registered);
            assert!(test_connection(pid));
            assert!(opt_in_key(pid).is_some());
        }
        for pid in [0x026b, 0x026c, 0x02e6, 0x02f0] {
            assert_eq!(eligibility(pid), Eligibility::ProbeCandidate);
            assert!(!test_connection(pid));
            assert!(opt_in_key(pid).is_none());
        }
        for pid in [0x02d1, 0x02e4, 0x02e5, 0x02f4] {
            assert_eq!(eligibility(pid), Eligibility::NativeSelection);
            assert!(can_read_probe(pid));
            assert!(!test_connection(pid));
            assert!(opt_in_key(pid).is_none());
        }
        for pid in [0x024f, 0x0250, 0x0251, 0x028e, 0x02b5, 0xffff] {
            assert_eq!(eligibility(pid), Eligibility::Unsupported);
            assert!(!test_connection(pid));
            assert!(opt_in_key(pid).is_none());
        }
        let registered: Vec<_> = super::super::super::PRODUCTS
            .keys()
            .copied()
            .filter(|pid| test_connection(*pid))
            .collect();
        assert_eq!(registered, [0x02b3, 0x02b4]);
    }

    #[test]
    fn probe_reads_only_and_rejects_invalid_selector_or_changed_scope() -> anyhow::Result<()> {
        use crate::link::{Link, Transport};
        use std::collections::VecDeque;

        struct Reports {
            steps: VecDeque<([u8; 3], Vec<u8>)>,
            reply: [u8; 90],
        }
        impl Transport for Reports {
            fn send(&mut self, data: &[u8; 90]) -> anyhow::Result<()> {
                let (expected, body) = self.steps.pop_front().expect("Unexpected probe report");
                assert_eq!([data[1], data[6], data[7]], expected);
                assert!(data[7] >= 128, "The probe must never write");
                if expected == [0x1f, 3, 0x80] {
                    assert_eq!(&data[8..10], &[0, 8]);
                }
                self.reply = *data;
                self.reply[0] = 2;
                self.reply[5] = body.len() as u8;
                self.reply[8..88].fill(0);
                self.reply[8..8 + body.len()].copy_from_slice(&body);
                self.reply[88] = self.reply[2..88].iter().fold(0, |a, v| a ^ v);
                Ok(())
            }
            fn recv(&mut self) -> anyhow::Result<[u8; 90]> {
                Ok(self.reply)
            }
        }
        let fixture = |indicator: Vec<u8>, next_slot: u8, next_mode: Vec<u8>| {
            let mut steps = VecDeque::from([([0, 5, 0x84], vec![1]), ([0, 0, 0x84], vec![0])]);
            // Link::request retries a GET with a mismatched selector four
            // times; simulate every reply rather than consuming the next GET.
            let attempts = if indicator.starts_with(&[0, 8]) { 1 } else { 4 };
            for _ in 0..attempts {
                steps.push_back(([0x1f, 3, 0x80], indicator.clone()));
            }
            steps.extend([
                ([0, 5, 0x84], vec![next_slot]),
                ([0, 0, 0x84], next_mode),
                ([0, 5, 0x84], vec![1]),
            ]);
            Link {
                pid: 0x02e6,
                io: Box::new(Reports {
                    steps,
                    reply: [0; 90],
                }),
            }
        };
        let sample = read_probe_on(&mut fixture(vec![0, 8, 1], 1, vec![0]))?;
        assert_eq!(
            sample,
            ReadProbe {
                slot: Some(1),
                mode_tx: 0,
                mode_reply: vec![0],
                gaming_active: true,
            }
        );
        assert!(!test_connection(0x02e6)); // A successful GET grants no write permission.
        assert!(read_probe_on(&mut fixture(vec![1, 8, 1], 1, vec![0])).is_err());
        assert!(read_probe_on(&mut fixture(vec![0, 8, 2], 1, vec![0])).is_err());
        assert!(read_probe_on(&mut fixture(vec![0, 8, 1], 2, vec![0])).is_err());
        assert!(read_probe_on(&mut fixture(vec![0, 8, 1], 1, vec![3])).is_err());
        Ok(())
    }

    #[test]
    fn preference_defaults_off_and_is_profile_local() {
        use crate::product::Profiles;
        let mut profiles = Profiles::default();
        assert!(!enabled(&Preferences::new()));
        let prefs = profiles.preferences.entry("Default".into()).or_default();
        set_enabled(prefs, true);
        assert!(enabled(prefs));
        profiles.copy_active("Other".into(), false);
        set_enabled(profiles.preferences.get_mut("Other").unwrap(), false);
        let restored: Profiles =
            serde_json::from_slice(&serde_json::to_vec(&profiles).unwrap()).unwrap();
        assert!(enabled(&restored.preferences["Default"]));
        assert!(!enabled(&restored.preferences["Other"]));
    }

    #[test]
    fn wireless_opt_in_is_independent_and_bluetooth_is_excluded() {
        let mut prefs = Preferences::new();
        set_enabled(&mut prefs, true);
        assert!(enabled_for(0x02b3, &prefs));
        assert!(!enabled_for(0x02b4, &prefs));
        prefs.insert(
            preference_key("Customize", super::super::TITLE, WIRELESS_ENABLED),
            Preference::Toggle(true),
        );
        assert!(enabled_for(0x02b4, &prefs));
        assert!(!enabled_for(0x02b5, &prefs));
        assert!(!test_connection(0x02b5));
        set_enabled(&mut prefs, false);
        assert!(!enabled_for(0x02b3, &prefs));
        assert!(enabled_for(0x02b4, &prefs));
    }

    #[test]
    fn invalid_preference_is_off_and_native_preferences_are_unchanged() {
        let mut prefs = Preferences::new();
        let native = preference_key("Customize", super::super::TITLE, "Enabled");
        prefs.insert(native.clone(), Preference::Toggle(true));
        prefs.insert(
            preference_key("Customize", super::super::TITLE, ENABLED),
            Preference::Number(1),
        );
        assert!(!enabled(&prefs));
        set_enabled(&mut prefs, true);
        set_enabled(&mut prefs, false);
        assert_eq!(prefs.len(), 1);
        assert_eq!(prefs.get(&native), Some(&Preference::Toggle(true)));
    }

    #[test]
    fn led_plan_only_requests_actual_transitions() {
        let mut session = EventSession::default();
        session.start(true, true, true);
        for observed in [false, true] {
            assert_eq!(
                session.plan_with(true, observed, || Ok(observed)).unwrap(),
                Some(LedPlan::Unchanged)
            );
            assert_eq!(
                session.plan_with(true, !observed, || Ok(observed)).unwrap(),
                Some(LedPlan::Change {
                    observed,
                    target: !observed
                })
            );
        }
        assert!(
            session
                .plan_with(true, true, || anyhow::bail!("Read failed"))
                .is_err()
        );
    }

    #[test]
    fn led_plan_never_reads_without_active_session_and_guard() {
        let mut session = EventSession::default();
        assert_eq!(
            session
                .plan_with(true, true, || panic!("inactive read"))
                .unwrap(),
            None
        );
        session.start(true, true, true);
        assert_eq!(
            session
                .plan_with(false, true, || panic!("unguarded read"))
                .unwrap(),
            None
        );
        session.stop();
        assert_eq!(
            session
                .plan_with(true, false, || panic!("stopped read"))
                .unwrap(),
            None
        );
    }

    #[test]
    fn led_sync_requires_active_guard_and_propagates_failure() {
        let mut session = EventSession::default();
        assert_eq!(
            session.sync_with(true, || panic!("inactive sync")).unwrap(),
            None
        );
        session.start(true, true, true);
        assert_eq!(
            session
                .sync_with(false, || panic!("unguarded sync"))
                .unwrap(),
            None
        );
        assert!(
            session
                .sync_with(true, || anyhow::bail!("write failed"))
                .is_err()
        );
        assert_eq!(
            session.sync_with(true, || Ok(LedPlan::Unchanged)).unwrap(),
            Some(LedPlan::Unchanged)
        );
        session.stop();
        assert_eq!(
            session.sync_with(true, || panic!("stopped sync")).unwrap(),
            None
        );
    }

    fn snapshot(id: u8, index: usize, value: u8) -> [u8; 22] {
        let mut bytes = [0; 22];
        bytes[0] = id;
        bytes[index] = value;
        bytes
    }

    #[test]
    fn event_session_requires_opt_in_guard_and_collection() {
        let mut session = EventSession::default();
        for (opt, guard, collection) in [
            (false, true, true),
            (true, false, true),
            (true, true, false),
        ] {
            session.start(opt, guard, collection);
            session.observe(&snapshot(4, 1, 0), Some(false));
            session.observe(&snapshot(4, 1, 1), Some(false));
            assert_eq!(session.observe(&snapshot(1, 10, 8), Some(false)), None);
        }
    }

    #[test]
    fn event_session_uses_observed_state_and_resets_on_stop() {
        let mut session = EventSession::default();
        session.start(true, true, true);
        session.observe(&snapshot(4, 1, 0), Some(false));
        session.observe(&snapshot(4, 1, 1), Some(false));
        assert_eq!(
            session.observe(&snapshot(1, 10, 8), Some(false)),
            Some(true)
        );
        assert_eq!(session.observe(&snapshot(1, 10, 8), Some(true)), None);
        session.observe(&snapshot(1, 10, 0), Some(true));
        assert_eq!(session.observe(&snapshot(1, 10, 8), None), None);
        session.observe(&snapshot(1, 10, 0), Some(true));
        assert_eq!(
            session.observe(&snapshot(1, 10, 8), Some(true)),
            Some(false)
        );
        session.stop();
        assert_eq!(session.observe(&snapshot(1, 10, 8), Some(true)), None);
        session.start(true, true, true);
        session.observe(&snapshot(4, 1, 1), Some(true));
        assert_eq!(session.observe(&snapshot(1, 10, 8), Some(true)), None);
    }

    #[test]
    fn toggle_updates_blocker_only_after_led_confirmation() {
        let mut session = EventSession::default();
        session.start(true, true, true);
        session.observe(&snapshot(4, 1, 0), Some(false));
        session.observe(&snapshot(4, 1, 1), Some(false));
        let mut calls = Vec::new();
        let result = session
            .synchronize_toggle(
                true,
                &snapshot(1, 10, 8),
                Some(false),
                |target| {
                    Ok(Some(LedPlan::Change {
                        observed: false,
                        target,
                    }))
                },
                |target| {
                    calls.push(target);
                    Ok(())
                },
            )
            .unwrap();
        assert_eq!(result, Some(true));
        assert_eq!(calls, vec![true]);
    }

    #[test]
    fn failed_led_transition_releases_blocker_and_stops_session() {
        let mut session = EventSession::default();
        session.start(true, true, true);
        session.observe(&snapshot(4, 1, 0), Some(false));
        session.observe(&snapshot(4, 1, 1), Some(false));
        let mut calls = Vec::new();
        assert!(
            session
                .synchronize_toggle(
                    true,
                    &snapshot(1, 10, 8),
                    Some(false),
                    |_| anyhow::bail!("LED failure"),
                    |target| {
                        calls.push(target);
                        Ok(())
                    }
                )
                .is_err()
        );
        assert_eq!(calls, vec![false]);
        assert!(!session.active);
    }

    #[test]
    fn captured_fn_f10_edges() {
        let mut d = Decoder::default();
        // Sanitized capture frames 1141, 1145, 1149, 1153, 1159, 1163.
        assert_eq!(d.observe(&snapshot(4, 1, 0)), None);
        assert_eq!(d.observe(&snapshot(4, 1, 1)), None);
        let f10 = snapshot(1, 10, 8);
        assert_eq!(d.observe(&f10), Some(Event::ToggleGaming));
        assert_eq!(d.observe(&f10), None);
        assert_eq!(d.observe(&snapshot(1, 10, 0)), None);
        assert_eq!(d.observe(&f10), Some(Event::ToggleGaming));
        assert_eq!(d.observe(&snapshot(1, 10, 0)), None);
        assert_eq!(d.observe(&snapshot(1, 9, 4)), None); // frame 1169
    }

    #[test]
    fn no_toggle_before_sync_or_without_fn() {
        let mut d = Decoder::default();
        let f10 = snapshot(1, 10, 8);
        d.observe(&snapshot(4, 1, 1));
        assert_eq!(d.observe(&f10), None);
        d.reset();
        d.observe(&snapshot(4, 1, 0));
        assert_eq!(d.observe(&f10), None);
        d.observe(&snapshot(4, 1, 1));
        assert_eq!(d.observe(&f10), None);
    }

    #[test]
    fn invalid_fn_state_requires_resynchronization() {
        let mut d = Decoder::default();
        d.observe(&snapshot(4, 1, 0));
        d.observe(&snapshot(4, 1, 1));
        d.observe(&snapshot(4, 1, 2));
        d.observe(&snapshot(4, 1, 1));
        assert_eq!(d.observe(&snapshot(1, 10, 8)), None);
        d.observe(&snapshot(1, 10, 0));
        d.observe(&snapshot(4, 1, 0));
        d.observe(&snapshot(4, 1, 1));
        assert_eq!(d.observe(&snapshot(1, 10, 8)), Some(Event::ToggleGaming));
    }

    #[test]
    fn unrelated_reports_do_not_toggle() {
        let mut d = Decoder::default();
        d.observe(&snapshot(4, 1, 0));
        d.observe(&snapshot(4, 1, 1));
        assert_eq!(d.observe(&[0, 0, 0, 255, 0, 0, 0, 0]), None);
        assert_eq!(d.observe(&snapshot(5, 10, 8)), None);
        assert_eq!(d.observe(&[1, 8]), None);
    }
}
