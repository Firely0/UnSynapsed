//! Opt-in automatic system defaults. Never opens an audio stream. Razer link
//! status comes from the device worker. Selected HS80 rules can issue read
//! requests to that one Windows receiver, never change its settings.
use super::*;
use crate::catalog::{
    PRODUCTS, audio_presence,
    levels::{
        Flow,
        outputs::{
            Key, List,
            automatic::{
                Availability, Entry, Headsets, MAX_RULES, ModePolicy, ModeRules, Rules, Settings,
                availability,
            },
            routing::{self, AutomaticChange},
        },
    },
    units::Unit,
};
use crate::i18n::uppercase;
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

type AudioResult = Result<(List, Option<Headsets>), String>;

enum Request {
    Scan(BTreeSet<Key>),
    Select(AutomaticChange),
}

struct Pending {
    write: bool,
    guarded: bool,
    mode: Option<bool>,
    cancelled: Arc<AtomicBool>,
    reply: Receiver<AudioResult>,
}

impl Pending {
    fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
    }
}

impl Drop for Pending {
    fn drop(&mut self) {
        self.cancel();
    }
}

fn combine_modes(states: impl Iterator<Item = Option<bool>>) -> Option<bool> {
    let mut result = Some(false);
    for state in states {
        match state {
            Some(true) => return Some(true),
            None => result = None,
            Some(false) => {}
        }
    }
    result
}

fn selected_receivers(rules: &ModeRules<'_>) -> BTreeSet<Key> {
    rules
        .effective_order()
        .iter()
        .filter(|entry| entry.hs80)
        .map(|entry| entry.key)
        .collect()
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
    last_observation: Option<Instant>,
}
impl Direction {
    fn start(&mut self, ctx: &Context, flow: Flow, request: Request, mode: Option<bool>) {
        if self.pending.is_some() || unsynapsed_engine::TEST_SUPPORT {
            return;
        }
        let write = matches!(request, Request::Select(_));
        let guarded = !matches!(&request, Request::Scan(keys) if keys.is_empty());
        let cancelled = Arc::new(AtomicBool::new(false));
        let stop = Arc::clone(&cancelled);
        let started = Instant::now();
        let (tx, rx) = mpsc::channel();
        let ctx = ctx.clone();
        self.next = Some(Instant::now() + INTERVAL);
        match std::thread::Builder::new()
            .name("automatic audio".into())
            .spawn(move || {
                let current = || !stop.load(Ordering::Acquire) && started.elapsed() < FRESH;
                let result = match request {
                    Request::Scan(requested) => routing::automatic_scan(flow, &requested, &current)
                        .map(|(list, statuses)| (list, Some(statuses))),
                    Request::Select(change) => {
                        change.apply(flow, &current).map(|list| (list, None))
                    }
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
                    guarded,
                    mode,
                    cancelled,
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
        let result = match pending.reply.try_recv() {
            Ok(value) => value,
            Err(TryRecvError::Empty) => {
                ctx.request_repaint_after(Duration::from_millis(100));
                return false;
            }
            Err(TryRecvError::Disconnected) => Err("Audio device scan interrupted.".into()),
        };
        let revoked = pending.cancelled.load(Ordering::Acquire);
        self.pending = None;
        if revoked {
            self.next = None;
            self.policy.interrupted();
            if write {
                self.policy.failed();
            }
            return false;
        }
        self.next = Some(Instant::now() + if write { COOLDOWN } else { INTERVAL });
        match result {
            Ok((list, statuses)) => {
                if let Some(mut statuses) = statuses {
                    // Once recognized, an active endpoint whose hardware
                    // identity temporarily disappears remains unknown.
                    for &key in self.headsets.keys() {
                        if list.available.iter().any(|entry| entry.key == key) {
                            statuses.entry(key).or_insert(Availability::Unknown);
                        }
                    }
                    self.headsets = statuses;
                }
                if write {
                    self.policy.confirmed(list.active);
                }
                self.list = Some(list);
                self.error = None;
                !write
            }
            Err(e) => {
                self.list = None;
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
        presence: impl Fn(u16) -> Option<(Instant, bool)>,
    ) {
        let mode = rules.gaming.active().then_some(rules.active).flatten();
        let active =
            !rules.effective_order().is_empty() || self.policy.in_session() && mode == Some(false);
        let enabled = allowed && active;
        if let Some(pending) = &self.pending
            && (pending.mode != mode || (pending.guarded && !enabled))
        {
            pending.cancel();
        }
        let scanned = self.poll(ctx);
        if scanned && !enabled {
            self.next = Some(Instant::now() + Duration::from_secs(10));
        }
        if !enabled {
            self.policy.interrupted();
        } else if scanned && let Some(change) = self.decision(&rules, presence) {
            self.start(ctx, flow, Request::Select(change), mode);
        }
        if (visible || enabled) && self.pending.is_none() {
            let wait = self.next.map_or(Duration::ZERO, |t| {
                t.saturating_duration_since(Instant::now())
            });
            if wait.is_zero() {
                let requested = if enabled {
                    selected_receivers(&rules)
                } else {
                    BTreeSet::new()
                };
                self.start(ctx, flow, Request::Scan(requested), mode);
            } else {
                ctx.request_repaint_after(wait);
            }
        }
    }

    fn decision(
        &mut self,
        rules: &ModeRules<'_>,
        presence: impl Fn(u16) -> Option<(Instant, bool)>,
    ) -> Option<AutomaticChange> {
        let list = self.list.as_ref()?;
        let previous = self.last_observation.replace(Instant::now());
        let reused = std::cell::Cell::new(false);
        let sample = |pid| {
            let (time, online) = presence(pid)?;
            if previous.is_some_and(|p| time <= p) {
                reused.set(true);
            }
            Some(online)
        };
        let next = self.policy.observe(rules, list, sample, &self.headsets)?;
        if reused.get() {
            self.policy.await_fresh_link(next);
            return None;
        }
        Some(AutomaticChange::new(next, list, &self.headsets))
    }

    fn cancel(&mut self) {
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
    probe: Option<(RequestId, Unit)>,
    save_failed: bool,
    visible: Option<Instant>,
    // On a numbered device's Audio page the window lends this editor the
    // primary instance's settings for the draw. Never save to a unit's file.
    editor: Option<Settings>,
}
impl State {
    pub(super) fn cancel(&mut self) {
        self.playback.cancel();
        self.capture.cancel();
    }

    pub(super) fn presence(
        &mut self,
        completed: Option<RequestId>,
        unit: Unit,
        result: &Result<bool, String>,
    ) -> bool {
        let Some((id, expected)) = self.probe else {
            return false;
        };
        if Some(id) != completed {
            return false;
        }
        self.probe = None;
        if unit == expected {
            self.samples
                .insert(unit, (Instant::now(), result.as_ref().ok().copied()));
        }
        true
    }

    fn reset_policy(&mut self, old: &Settings, new: &Settings) {
        let shared = old.gaming_enabled() != new.gaming_enabled()
            || old.keep_after_gaming != new.keep_after_gaming;
        let [playback, capture] = new.gaming_rules();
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

    // Identical keyboards get separate workers and disappear from the
    // primary USB list. Read each through its own current arrival. A
    // detached editor can stay open, but must not keep a session alive.
    fn audio_gaming_mode(&self, peers: &BTreeMap<Unit, Box<App>>) -> Option<bool> {
        if !self.inventory_available() || !self.hardware.inventory_current || self.switching_busy()
        {
            return None;
        }
        let numbered = self
            .hardware
            .units
            .iter()
            .filter(|unit| {
                PRODUCTS.get(&unit.pid).is_some_and(|p| {
                    crate::catalog::gaming::control(p).is_some()
                        || crate::catalog::gaming::software(p)
                })
            })
            .map(|unit| {
                peers
                    .get(unit)
                    .filter(|a| {
                        a.devices.current.is_some_and(|(u, _)| u == *unit)
                            && a.hardware.arrival(unit.pid) == Some(*unit)
                    })
                    .and_then(|a| a.editor_gaming_mode())
            });
        combine_modes(std::iter::once(self.editor_gaming_mode()).chain(numbered))
    }

    // A configured preference is not proof of Gaming Mode. Use the existing
    // worker watch and only confirmed, scoped samples or an active block session.
    fn editor_gaming_mode(&self) -> Option<bool> {
        use crate::catalog::{gaming, onboard};
        if !self.inventory_available() || !self.hardware.inventory_current || self.switching_busy()
        {
            return None;
        }
        if self.game_keys.blocks.as_ref().is_some_and(|session| {
            session.active()
                && self.hardware.connected.contains(&session.pid)
                && PRODUCTS.get(&session.pid).is_some_and(|p| {
                    let profile = self
                        .library
                        .products
                        .get(&p.model)
                        .map_or("Default", |s| s.selected.as_str());
                    session.profile == profile
                })
        }) {
            return Some(true);
        }
        let mut unknown = false;
        for &pid in &self.hardware.connected {
            if PRODUCTS
                .get(&pid)
                .is_none_or(|p| gaming::control(p).is_none())
            {
                continue;
            }
            let Some(unit) = self.audio_unit(pid) else {
                unknown = true;
                continue;
            };
            let slot = if onboard::spec(pid).is_some_and(|s| s.slots > 1) {
                let Some(slot) = self.active_catalog_slot(pid) else {
                    unknown = true;
                    continue;
                };
                Some(slot)
            } else {
                None
            };
            match self.worker.gaming_sample(pid, unit, slot) {
                Some((_, true)) => return Some(true),
                Some((_, false)) => {}
                None => unknown = true,
            }
        }
        (!unknown).then_some(false)
    }

    pub(super) fn blocks_automatic_audio(&self) -> bool {
        self.mixer.session.is_some()
            || self.routing_audio()
            || self.audio_route.writing()
            || self.pending.is_some()
            || self.confirmation.is_some()
    }

    pub(super) fn poll_automatic_audio(
        &mut self,
        ctx: &Context,
        window_ready: bool,
        peers: &BTreeMap<Unit, Box<App>>,
    ) {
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
        let mode = if gaming && allowed {
            ctx.request_repaint_after(Duration::from_millis(500));
            self.audio_gaming_mode(peers)
        } else {
            None
        };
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
        let targets = [&playback, &capture]
            .into_iter()
            .flat_map(ModeRules::effective_order)
            .filter_map(|entry| entry.pid)
            .chain(self.automatic_audio.playback.policy.restore_pid(&playback))
            .chain(self.automatic_audio.capture.policy.restore_pid(&capture))
            .filter(|&pid| allowed && audio_presence::supported(pid))
            .filter_map(|pid| self.audio_unit(pid).map(|unit| (pid, unit)))
            .collect::<BTreeMap<_, _>>();
        let state = &mut self.automatic_audio;
        state
            .samples
            .retain(|unit, _| targets.get(&unit.pid) == Some(unit));
        if state.probe.is_none()
            && let Some(unit) = targets
                .values()
                .copied()
                .filter(|u| {
                    state
                        .samples
                        .get(u)
                        .is_none_or(|(t, _)| t.elapsed() >= PROBE_INTERVAL)
                })
                .min_by_key(|u| state.samples.get(u).map(|(t, _)| *t))
        {
            match self.worker.submit(Job::WirelessPresence(unit)) {
                Ok(id) => state.probe = Some((id, unit)),
                Err(_) => {
                    state.samples.insert(unit, (now, None));
                }
            }
        }
        let samples = &state.samples;
        let presence = |pid| {
            let unit = targets.get(&pid)?;
            let (time, result) = samples.get(unit)?;
            (time.elapsed() < FRESH).then_some((*time, (*result)?))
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

    pub(in crate::ui) fn automatic_audio_card(&mut self, ui: &mut Ui) {
        if self.devices.current.is_some() && self.automatic_audio.editor.is_none() {
            ui.ctx().request_repaint();
            return;
        }
        if self
            .automatic_audio
            .visible
            .is_none_or(|t| t.elapsed() >= COOLDOWN)
        {
            ui.ctx().request_repaint();
        }
        self.automatic_audio.visible = Some(Instant::now());
        let old = self
            .automatic_audio
            .editor
            .as_ref()
            .unwrap_or_else(|| self.automatic_audio_settings())
            .clone();
        let mut settings = old.clone();
        let state = &mut self.automatic_audio;
        // poll_automatic_audio retains only unique, current primary units.
        let samples = &state.samples;
        let presence = |pid| {
            let (_, (time, result)) = samples.iter().find(|(u, _)| u.pid == pid)?;
            (time.elapsed() < FRESH).then_some(*result).flatten()
        };
        card(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 5.;
            header_row(ui, |ui| {
                ui.label(
                    RichText::new(uppercase(tr("Audio devices")))
                        .size(15.)
                        .color(GREEN),
                );
                FeatureDisclosure::UNOFFICIAL_SOFTWARE_BETA.show_inline(ui);
            });
            caption(
                ui,
                tr(
                    "With Automatic on, the first available device becomes the system default, even while UnSynapsed is in the tray.",
                ),
            );
            if settings
                .playback
                .order
                .iter()
                .chain(&settings.capture.order)
                .any(|entry| entry.hs80)
            {
                #[cfg(windows)]
                caption(
                    ui,
                    tr(
                        "Automatic switching checks the HS80 MAX receiver for a headset connection.",
                    ),
                );
                #[cfg(not(windows))]
                caption(
                    ui,
                    tr(
                        "Automatic switching for the HS80 MAX receiver is only available on Windows.",
                    ),
                );
            }
            if state.save_failed {
                caption(ui, tr("Paused"));
            }
            ui.push_id("auto-playback", |ui| {
                direction(
                    ui,
                    Flow::Playback,
                    &mut settings.playback,
                    &mut state.playback,
                    presence,
                    false,
                    None,
                );
            });
            ui.separator();
            ui.push_id("auto-capture", |ui| {
                direction(
                    ui,
                    Flow::Capture,
                    &mut settings.capture,
                    &mut state.capture,
                    presence,
                    false,
                    None,
                );
            });
        });
        card(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 5.;
            // The master switch controls only automatic audio overrides.
            // Retain both direction switches and endpoint choices when off.
            let writing = [&state.playback, &state.capture]
                .iter()
                .any(|direction| direction.pending.as_ref().is_some_and(|p| p.write));
            let mut gaming_enabled = settings.gaming_enabled();
            header_row(ui, |ui| {
                ui.add_enabled_ui(!writing, |ui| {
                    if leading_header_switch(ui, &mut gaming_enabled, &uppercase(tr("Gaming Mode")))
                        .changed()
                    {
                        settings.gaming_enabled = Some(gaming_enabled);
                    }
                });
                let (rect, _) = ui.allocate_exact_size(vec2(16., 16.), Sense::hover());
                help(
                    ui,
                    rect.center(),
                    tr("Apply only when Gaming Mode is active"),
                );
            });
            // Keep each gaming list an ordered subset of its ordinary list,
            // even when normal priorities are edited while gaming is off.
            let playback_choices = &settings.playback.order;
            let capture_choices = &settings.capture.order;
            sync_gaming_choices(&mut settings.gaming_playback, playback_choices);
            sync_gaming_choices(&mut settings.gaming_capture, capture_choices);
            if gaming_enabled {
                ui.add_enabled_ui(!writing, |ui| {
                    overline(ui, tr("After Gaming Mode ends"));
                    if let Some(choice) = option_strip(
                        ui,
                        &[tr("Restore previous settings"), tr("Keep")],
                        usize::from(settings.keep_after_gaming),
                    ) {
                        settings.keep_after_gaming = choice == 1;
                    }
                });
                ui.separator();
                ui.push_id("gaming-playback", |ui| {
                    direction(
                        ui,
                        Flow::Playback,
                        &mut settings.gaming_playback,
                        &mut state.playback,
                        presence,
                        true,
                        Some(playback_choices),
                    );
                });
                ui.separator();
                ui.push_id("gaming-capture", |ui| {
                    direction(
                        ui,
                        Flow::Capture,
                        &mut settings.gaming_capture,
                        &mut state.capture,
                        presence,
                        true,
                        Some(capture_choices),
                    );
                });
            }
        });
        if old != settings {
            if state.editor.is_some() {
                state.editor = Some(settings);
            } else {
                self.apply_audio_settings(settings);
            }
        }
    }
}

fn sync_gaming_choices(rules: &mut Rules, choices: &[Entry]) {
    rules.order = choices
        .iter()
        .filter(|entry| rules.order.iter().any(|old| old.key == entry.key))
        .cloned()
        .collect();
}

fn verified_headset(entry: &Entry, headsets: &Headsets) -> bool {
    entry.hs80
        || headsets.contains_key(&entry.key)
        || entry.pid.is_some_and(audio_presence::supported)
}

fn entry_display_label(entry: &Entry, list: Option<&List>) -> String {
    if let Some(output) =
        list.and_then(|list| list.available.iter().find(|output| output.key == entry.key))
    {
        return output.label.clone();
    }
    // Keep the saved role or user-assigned name when disconnected.
    entry.label.clone()
}

// Flat, keyboard-focusable actions with translated hover hints. Disabled
// arrows retain their slot so actions align on all priority rows.
fn priority_action(ui: &mut Ui, icon: &str, hint: &str, enabled: bool) -> bool {
    let response = ui.add_enabled(
        enabled,
        Button::new(RichText::new(icon).size(16.))
            .small()
            .frame(false)
            .min_size(vec2(24., 24.)),
    );
    response
        .widget_info(|| WidgetInfo::labeled(WidgetType::Button, ui.is_enabled() && enabled, hint));
    response.on_hover_text(hint).clicked()
}

fn entry_status(
    entry: &Entry,
    state: &Direction,
    presence: impl Fn(u16) -> Option<bool>,
) -> Option<&'static str> {
    let list = state.list.as_ref()?;
    let status = availability(entry, list, &presence, &state.headsets);
    // A disconnected ordinary endpoint can have the very same saved label
    // as another live one. Mark its absence without claiming hardware state.
    if !verified_headset(entry, &state.headsets) {
        return (status != Availability::Ready).then(|| tr("Unavailable"));
    }
    Some(tr(match status {
        Availability::Ready => "Connected",
        Availability::Offline => "Disconnected",
        Availability::Unknown => "Unknown",
    }))
}

fn audio_row(ui: &mut Ui, inside: impl FnOnce(&mut Ui)) {
    Frame::new()
        .fill(TILE)
        .corner_radius(5)
        .inner_margin(Margin::symmetric(8, 4))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            inside(ui);
        });
}

// Three 24-point buttons and two 4-point gaps.
const PRIORITY_ACTION_WIDTH: f32 = 80.;

fn priority_identity(ui: &mut Ui, width: f32, index: usize, label: &str, status: Option<&str>) {
    // The rank owns a fixed column; wrapped device names and status stay
    // aligned beneath the name, never underneath the rank or action buttons.
    ui.set_width(width);
    ui.horizontal_top(|ui| {
        let rank_width = 24_f32.min((width * 0.25).max(1.));
        ui.allocate_ui_with_layout(vec2(rank_width, 24.), Layout::top_down(Align::Min), |ui| {
            caption(ui, (index + 1).to_string());
        });
        let label_width = (width - rank_width - ui.spacing().item_spacing.x).max(1.);
        ui.allocate_ui_with_layout(vec2(label_width, 24.), Layout::top_down(Align::Min), |ui| {
            ui.set_width(label_width);
            ui.spacing_mut().item_spacing.y = 2.;
            ui.add(Label::new(label).wrap());
            if let Some(status) = status {
                caption(ui, status);
            }
        });
    });
}

fn direction(
    ui: &mut Ui,
    flow: Flow,
    rules: &mut Rules,
    state: &mut Direction,
    presence: impl Fn(u16) -> Option<bool>,
    gaming: bool,
    normal_choices: Option<&[Entry]>,
) {
    let writing = state.pending.as_ref().is_some_and(|p| p.write);
    let title = uppercase(tr(flow.label()));
    let automatic = tr("Automatic");
    let header_width = 32.
        + HEADER_SWITCH_GAP
        + text_width(ui, &title, 15.)
        + ui.spacing().item_spacing.x
        + text_width(ui, automatic, 13.);
    let mut heading = |ui: &mut Ui| {
        ui.add_enabled_ui(!writing, |ui| {
            leading_header_switch(ui, &mut rules.enabled, &title).on_hover_text(automatic);
        });
    };
    if header_width <= ui.available_width() {
        ui.horizontal(|ui| {
            heading(ui);
            trailing_card_actions(ui, |ui| caption(ui, automatic));
        });
    } else {
        heading(ui);
        caption(ui, automatic);
    }
    if state.policy.paused(gaming) {
        ui.horizontal_wrapped(|ui| {
            caption(ui, tr("Paused"));
            if !writing && ui.link(tr("Check again")).clicked() {
                state.policy.rearm(gaming);
                state.next = None;
            }
        });
    }
    if !gaming {
        if let Some(list) = &state.list {
            caption(
                ui,
                trf!(
                    "Current device · {0}",
                    list.label_or(list.active, tr("Unavailable"))
                ),
            );
        } else if let Some(error) = &state.error {
            caption(ui, notice(error));
        } else {
            caption(ui, tr("Reading local audio devices…"));
        }
    }
    ui.add_enabled_ui(!writing, |ui| {
        if gaming {
            caption(ui, tr("Use devices from the normal priority list"));
            let choices = normal_choices.unwrap_or_default();
            if choices.is_empty() {
                caption(ui, tr("Add devices to the normal priority list first."));
            }
            let mut selected = rules
                .order
                .iter()
                .map(|entry| entry.key)
                .collect::<Vec<_>>();
            for entry in choices {
                let mut checked = selected.contains(&entry.key);
                ui.push_id(entry.key, |ui| {
                    audio_row(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 2.;
                        let label = entry_display_label(entry, state.list.as_ref());
                        check_option(ui, &mut checked, &label);
                        if let Some(status) = entry_status(entry, state, &presence) {
                            ui.horizontal(|ui| {
                                ui.add_space(30.);
                                caption(ui, status);
                            });
                        }
                    });
                });
                if checked && !selected.contains(&entry.key) {
                    selected.push(entry.key);
                } else if !checked {
                    selected.retain(|key| *key != entry.key);
                }
            }
            // Gaming choices are an ordered subset of the normal list. Keep
            // the stored endpoint identity even when it is currently offline.
            rules.order = choices
                .iter()
                .filter(|entry| selected.contains(&entry.key))
                .cloned()
                .collect();
            return;
        }
        if card_action_row(ui, Some(tr("Priority")), &[tr("Refresh audio devices")]).is_some() {
            state.next = None;
        }
        let mut move_row = None;
        let mut remove = None;
        for (i, entry) in rules.order.iter().enumerate() {
            ui.push_id(entry.key, |ui| {
                let label = entry_display_label(entry, state.list.as_ref());
                let status = entry_status(entry, state, &presence);
                audio_row(ui, |ui| {
                    let mut actions = |ui: &mut Ui| {
                        ui.spacing_mut().item_spacing.x = 4.;
                        ui.spacing_mut().button_padding = vec2(3., 2.);
                        if priority_action(ui, "↑", tr("Move up"), i > 0) {
                            move_row = Some((i, i - 1));
                        }
                        if priority_action(ui, "↓", tr("Move down"), i + 1 < rules.order.len()) {
                            move_row = Some((i, i + 1));
                        }
                        if priority_action(ui, "×", tr("Remove"), true) {
                            remove = Some(i);
                        }
                    };
                    let width = ui.available_width();
                    let gap = ui.spacing().item_spacing.x;
                    if width >= 210. {
                        ui.horizontal(|ui| {
                            let identity_width = width - PRIORITY_ACTION_WIDTH - gap;
                            ui.allocate_ui_with_layout(
                                vec2(identity_width, 24.),
                                Layout::top_down(Align::Min),
                                |ui| priority_identity(ui, identity_width, i, &label, status),
                            );
                            ui.horizontal(&mut actions);
                        });
                    } else {
                        priority_identity(ui, width, i, &label, status);
                        trailing_card_actions(ui, |ui| {
                            // Nested left-to-right layout keeps the visual and
                            // keyboard action order: up, down, remove.
                            ui.horizontal_wrapped(&mut actions);
                        });
                    }
                });
            });
        }
        if let Some(i) = remove {
            rules.order.remove(i);
        } else if let Some((a, b)) = move_row {
            rules.order.swap(a, b);
        }
        if let Some(list) = &state.list {
            let selected = &mut state.selected;
            let candidates: Vec<_> = list
                .available
                .iter()
                .filter(|e| !rules.order.iter().any(|r| r.key == e.key))
                .collect();
            if !candidates.iter().any(|e| Some(e.key) == *selected) {
                *selected = None;
            }
            let picker = |ui: &mut Ui, selected: &mut Option<Key>| {
                card_combo(
                    ui,
                    "add-endpoint",
                    selected.map_or(tr("Choose device"), |k| list.label(k)),
                )
                .show_ui(ui, |ui| {
                    for e in &candidates {
                        ui.selectable_value(selected, Some(e.key), &e.label);
                    }
                });
            };
            let add = |ui: &mut Ui, selected: &Option<Key>| {
                ui.add_enabled_ui(rules.order.len() < MAX_RULES && selected.is_some(), |ui| {
                    command(ui, tr("Add")).clicked()
                })
                .inner
            };
            let width = ui.available_width();
            let gap = ui.spacing().item_spacing.x;
            let add_width =
                (text_width(ui, tr("Add"), 14.) + 2. * ui.spacing().button_padding.x + 4.)
                    .max(ui.spacing().interact_size.x);
            let mut clicked = false;
            if width >= add_width + gap + 160. {
                ui.horizontal(|ui| {
                    let picker_width = width - add_width - gap;
                    ui.allocate_ui_with_layout(
                        vec2(picker_width, 28.),
                        Layout::top_down(Align::Min),
                        |ui| {
                            ui.set_width(picker_width);
                            picker(ui, selected);
                        },
                    );
                    trailing_card_actions(ui, |ui| clicked = add(ui, selected));
                });
            } else {
                picker(ui, selected);
                trailing_card_actions(ui, |ui| clicked = add(ui, selected));
            }
            if clicked && let Some(e) = candidates.iter().find(|e| Some(e.key) == *selected) {
                let mut entry = Entry::from(*e);
                entry.hs80 = state.headsets.contains_key(&entry.key);
                rules.order.push(entry);
                *selected = None;
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_explicit_receivers_in_the_enabled_direction_and_mode_are_polled() {
        let entry = |id, hs80| Entry {
            key: [id; 32],
            label: "Headset".into(),
            pid: None,
            hs80,
        };
        let mut normal = Rules {
            enabled: false,
            order: vec![entry(1, true), entry(2, true), entry(3, false)],
        };
        let mut gaming = Rules {
            enabled: false,
            order: vec![entry(2, true)],
        };
        let requested = |normal: &Rules, gaming: &Rules, active| {
            selected_receivers(&ModeRules {
                normal,
                gaming,
                active,
                keep: false,
            })
        };
        assert!(requested(&normal, &gaming, None).is_empty());
        gaming.enabled = true;
        assert!(requested(&normal, &gaming, None).is_empty());
        assert!(requested(&normal, &gaming, Some(false)).is_empty());
        assert_eq!(
            requested(&normal, &gaming, Some(true)),
            BTreeSet::from([[2; 32]])
        );
        normal.enabled = true;
        assert_eq!(
            requested(&normal, &gaming, Some(false)),
            BTreeSet::from([[1; 32], [2; 32]])
        );
        assert!(requested(&normal, &gaming, None).is_empty());
    }

    #[test]
    fn closing_or_changing_settings_revokes_work_and_discards_late_replies() {
        let ctx = Context::default();
        for exit in [false, true] {
            let mut app = App::workspace(&ctx);
            let (tx, rx) = mpsc::channel();
            let cancelled = Arc::new(AtomicBool::new(false));
            app.automatic_audio.playback.pending = Some(Pending {
                write: true,
                guarded: true,
                mode: None,
                cancelled: Arc::clone(&cancelled),
                reply: rx,
            });
            if exit {
                app.request_exit(&ctx);
            } else {
                let mut settings = Settings::default();
                settings.playback.enabled = true;
                app.automatic_audio
                    .reset_policy(&Settings::default(), &settings);
            }
            assert!(cancelled.load(Ordering::Acquire));
            tx.send(Err("late response".into())).unwrap();
            let playback = &mut app.automatic_audio.playback;
            assert!(!playback.poll(&ctx));
            assert!(playback.pending.is_none() && playback.error.is_none());
        }
    }

    #[test]
    fn reusing_one_link_read_does_not_count_as_two_observations() {
        use crate::catalog::levels::outputs::Output;
        let list = List {
            active: [1; 32],
            available: vec![
                Output {
                    key: [1; 32],
                    label: "Speakers".into(),
                    pid: None,
                    blade: None,
                },
                Output {
                    key: [2; 32],
                    label: "Headset".into(),
                    pid: Some(0x568),
                    blade: None,
                },
            ],
        };
        let normal = Rules {
            enabled: true,
            order: vec![Entry::from(&list.available[1])],
        };
        let mode = ModeRules {
            normal: &normal,
            gaming: &Rules::default(),
            keep: false,
            active: None,
        };
        let mut state = Direction {
            list: Some(list),
            ..Direction::default()
        };
        let first = Instant::now();
        for _ in 0..3 {
            assert!(state.decision(&mode, |_| Some((first, true))).is_none());
        }
        assert!(
            state
                .decision(&mode, |_| Some((Instant::now(), true)))
                .is_some()
        );
    }

    #[test]
    fn audio_edits_from_numbered_windows_survive_reopening_on_the_primary_only() {
        let ctx = Context::default();
        let first = tempfile::tempdir().unwrap();
        let second = tempfile::tempdir().unwrap();
        let mut app = App::workspace(&ctx);
        app.test_desktop(&first);
        let mut peer = App::workspace(&ctx);
        peer.test_desktop(&second);
        peer.devices.current = Some((Unit::new(0x568, b"second", 1), 2));
        app.lend_audio_editor(&mut peer);
        let settings = peer.automatic_audio.editor.as_mut().unwrap();
        settings.playback.enabled = true;
        settings.playback.order.push(Entry {
            key: [2; 32],
            label: "Desk".into(),
            pid: None,
            hs80: false,
        });
        let expected = settings.clone();
        app.reclaim_audio_editor(&mut peer);
        assert!(!second.path().join("desktop.json").exists());
        assert!(peer.automatic_audio.editor.is_none());
        app.test_desktop(&first);
        assert_eq!(&expected, app.automatic_audio_settings());
    }

    #[test]
    fn automatic_audio_card_is_on_audio_preferences() {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        assert!(app.automatic_audio.visible.is_none());
        crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
            app.hardware_page(ui);
        });
        assert!(app.automatic_audio.visible.is_none());
        crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
            app.device_preferences(ui);
        });
        assert!(app.automatic_audio.visible.is_none());
        crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
            app.audio_preferences(ui);
        });
        assert!(app.automatic_audio.visible.is_some());
    }

    #[test]
    fn automatic_audio_normal_and_gaming_sections_are_separate_cards() {
        let ctx = Context::default();
        crate::ui::style::configure(&ctx);
        let mut app = App::workspace(&ctx);
        let saved = app.automatic_audio_settings().clone();
        let frame = crate::ui::offscreen_frame(
            &ctx,
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(560., 800.))),
                ..Default::default()
            },
            |ui| app.automatic_audio_card(ui),
        );
        let label = |expected: &str| {
            frame
                .shapes
                .iter()
                .find_map(|s| match &s.shape {
                    Shape::Text(t) if t.galley.text() == expected => Some(t.visual_bounding_rect()),
                    _ => None,
                })
                .unwrap_or_else(|| panic!("missing {expected}"))
        };
        let normal = label(&uppercase(tr("Audio devices")));
        let gaming = label(&uppercase(tr("Gaming Mode")));
        let surfaces: Vec<_> = frame
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                Shape::Rect(r) if r.fill == PANEL => Some(r.rect),
                _ => None,
            })
            .collect();
        assert!(
            surfaces
                .iter()
                .any(|r| r.contains_rect(normal) && !r.contains_rect(gaming))
        );
        assert!(
            surfaces
                .iter()
                .any(|r| r.contains_rect(gaming) && !r.contains_rect(normal))
        );
        assert!(normal.bottom() < gaming.top());
        assert_eq!(&saved, app.automatic_audio_settings());
    }

    #[test]
    fn an_absent_saved_device_is_distinct_from_a_live_one_with_the_same_label() {
        let active = crate::catalog::levels::outputs::Output {
            key: [1; 32],
            label: "Desk".to_string(),
            pid: None,
            blade: None,
        };
        let live = Entry::from(&active);
        let absent = Entry {
            key: [2; 32],
            ..live.clone()
        };
        let state = Direction {
            list: Some(List {
                active: live.key,
                available: vec![active],
            }),
            ..Default::default()
        };
        assert_eq!(
            entry_status(&absent, &state, |_| None),
            Some(tr("Unavailable"))
        );
        assert_eq!(entry_status(&live, &state, |_| None), None);
        assert_eq!(entry_status(&absent, &Direction::default(), |_| None), None);
    }

    #[test]
    fn automatic_audio_compact_rows_leave_saved_priorities_unchanged() {
        use crate::catalog::levels::outputs::Output;

        let headset = Entry {
            key: [1; 32],
            label: "CORSAIR HS80 MAX WIRELESS".into(),
            pid: None,
            hs80: true,
        };
        let speakers = Entry {
            key: [2; 32],
            label: "Speakers (Sound Blaster X4) — long Windows playback endpoint name".into(),
            pid: None,
            hs80: false,
        };
        let normal = Rules {
            enabled: true,
            order: vec![headset.clone(), speakers.clone()],
        };
        let gaming = Rules {
            enabled: true,
            order: vec![headset.clone()],
        };
        for width in [320., 560.] {
            let ctx = Context::default();
            crate::ui::style::configure(&ctx);
            let next = Instant::now() + INTERVAL;
            let mut state = Direction {
                list: Some(List {
                    available: vec![Output {
                        key: speakers.key,
                        pid: None,
                        label: speakers.label.clone(),
                        blade: None,
                    }],
                    active: speakers.key,
                }),
                headsets: BTreeMap::from([(headset.key, Availability::Offline)]),
                next: Some(next),
                ..Default::default()
            };
            let mut normal_edit = normal.clone();
            let mut gaming_edit = gaming.clone();
            let frame = crate::ui::offscreen_frame(
                &ctx,
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 720.))),
                    ..Default::default()
                },
                |ui| {
                    ui.push_id("normal", |ui| {
                        direction(
                            ui,
                            Flow::Playback,
                            &mut normal_edit,
                            &mut state,
                            |_| None,
                            false,
                            None,
                        );
                    });
                    ui.separator();
                    ui.push_id("gaming", |ui| {
                        direction(
                            ui,
                            Flow::Playback,
                            &mut gaming_edit,
                            &mut state,
                            |_| None,
                            true,
                            Some(&normal.order),
                        );
                    });
                },
            );
            let positions = |expected: &str| {
                frame
                    .shapes
                    .iter()
                    .filter_map(|s| match &s.shape {
                        Shape::Text(t) if t.galley.text() == expected => {
                            Some(t.visual_bounding_rect())
                        }
                        _ => None,
                    })
                    .collect::<Vec<_>>()
            };
            for icon in ["↑", "↓", "×"] {
                let rows = positions(icon);
                assert_eq!(rows.len(), 2, "{width}: {icon}");
                assert!((rows[0].center().x - rows[1].center().x).abs() <= 1.);
            }
            let speakers_rows = positions(&speakers.label);
            assert_eq!(speakers_rows.len(), 2);
            let arrows = positions("↑");
            assert!(speakers_rows[0].right() < arrows[1].left());
            // Only the recognized headset has a connection-status label,
            // in both the normal and Gaming Mode lists.
            assert_eq!(positions(tr("Disconnected")).len(), 2);
            assert!(positions(tr("Connected")).is_empty());
            assert_eq!(normal_edit, normal);
            assert_eq!(gaming_edit, gaming);
            assert_eq!(state.next, Some(next));
            assert_eq!(
                state.headsets.get(&headset.key),
                Some(&Availability::Offline)
            );
        }
    }

    #[test]
    fn gaming_audio_master_preserves_disabled_rules_and_normal_priority_links() {
        let first = Entry {
            key: [1; 32],
            label: "Example headset".into(),
            pid: None,
            hs80: true,
        };
        let second = Entry {
            key: [2; 32],
            label: "Speakers".into(),
            pid: None,
            hs80: false,
        };
        let mut settings = Settings::default();
        settings.playback.enabled = true;
        settings.playback.order = vec![first.clone(), second.clone()];
        settings.gaming_playback = settings.playback.clone();
        let saved = settings.gaming_playback.clone();

        assert!(settings.gaming_enabled()); // legacy preference
        settings.gaming_enabled = Some(false);
        assert!(settings.gaming_rules().iter().all(|rules| !rules.active()));
        assert_eq!(settings.gaming_playback, saved);
        assert!(settings.playback.active());

        settings.playback.order.reverse();
        sync_gaming_choices(&mut settings.gaming_playback, &settings.playback.order);
        assert_eq!(settings.gaming_playback.order, vec![second, first.clone()]);
        settings.playback.order.remove(0);
        sync_gaming_choices(&mut settings.gaming_playback, &settings.playback.order);
        settings.gaming_enabled = Some(true);
        assert_eq!(settings.gaming_rules()[0].order, vec![first]);
        assert!(settings.gaming_rules()[0].active());
    }

    #[test]
    fn gaming_audio_checks_numbered_keyboards_without_trusting_a_detached_editor() {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        app.hardware.inventory_current = true;
        let mut peers = BTreeMap::new();
        let pid = PRODUCTS
            .values()
            .find(|p| !p.bluetooth && crate::catalog::gaming::control(p).is_some())
            .unwrap()
            .pid;
        let first = Unit::new(pid, b"keyboard one", 1);
        let second = Unit::new(pid, b"keyboard two", 2);

        assert_eq!(app.audio_gaming_mode(&peers), Some(false));
        app.hardware.units.extend([first, second]);
        // A missing secondary inventory or missing indicator is unknown.
        assert_eq!(app.audio_gaming_mode(&peers), None);
        for (i, unit) in [first, second].into_iter().enumerate() {
            let mut peer = Box::new(App::workspace(&ctx));
            peer.devices.current = Some((unit, i + 1));
            peer.hardware.inventory_current = true;
            peer.hardware.connected.push(pid);
            peer.hardware.arrivals.insert(pid, unit);
            peers.insert(unit, peer);
        }
        assert_eq!(app.audio_gaming_mode(&peers), None);
        app.hardware.units.clear();
        assert_eq!(app.audio_gaming_mode(&peers), Some(false));
        for (states, expected) in [
            ([None, Some(false), Some(true)], Some(true)),
            ([Some(false), None, Some(false)], None),
            ([Some(false); 3], Some(false)),
        ] {
            assert_eq!(combine_modes(states.into_iter()), expected);
        }
    }

    #[test]
    fn automatic_audio_presence_requires_a_single_primary_arrival() {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        let pid = 0x568;
        let unit = Unit::new(pid, b"example", 1);
        app.hardware.inventory_current = true;
        app.hardware.connected = vec![pid];
        app.hardware.arrivals.insert(pid, unit);
        assert_eq!(app.audio_unit(pid), Some(unit));
        app.hardware.units.push(unit);
        assert_eq!(app.audio_unit(pid), None);
        app.hardware.units.clear();
        app.hardware.inventory_current = false;
        assert_eq!(app.audio_unit(pid), None);
    }
}
