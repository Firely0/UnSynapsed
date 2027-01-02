//! Opt-in automatic system defaults. Never opens an audio stream. Razer link
//! status comes from the device worker. Selected HS80 rules can issue read
//! requests to that one Windows receiver, never change its settings.
//! Explicit refresh also checks saved receivers without enabling routing.
mod panel;
#[cfg(test)]
mod tests;

use super::*;
use crate::catalog::{
    audio_presence,
    levels::{
        Flow,
        outputs::{
            Key, List,
            automatic::{Availability, Entry, Headsets, ModePolicy, ModeRules, Rules, Settings},
            routing::{self, AutomaticChange},
        },
    },
    units::Unit,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, TryRecvError},
    },
    time::Instant,
};

const INTERVAL: Duration = Duration::from_secs(2);
const PROBE_INTERVAL: Duration = Duration::from_secs(4);
const FRESH: Duration = Duration::from_secs(8);
const COOLDOWN: Duration = Duration::from_secs(4);
const FULLSCREEN_INTERVAL: Duration = Duration::from_millis(500);
const FULLSCREEN_FRESH: Duration = Duration::from_secs(1);

enum Observation {
    Scan(Headsets, BTreeSet<Key>),
    Switched(routing::Change),
}

type AudioResult = Result<(List, Observation), String>;

#[derive(Clone, Copy)]
struct LinkSample {
    unit: Unit,
    at: Instant,
    online: bool,
    refreshing: bool,
}

impl LinkSample {
    fn matches(&self, now: Option<Self>) -> bool {
        now.is_some_and(|sample| self.unit == sample.unit && self.online == sample.online)
    }
}

enum Request {
    Scan(BTreeSet<Key>, bool),
    Select(AutomaticChange, Vec<LinkSample>),
}

struct Pending {
    write: bool,
    manual: bool,
    guarded: bool,
    links: Vec<LinkSample>,
    mode: Option<bool>,
    cancelled: Arc<AtomicBool>,
    // Only a mode transition may still report an already verified SET.
    // Explicit cancellation always clears this permission.
    mode_cancelled: std::cell::Cell<bool>,
    reply: Receiver<AudioResult>,
}

impl Pending {
    fn cancel(&self) {
        self.mode_cancelled.set(false);
        self.cancelled.store(true, Ordering::Release);
    }

    fn cancel_for_mode(&self) {
        if !self.cancelled.load(Ordering::Acquire) {
            self.mode_cancelled.set(true);
            self.cancelled.store(true, Ordering::Release);
        }
    }
}

impl Drop for Pending {
    fn drop(&mut self) {
        self.cancel();
    }
}

// One desktop-wide reader, independent of keyboard inventory and Gaming Mode.
// Keep native foreground queries off the UI thread (X11/AX can block).
struct FullscreenReader {
    request: mpsc::Sender<()>,
    reply: Receiver<Option<bool>>,
}

impl FullscreenReader {
    fn start(ctx: &Context) -> Option<Self> {
        let (request, requests) = mpsc::channel();
        let (results, reply) = mpsc::channel();
        let ctx = ctx.clone();
        let _ = std::thread::Builder::new()
            .name("audio fullscreen".into())
            .spawn(move || {
                while requests.recv().is_ok() {
                    // Keep the shared polling session active across Alt+Tab on Windows.
                    let mode = crate::foreground::polling_active().map(|(full, _)| full);
                    if results.send(mode).is_err() {
                        break;
                    }
                    ctx.request_repaint();
                }
            })
            .ok()?;
        Some(Self { request, reply })
    }
}

#[derive(Default)]
struct FullscreenWatch {
    reader: Option<FullscreenReader>,
    // At most one query in flight. Revoked replies are drained, never reused.
    pending: Option<(Instant, bool)>,
    sample: Option<(Instant, Option<bool>)>,
    next: Option<Instant>,
}

impl FullscreenWatch {
    fn invalidate(&mut self) {
        self.sample = None;
        self.next = None;
        if let Some((_, valid)) = &mut self.pending {
            *valid = false;
        }
    }

    fn poll(&mut self, ctx: &Context, enabled: bool, now: Instant) -> Option<bool> {
        if !enabled {
            self.invalidate();
        }
        if let Some((started, valid)) = self.pending
            && let Some(reader) = &self.reader
        {
            match reader.reply.try_recv() {
                Ok(mode) => {
                    self.pending = None;
                    if valid && now.saturating_duration_since(started) < FULLSCREEN_FRESH {
                        self.sample = Some((started, mode));
                    } else {
                        self.sample = None;
                    }
                }
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => {
                    self.reader = None;
                    self.pending = None;
                    self.sample = None;
                }
            }
        }
        if !enabled {
            return None;
        }
        ctx.request_repaint_after(FULLSCREEN_INTERVAL);
        if self.pending.is_none() && self.next.is_none_or(|next| now >= next) {
            self.next = Some(now + FULLSCREEN_INTERVAL);
            if self.reader.is_none() {
                self.reader = FullscreenReader::start(ctx);
            }
            if self
                .reader
                .as_ref()
                .is_some_and(|reader| reader.request.send(()).is_ok())
            {
                self.pending = Some((now, true));
            } else {
                self.reader = None;
                self.sample = None;
            }
        }
        // An unknown or stale read is not a fullscreen exit.
        self.sample
            .filter(|(started, _)| now.saturating_duration_since(*started) < FULLSCREEN_FRESH)
            .and_then(|(_, mode)| mode)
    }
}

fn receiver_keys(entries: &[Entry]) -> BTreeSet<Key> {
    // The backend verifies the receiver identity. Include older saved
    // endpoints that were added before their adapter could be identified.
    entries
        .iter()
        .filter(|e| e.pid.is_none())
        .map(|e| e.key)
        .collect()
}

fn selected_receivers(rules: &ModeRules<'_>) -> BTreeSet<Key> {
    receiver_keys(rules.effective_order())
}

#[derive(Default)]
struct Direction {
    policy: ModePolicy,
    list: Option<List>,
    error: Option<String>,
    pending: Option<Pending>,
    next: Option<Instant>,
    selected: Option<Key>,
    headsets: Headsets,
    display_headsets: BTreeMap<Key, (Instant, Availability)>,
    last_observation: Option<Instant>,
    mode: Option<bool>,
    refresh_requested: bool,
    refresh_at: Option<Instant>,
}
impl Direction {
    fn refresh(&mut self, now: Instant) {
        self.refresh_requested = true;
        self.display_headsets.clear();
        self.policy.interrupted();
        self.last_observation = None;
        self.refresh_at = Some(now);
        self.next = None;
        if let Some(pending) = &self.pending
            && !pending.write
        {
            pending.cancel();
        }
    }

    fn refresh_mode(&mut self, mode: Option<bool>) {
        if self.mode != mode {
            self.mode = mode;
            if mode == Some(true) {
                self.policy.begin_gaming();
            }
            self.display_headsets.clear();
            self.next = None;
            self.last_observation = None;
            self.policy.interrupted();
        }
    }

    fn manual_since(&self, now: Instant) -> Option<Instant> {
        self.refresh_at
            .filter(|at| now.saturating_duration_since(*at) < FRESH)
    }

    fn start(&mut self, ctx: &Context, flow: Flow, request: Request, mode: Option<bool>) {
        if self.pending.is_some() || unsynapsed_engine::TEST_SUPPORT {
            return;
        }
        let write = matches!(request, Request::Select(..));
        let manual = matches!(&request, Request::Scan(_, true));
        let links = match &request {
            Request::Scan(..) => Vec::new(),
            Request::Select(_, links) => links.clone(),
        };
        let guarded = !matches!(&request, Request::Scan(keys, _) if keys.is_empty());
        let cancelled = Arc::new(AtomicBool::new(false));
        let stop = Arc::clone(&cancelled);
        // A slow OS rescan must not give a receiver observation another
        // full freshness interval. The oldest consulted reading wins.
        let started = links
            .iter()
            .map(|s| s.at)
            .min()
            .unwrap_or_else(Instant::now);
        let (tx, rx) = mpsc::channel();
        let ctx = ctx.clone();
        self.next = Some(Instant::now() + INTERVAL);
        match std::thread::Builder::new()
            .name("automatic audio".into())
            .spawn(move || {
                let current = || !stop.load(Ordering::Acquire) && started.elapsed() < FRESH;
                let result = match request {
                    Request::Scan(requested, _) => {
                        routing::automatic_scan(flow, &requested, &current)
                            .map(|(list, statuses)| (list, Observation::Scan(statuses, requested)))
                    }
                    Request::Select(change, _) => change
                        .apply(flow, &current)
                        .map(|(list, change)| (list, Observation::Switched(change))),
                }
                .and_then(|result| {
                    anyhow::ensure!(current(), "Audio device scan interrupted.");
                    Ok(result)
                })
                .map_err(|e| format!("{e:#}"));
                let _ = tx.send(result);
                ctx.request_repaint();
            }) {
            Ok(_) => {
                self.pending = Some(Pending {
                    write,
                    manual,
                    guarded,
                    links,
                    mode,
                    cancelled,
                    mode_cancelled: std::cell::Cell::new(false),
                    reply: rx,
                })
            }
            Err(e) => {
                self.error = Some(e.to_string());
                self.policy.interrupted();
                if write {
                    self.policy.failed();
                }
            }
        }
    }

    fn poll(&mut self, ctx: &Context) -> bool {
        let Some(pending) = &self.pending else {
            return false;
        };
        let write = pending.write;
        let manual = pending.manual;
        let result = match pending.reply.try_recv() {
            Ok(value) => value,
            Err(TryRecvError::Empty) => {
                ctx.request_repaint_after(Duration::from_millis(100));
                return false;
            }
            Err(TryRecvError::Disconnected) => Err("Audio device scan interrupted.".into()),
        };
        let revoked = pending.cancelled.load(Ordering::Acquire);
        let verified_mode_reply = write
            && pending.mode_cancelled.get()
            && matches!(&result, Ok((_, Observation::Switched(_))));
        self.pending = None;
        if revoked && !verified_mode_reply {
            self.next = None;
            self.policy.interrupted();
            if write {
                self.policy.failed();
            }
            return false;
        }
        self.next = Some(Instant::now() + if write { COOLDOWN } else { INTERVAL });
        match result {
            Ok((list, observation)) => {
                match observation {
                    Observation::Switched(change) => self.policy.confirmed(change),
                    Observation::Scan(mut statuses, requested) => {
                        // A passive scan must not erase a recent explicit
                        // read from the UI, or reuse it for a routing decision.
                        // A requested but inconclusive read replaces the old result.
                        let now = Instant::now();
                        self.display_headsets.retain(|key, (at, _)| {
                            statuses.contains_key(key) && now.duration_since(*at) < FRESH
                        });
                        for (&key, &status) in &statuses {
                            if requested.contains(&key) {
                                self.display_headsets.insert(key, (now, status));
                            }
                        }
                        // Once recognized, an active endpoint whose hardware
                        // identity temporarily disappears remains unknown.
                        for &key in self.headsets.keys() {
                            if list.available.iter().any(|entry| entry.key == key) {
                                statuses.entry(key).or_insert(Availability::Unknown);
                            }
                        }
                        self.headsets = statuses;
                    }
                }
                self.list = Some(list);
                self.error = None;
                !write && !manual
            }
            Err(e) => {
                self.list = None;
                self.display_headsets.clear();
                self.error = Some(e);
                self.policy.interrupted();
                if write {
                    // A lost acknowledgement is ambiguous. Wait for explicit
                    // re-arming or a different candidate, never resend blindly.
                    self.policy.failed();
                }
                false
            }
        }
    }

    fn tick(
        &mut self,
        ctx: &Context,
        flow: Flow,
        rules: ModeRules<'_>,
        visible: bool,
        allowed: bool,
        presence: impl Fn(u16) -> Option<LinkSample>,
    ) {
        let mode = rules.gaming.active().then_some(rules.active).flatten();
        self.refresh_mode(mode);
        let active =
            !rules.effective_order().is_empty() || self.policy.in_session() && mode == Some(false);
        let enabled = allowed && active;
        if let Some(pending) = &self.pending {
            let mode_changed = !pending.manual && pending.mode != mode;
            if (pending.guarded && (!allowed || !pending.manual && !enabled && !mode_changed))
                || pending.links.iter().any(|sample| {
                    let current = presence(sample.unit.pid);
                    // The new mode invalidates old receiver samples. A
                    // missing sample must not discard a verified SET reply,
                    // but a known link change still revokes ownership.
                    (!mode_changed || current.is_some()) && !sample.matches(current)
                })
            {
                pending.cancel();
            } else if mode_changed {
                // Stop old work, but a verified SET that already completed
                // before cancellation is still our own change. Its reply
                // can authorize a restore after a fresh endpoint check.
                pending.cancel_for_mode();
            }
        }
        let manual = self.pending.as_ref().is_some_and(|p| p.manual);
        let scanned = self.poll(ctx);
        let now = Instant::now();
        if self.manual_since(now).is_none() {
            self.refresh_requested = false;
        }
        if manual && self.pending.is_none() && !enabled && !self.refresh_requested {
            self.next = Some(now + FRESH);
        }
        if scanned && !enabled {
            self.next = Some(now + Duration::from_secs(10));
        }
        if !enabled {
            self.policy.interrupted();
        } else if scanned
            && !self.refresh_requested
            && let Some(request) = self.decision(&rules, now, presence)
        {
            self.start(ctx, flow, request, mode);
        }
        // An explicitly requested scan is read-only. Automatic decisions
        // use their own subsequent scan of only the effective priority list.
        if self.refresh_requested && allowed && self.pending.is_none() {
            self.refresh_requested = false;
            self.start(
                ctx,
                flow,
                Request::Scan(receiver_keys(&rules.normal.order), true),
                mode,
            );
        }
        if (visible || enabled || self.refresh_requested) && self.pending.is_none() {
            let wait = self
                .next
                .map_or(Duration::ZERO, |t| t.saturating_duration_since(now));
            if wait.is_zero() {
                let requested = if enabled {
                    selected_receivers(&rules)
                } else {
                    BTreeSet::new()
                };
                self.start(ctx, flow, Request::Scan(requested, false), mode);
            } else {
                ctx.request_repaint_after(wait);
            }
        }
    }

    fn decision(
        &mut self,
        rules: &ModeRules<'_>,
        now: Instant,
        presence: impl Fn(u16) -> Option<LinkSample>,
    ) -> Option<Request> {
        let list = self.list.as_ref()?;
        // Include offline higher priorities as well as the selected device.
        // A lower priority that was never consulted cannot veto this switch.
        let links = std::cell::RefCell::new(Vec::new());
        let sample = |pid| {
            let reading = presence(pid)?;
            links.borrow_mut().push(reading);
            Some(reading.online)
        };
        let next = self.policy.observe(rules, list, sample, &self.headsets);
        let links = links.into_inner();
        if let Some(next) = next
            && links
                .iter()
                .any(|s| s.refreshing || self.last_observation.is_some_and(|p| s.at <= p))
        {
            // The worker reads one receiver at a time. Keep the first
            // observation as the cutoff until every required link has
            // refreshed, even if their replies span several OS scans.
            self.policy.await_fresh_link(next);
            return None;
        }
        self.last_observation = Some(now);
        Some(Request::Select(
            self.policy.prepare(next?, list, &self.headsets),
            links,
        ))
    }

    fn cancel(&mut self) {
        self.refresh_requested = false;
        self.refresh_at = None;
        self.display_headsets.clear();
        if let Some(pending) = &self.pending {
            pending.cancel();
        }
        self.policy.interrupted();
    }
}

#[derive(Default)]
pub(super) struct State {
    playback: Direction,
    capture: Direction,
    samples: BTreeMap<Unit, (Instant, Option<bool>)>,
    probe: Option<(RequestId, Unit, Instant)>,
    save_failed: bool,
    fullscreen: FullscreenWatch,
    mode: Option<bool>,
    mode_since: Option<Instant>,
    visible: Option<Instant>,
    // On a numbered device's Audio page the window lends this editor the
    // primary instance's settings for the draw. Never save to a unit's file.
    editor: Option<Settings>,
}
impl State {
    pub(super) fn cancel(&mut self) {
        self.playback.cancel();
        self.capture.cancel();
        self.fullscreen.invalidate();
    }

    pub(super) fn presence(
        &mut self,
        completed: Option<RequestId>,
        unit: Unit,
        result: &Result<bool, String>,
    ) -> bool {
        let Some((id, expected, started)) = self.probe else {
            return false;
        };
        if Some(id) != completed {
            return false;
        }
        self.probe = None;
        if unit == expected {
            let online = result.as_ref().ok().copied();
            self.samples.insert(unit, (started, online));
            for direction in [&self.playback, &self.capture] {
                if let Some(pending) = &direction.pending
                    && pending
                        .links
                        .iter()
                        .any(|s| s.unit == unit && Some(s.online) != online)
                {
                    pending.cancel();
                }
            }
        }
        true
    }

    fn reset_policy(&mut self, old: &Settings, new: &Settings) {
        let shared = old.gaming_enabled() != new.gaming_enabled()
            || old.keep_after_gaming != new.keep_after_gaming;
        let [playback, capture] = new.gaming_rules();
        if shared
            || old.gaming_playback != new.gaming_playback
            || old.gaming_capture != new.gaming_capture
        {
            self.fullscreen.invalidate();
        }
        for (direction, normal, gaming, override_rules) in [
            (
                &mut self.playback,
                old.playback != new.playback,
                old.gaming_playback != new.gaming_playback,
                playback,
            ),
            (
                &mut self.capture,
                old.capture != new.capture,
                old.gaming_capture != new.gaming_capture,
                capture,
            ),
        ] {
            if shared || normal || gaming {
                direction.cancel();
                direction.next = None;
            }
            if normal {
                direction.policy.rearm(false);
            }
            if shared || gaming {
                direction.policy.rearm(true);
            }
            if !override_rules.active() {
                direction.policy.disable_gaming();
            }
        }
    }
}

impl App {
    fn audio_unit(&self, pid: u16) -> Option<Unit> {
        if !self.inventory_available() || !self.hardware.inventory_current {
            return None;
        }
        // The primary inventory's `units` contains split/numbered editors,
        // not ordinary single arrivals. Those cannot be safely matched to an
        // OS endpoint by PID alone, even if only one split unit remains.
        if self.hardware.units.iter().any(|u| u.pid == pid)
            || self
                .hardware
                .connected
                .iter()
                .filter(|&&id| id == pid)
                .count()
                != 1
        {
            return None;
        }
        self.hardware
            .arrival(pid)
            .filter(|unit| unit.pid == pid && !unit.bluetooth)
    }

    pub(super) fn blocks_automatic_audio(&self) -> bool {
        self.mixer.session.is_some()
            || self.routing_audio()
            || self.audio_route.writing()
            || self.pending.is_some()
            || self.confirmation.is_some()
    }

    pub(super) fn poll_automatic_audio(&mut self, ctx: &Context, window_ready: bool) {
        if self.devices.current.is_some()
            || self.closing
            || self.exit_after_io
            || unsynapsed_engine::TEST_SUPPORT
        {
            self.automatic_audio.cancel();
            return;
        }
        let settings = self.automatic_audio_settings();
        let now = Instant::now();
        let visible = self
            .automatic_audio
            .visible
            .is_some_and(|t| t.elapsed() < COOLDOWN);
        if !visible
            && settings.empty()
            && self.automatic_audio.playback.pending.is_none()
            && self.automatic_audio.capture.pending.is_none()
        {
            return;
        }
        let settings = settings.clone();
        let allowed = window_ready
            && !self.automatic_audio.save_failed
            && !self.devices.desktop_unavailable
            && self.welcome.is_none()
            && !self.confirming_exit()
            && !self.stopped
            && !self.blocks_automatic_audio();
        let [gaming_playback, gaming_capture] = settings.gaming_rules();
        let gaming = gaming_playback.active() || gaming_capture.active();
        let mode = self
            .automatic_audio
            .fullscreen
            .poll(ctx, gaming && allowed, now);
        let playback = ModeRules {
            normal: &settings.playback,
            gaming: gaming_playback,
            keep: settings.keep_after_gaming,
            active: mode,
        };
        let capture = ModeRules {
            normal: &settings.capture,
            gaming: gaming_capture,
            keep: settings.keep_after_gaming,
            active: mode,
        };
        let state = &mut self.automatic_audio;
        if state.mode != mode {
            state.mode = mode;
            state.mode_since = Some(now);
        }
        let active_pids = [&playback, &capture]
            .into_iter()
            .flat_map(ModeRules::effective_order)
            .filter_map(|entry| entry.pid)
            .chain(state.playback.policy.restore_pid(&playback))
            .chain(state.capture.policy.restore_pid(&capture))
            .collect::<BTreeSet<_>>();
        let mut manual_pids = BTreeMap::new();
        for (direction, rules) in [(&state.playback, &playback), (&state.capture, &capture)] {
            if let Some(at) = direction.manual_since(now) {
                for pid in rules.normal.order.iter().filter_map(|entry| entry.pid) {
                    manual_pids
                        .entry(pid)
                        .and_modify(|old: &mut Instant| *old = (*old).max(at))
                        .or_insert(at);
                }
            }
        }
        let mode_since = state.mode_since;
        let required_since = |pid| {
            let mode_since = active_pids.contains(&pid).then_some(mode_since).flatten();
            mode_since
                .into_iter()
                .chain(manual_pids.get(&pid).copied())
                .max()
        };
        let targets = active_pids
            .iter()
            .copied()
            .chain(manual_pids.keys().copied())
            .filter(|&pid| allowed && audio_presence::supported(pid))
            .filter_map(|pid| self.audio_unit(pid).map(|unit| (pid, unit)))
            .collect::<BTreeMap<_, _>>();
        let state = &mut self.automatic_audio;
        state.samples.retain(|unit, (at, _)| {
            targets.get(&unit.pid) == Some(unit)
                && required_since(unit.pid).is_none_or(|since| *at >= since)
        });
        if state.probe.is_none()
            && let Some(unit) = targets
                .values()
                .copied()
                .filter(|u| {
                    state.samples.get(u).is_none_or(|(t, _)| {
                        active_pids.contains(&u.pid) && t.elapsed() >= PROBE_INTERVAL
                    })
                })
                .min_by_key(|u| state.samples.get(u).map(|(t, _)| *t))
        {
            match self.worker.submit(Job::WirelessPresence(unit)) {
                Ok(id) => state.probe = Some((id, unit, now)),
                Err(_) => {
                    state.samples.insert(unit, (now, None));
                }
            }
        }
        let samples = &state.samples;
        let presence = |pid| {
            let unit = targets.get(&pid)?;
            let (time, result) = samples.get(unit)?;
            (time.elapsed() < FRESH).then_some(LinkSample {
                unit: *unit,
                at: *time,
                online: (*result)?,
                refreshing: state
                    .probe
                    .is_some_and(|(_, expected, _)| expected == *unit),
            })
        };
        state
            .playback
            .tick(ctx, Flow::Playback, playback, visible, allowed, presence);
        state
            .capture
            .tick(ctx, Flow::Capture, capture, visible, allowed, presence);
        if state.probe.is_some() || !targets.is_empty() {
            ctx.request_repaint_after(INTERVAL);
        }
    }

    // Worker requests and receiver samples always belong to the primary
    // editor. Borrow them for the duration of a secondary editor's draw only.
    pub(super) fn lend_audio_editor(&mut self, peer: &mut App) {
        self.automatic_audio.editor = Some(self.automatic_audio_settings().clone());
        std::mem::swap(&mut peer.automatic_audio, &mut self.automatic_audio);
    }

    pub(super) fn reclaim_audio_editor(&mut self, peer: &mut App) {
        std::mem::swap(&mut peer.automatic_audio, &mut self.automatic_audio);
        if let Some(settings) = self.automatic_audio.editor.take()
            && self.automatic_audio_settings() != &settings
            && !self.apply_audio_settings(settings)
        {
            peer.info("Could not save the audio settings.");
        }
    }

    fn apply_audio_settings(&mut self, settings: Settings) -> bool {
        let old = self.automatic_audio_settings().clone();
        if self.save_automatic_audio(settings.clone()) {
            self.automatic_audio.save_failed = false;
            self.automatic_audio.reset_policy(&old, &settings);
            true
        } else {
            // A failed save must not silently continue routing after an edit.
            self.automatic_audio.cancel();
            self.automatic_audio.save_failed = true;
            false
        }
    }
}
