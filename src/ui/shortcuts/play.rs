//! Sequential playback for explicitly reviewed desktop shortcuts. Keep
//! small references in the queue, never copies of an expanded timeline.
use super::*;
use playback::Target;
use std::collections::VecDeque;
#[cfg(test)]
use std::time::Instant;

impl App {
    /// Key Binds also lists saved, disabled links. The trigger stored on
    /// a device is a chord, so its playback method lives on the link.
    pub(in crate::ui) fn macro_shortcut_labels<'a>(
        &'a self,
        selected: &'a str,
    ) -> impl Iterator<Item = (Binding, String)> + 'a {
        self.global_links().iter().filter_map(move |link| {
            let Destination::Macro {
                name,
                revision,
                method,
            } = &link.action
            else {
                return None;
            };
            if name != selected {
                return None;
            }
            let mode = match method {
                Playback::Multiple(n) => trf!("Play {0}×", n),
                other => tr(other.label()).to_owned(),
            };
            let status = if !link.enabled {
                Some(tr("Disabled"))
            } else if self.revisions().get(name) != Some(revision) {
                Some(tr("Review"))
            } else if self.shortcuts.tester.is_some() {
                Some(tr("Local playback · Paused"))
            } else if !self.shortcuts.trigger_available(link.chord) {
                Some(tr("Unregistered"))
            } else {
                self.shortcuts
                    .last_macro
                    .as_ref()
                    .and_then(|report| report.message(link))
            };
            let mut label = format!("{} · {mode}", link.chord.label());
            if let Some(status) = status {
                label = format!("{status} · {label}");
            }
            Some((link.chord.binding(), label))
        })
    }
}

#[derive(Clone, Debug)]
pub(super) struct Request {
    pub key: Chord,
    pub devices: controls::Devices,
    pub name: String,
    pub revision: [u8; 32],
    pub method: Playback,
}
impl Request {
    fn armed(&self, links: &[Link]) -> bool {
        links.iter().any(|l|l.enabled && l.chord==self.key &&
            matches!(&l.action,Destination::Macro{name,revision,method} if name==&self.name && revision==&self.revision && method==&self.method))
    }
}

// One session-only result, scoped to the exact reviewed assignment.
// A completed playback says nothing about what the target consumed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ResultKind {
    Active,
    Finished,
    Stopped,
    Failed,
}
pub(super) struct Report {
    key: Chord,
    revision: [u8; 32],
    method: Playback,
    kind: ResultKind,
}
impl Report {
    pub(super) fn message(&self, link: &Link) -> Option<&'static str> {
        let Destination::Macro {
            revision, method, ..
        } = &link.action
        else {
            return None;
        };
        if !link.enabled
            || link.chord != self.key
            || *revision != self.revision
            || *method != self.method
        {
            return None;
        }
        Some(match self.kind {
            ResultKind::Active => tr("Playback active"),
            ResultKind::Finished => tr(
                "Last playback finished in UnSynapsed. The target app may still ignore the input.",
            ),
            ResultKind::Stopped => tr("Last playback stopped or lost focus."),
            ResultKind::Failed => tr("Last playback failed."),
        })
    }
}

#[derive(Default)]
pub(super) struct Queue(VecDeque<(PressTime, Request)>);

impl Queue {
    fn push(&mut self, now: PressTime, item: Request) -> bool {
        if self.0.len() >= 31 {
            return false;
        }
        self.0.push_back((now, item));
        true
    }
    fn pop(&mut self, now: PressTime, links: &[Link]) -> Option<Request> {
        let (t, r) = self.0.pop_front()?;
        if t.age_at(now) >= Duration::from_secs(120) || !r.armed(links) {
            self.0.clear();
            return None;
        }
        Some(r)
    }
}

impl State {
    pub(in crate::ui) fn links_changed(&mut self, previous: &[Link], next: &[Link]) {
        // The desktop can keep the registration when the action on a key
        // changes. A press from before Save belongs to the old assignment.
        self.tester = None;
        self.registry.discard_pending();
        self.stand.links_changed();
        self.sensitivity.retain(|key, _| {
            previous.iter().find(|l| l.chord == *key) == next.iter().find(|l| l.chord == *key)
        });
        self.wheel_readings.retain_links(next);
        self.room.retain_links(next);
        if self.fly.as_ref().is_some_and(|g| !g.saved(next)) {
            self.fly = None;
        }
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        self.wheel_access.retain_links(next);
        self.cancel_playback();
        if let Some(report) = &self.last_macro
            && previous.iter().find(|l| l.chord == report.key)
                != next.iter().find(|l| l.chord == report.key)
        {
            self.last_macro = None;
        }
    }

    fn trigger_available(&self, key: Chord) -> bool {
        // A lost listener can leave the saved link enabled but unable
        // to stop an active toggle. Do not continue or advance its queue.
        self.registry.registered(key)
    }

    // A new attempt must be distinguishable from an earlier successful
    // test of the same shortcut. Refreshes and releases reuse its number.
    pub(super) fn report_attempt(&mut self, report: Report) {
        self.macro_attempt = self.macro_attempt.saturating_add(1);
        self.last_macro = Some(report);
    }

    // A second ordinary press is a stop, never an implicit queue. A press
    // for a different shortcut needs its own result unless the original
    // playback failed to release, which must remain visible.
    pub(super) fn stop_for_press(&mut self, key: Chord, revision: [u8; 32], method: Playback) {
        let stopping = self.last_macro.as_ref().is_some_and(|r| {
            r.kind == ResultKind::Active
                && r.key == key
                && r.revision == revision
                && r.method == method
        });
        self.cancel_playback();
        if !stopping && self.stop_error.is_none() {
            self.report_attempt(Report {
                key,
                revision,
                method,
                kind: ResultKind::Stopped,
            });
        }
    }

    pub(super) fn cancel_button6(&mut self) {
        if let Some(mut session) = self.button6.take()
            && let Err(error) = session.stop()
        {
            self.playback_failed(error);
        }
    }
    fn enqueue(&mut self, request: Request) -> bool {
        if self.queue.push(PressTime::now(), request) {
            return true;
        }
        // The OS listener and device queue may both have more of this
        // same burst waiting. None of it should restart playback.
        self.discard_pending();
        self.cancel_playback();
        false
    }

    pub(super) fn cancel_playback(&mut self) {
        self.stand.playback = None;
        self.toggle_at = None;
        self.device_step = None;
        self.devices = Default::default();
        let result = self
            .playing
            .take()
            .map(|mut session| session.stop())
            .transpose();
        if let Some(r) = &mut self.last_macro
            && r.kind == ResultKind::Active
        {
            r.kind = if result.is_ok() {
                ResultKind::Stopped
            } else {
                ResultKind::Failed
            };
        }
        if let Err(error) = result {
            self.playback_failed(error);
        }
        self.queue.0.clear();
    }

    pub(in crate::ui) fn playback_failed(&mut self, error: impl ToString) {
        self.stop_error.get_or_insert_with(|| error.to_string());
    }

    fn worker_progress(
        &mut self,
        assignment: Option<(Chord, [u8; 32], Playback)>,
        result: anyhow::Result<playback::Progress>,
    ) -> Option<playback::Progress> {
        if let Some((key, revision, method)) = assignment {
            self.last_macro = Some(Report {
                key,
                revision,
                method,
                kind: match &result {
                    Ok(playback::Progress::Playing) => ResultKind::Active,
                    Ok(playback::Progress::Done) => ResultKind::Finished,
                    Ok(playback::Progress::Interrupted) => ResultKind::Stopped,
                    Err(_) => ResultKind::Failed,
                },
            });
        }
        match result {
            Ok(progress) => Some(progress),
            Err(error) => {
                self.playback_failed(error);
                None
            }
        }
    }
}

impl App {
    // A worker can fail before cancellation gets to join it. Treat that
    // just like a failed stop, including failed releases. A second press
    // must not replace the failed result or start another desktop action.
    pub(in crate::ui) fn halt_on_failure(&mut self) -> bool {
        if self.shortcuts.stop_error.is_none() {
            return false;
        }
        self.shortcuts.revoke_launches();
        self.shortcuts.cancel_playback();
        // Drain only existing listeners. Recovery must never open a device.
        self.shortcuts.speaker_watch.discard_pending();
        self.shortcuts.stand.discard_pending();
        self.shortcuts.discard_pending();
        if let Some(error) = self.shortcuts.stop_error.take() {
            self.info(error);
        }
        true
    }

    pub(super) fn play_link(&mut self, request: Request, expected: Option<&Target>) {
        if let Some(active) = &self.shortcuts.playing {
            // The foreground may already have returned to the previous
            // window. Never append another window's press to its queue.
            if request.method != Playback::Queue || !active.target.accepts(expected) {
                self.shortcuts
                    .stop_for_press(request.key, request.revision, request.method);
                return;
            }
            if !active.target.active() {
                self.shortcuts.cancel_playback();
                if self.shortcuts.stop_error.is_some() {
                    return;
                }
            } else if matches!(active.method, Playback::Held | Playback::Toggle)
                || active.combined.is_some()
            {
                self.msg = "Stop the current shortcut before starting a queue.".into();
                return;
            } else {
                if !self.shortcuts.enqueue(request) {
                    self.info("Macro queue full. Playback stopped.");
                }
                return;
            }
        }
        self.start_item(request, expected);
    }
    fn start_item(&mut self, r: Request, target: Option<&Target>) {
        let next = self
            .shortcuts
            .sequences
            .get(&r.key)
            .filter(|s| s.0 == r.revision)
            .map_or(0, |s| s.1);
        let triggers = self
            .global_links()
            .iter()
            .filter(|l| l.enabled)
            .map(|l| l.chord)
            .collect::<Vec<_>>();
        let mut report = Report {
            key: r.key,
            revision: r.revision,
            method: r.method,
            kind: ResultKind::Active,
        };
        match playback::Session::start(
            r.key,
            &self.shortcuts.registry,
            playback::Shortcut {
                name: &r.name,
                library: &self.library.macros,
                approved: r.revision,
                triggers: &triggers,
                method: r.method,
                target,
            },
            &self.shortcuts.writer,
            next,
            &self.wake,
        ) {
            Ok(session) => {
                self.shortcuts.devices = r.devices;
                self.shortcuts.playing = Some(session);
            }
            Err(e) => {
                self.shortcuts.cancel_playback();
                report.kind = ResultKind::Failed;
                self.shortcuts.playback_failed(e);
            }
        }
        self.shortcuts.report_attempt(report);
    }
    pub(super) fn poll_button6(&mut self, ctx: &Context) {
        let Some(mut session) = self.shortcuts.button6.take() else {
            return;
        };
        // Check the release even when the physical source has disappeared.
        if self.editor.game_take.is_some() || !self.global_links().iter().any(|l| {
            l.enabled
                && matches!(l.action, Destination::MouseButton6 { model } if self.button6_available(model))
                && self.shortcuts.trigger_available(l.chord)
                && session.trigger.is_some_and(|key| l.conflicts(key, false))
        }) {
            self.shortcuts.button6 = Some(session);
            self.shortcuts.cancel_button6();
            return;
        }
        if let Some(playback::Progress::Playing) =
            self.shortcuts.worker_progress(None, session.tick())
        {
            self.shortcuts.button6 = Some(session);
            ctx.request_repaint_after(Duration::from_millis(100));
        }
    }
    pub(super) fn poll_shortcut_playback(&mut self, ctx: &Context) {
        let Some(mut s) = self.shortcuts.playing.take() else {
            return;
        };
        let links = self.global_links();
        let armed = (s.trigger.is_none()
            && self
                .shortcuts
                .stand
                .playback
                .as_ref()
                .is_some_and(|origin| origin.current(self)))
            || links.iter().any(|l| {
                l.enabled
                    && Some(l.chord) == s.trigger
                    && self.shortcuts.trigger_available(l.chord)
                    && match &l.action {
                        Destination::Macro {
                            revision, method, ..
                        } => s.combined.is_none() && *revision == s.revision && *method == s.method,
                        Destination::Combined(c) => Some(c) == s.combined.as_ref(),
                        #[cfg(target_os = "linux")]
                        Destination::Text(b) => s.revision == playback::text_revision(&b.body),
                        _ => false,
                    }
            });
        if !armed
            || self
                .shortcuts
                .queue
                .0
                .iter()
                .any(|(_, q)| !q.armed(links) || !self.shortcuts.trigger_available(q.key))
        {
            self.shortcuts.playing = Some(s);
            self.shortcuts.cancel_playback();
            return;
        }
        if let Some(r) = s.request() {
            self.perform_macro_control(r, &s);
            self.shortcuts.playing = Some(s);
            return;
        }
        let assignment = s
            .trigger
            .filter(|_| s.combined.is_none())
            .map(|key| (key, s.revision, s.method));
        let Some(progress) = self.shortcuts.worker_progress(assignment, s.tick()) else {
            return;
        };
        match progress {
            playback::Progress::Playing => {
                self.shortcuts.playing = Some(s);
                ctx.request_repaint_after(Duration::from_millis(100));
            }
            playback::Progress::Done => {
                self.shortcuts.stand.playback = None;
                self.shortcuts.devices = Default::default();
                // Starting a worker doesn't mean it delivered the step. An
                // interruption must leave the sequence on the unfinished part.
                if let Some((key, revision, _)) = assignment {
                    self.shortcuts
                        .sequences
                        .insert(key, (revision, s.next_command()));
                }
                if !self.shortcuts.queue.0.is_empty() {
                    let links = self.global_links().to_vec();
                    if let Some(r) = self.shortcuts.queue.pop(PressTime::now(), &links) {
                        self.start_item(r, Some(&s.target));
                    }
                }
            }
            playback::Progress::Interrupted => self.shortcuts.cancel_playback(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn key_binds_report_the_saved_method_and_actual_shortcut_state() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = App::workspace(&Context::default());
        app.test_desktop(&dir);
        app.library.macros = vec![Sequence {
            name: "Side".into(),
            steps: vec![Step::Down(4), Step::Up(4)],
        }];
        let revision = app.revisions()["Side"];
        let make = |usage, enabled, method| Link {
            chord: Chord { usage, mods: 0 },
            enabled,
            action: Destination::Macro {
                name: "Side".into(),
                revision,
                method,
            },
        };
        let first = make(104, false, Playback::Multiple(3));
        let other = make(105, true, Playback::Queue);
        assert!(app.save_global_links(vec![first.clone(), other.clone()]));
        app.shortcuts
            .registry
            .errors
            .insert(other.chord, "Busy".into());
        let list = |app: &App| app.macro_shortcut_labels("Side").collect::<Vec<_>>();
        let labels = list(&app);
        assert_eq!(labels.len(), 2);
        assert_eq!(labels[0].0, first.chord.binding());
        assert_eq!(labels[0].1, "Disabled · F13 · Play 3×");
        assert_eq!(labels[1].0, other.chord.binding());
        assert_eq!(labels[1].1, "Unregistered · F14 · Queue");
        assert_eq!(app.macro_shortcut_labels("Unknown").count(), 0);
        app.library.macros[0].steps = vec![Step::Down(5), Step::Up(5)];
        app.macro_library_changed();
        assert_eq!(list(&app)[1].1, "Review · F14 · Queue");
    }

    #[test]
    fn an_enabled_link_alone_cannot_keep_a_lost_trigger_active() {
        let key = Chord {
            usage: 104,
            mods: 0,
        };
        let request = Request {
            key,
            devices: Default::default(),
            name: "tap".into(),
            revision: [1; 32],
            method: Playback::Queue,
        };
        let links = [Link {
            enabled: true,
            chord: key,
            action: Destination::Macro {
                name: request.name.clone(),
                revision: request.revision,
                method: request.method,
            },
        }];
        let mut state = State::default();
        assert!(request.armed(&links));
        assert!(!state.trigger_available(key));
        state.registry.errors.insert(key, "Listener stopped".into());
        assert!(!state.trigger_available(key));
    }

    #[test]
    fn suppressing_the_stop_key_also_stops_the_running_macro() {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        let key = Chord {
            usage: 104,
            mods: 0,
        };
        // Desktop actions are blocked while this editor is open, even
        // when there is no foreground change (e.g. a Wayland session).
        app.desk.assignment = true;
        for method in [Playback::Toggle, Playback::Queue] {
            app.shortcuts.report_attempt(Report {
                key,
                revision: [1; 32],
                method,
                kind: ResultKind::Active,
            });
            if method == Playback::Queue {
                assert!(app.shortcuts.queue.push(
                    PressTime::now(),
                    Request {
                        key,
                        devices: Default::default(),
                        name: "tap".into(),
                        revision: [1; 32],
                        method
                    }
                ));
            }
            app.poll_shortcuts(&ctx);
            assert_eq!(
                app.shortcuts.last_macro.as_ref().unwrap().kind,
                ResultKind::Stopped
            );
            assert!(app.shortcuts.queue.0.is_empty());
        }
    }

    #[test]
    fn assigning_the_same_chord_to_an_identical_copy_needs_a_fresh_press() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = App::workspace(&Context::default());
        app.test_desktop(&dir);
        let key = Chord {
            usage: 104,
            mods: 0,
        };
        let link = |name: &str| Link {
            chord: key,
            enabled: true,
            action: Destination::Macro {
                name: name.into(),
                revision: [1; 32],
                method: Playback::Once,
            },
        };
        assert!(app.save_global_links(vec![link("tap")]));
        app.shortcuts.report_attempt(Report {
            key,
            revision: [1; 32],
            method: Playback::Once,
            kind: ResultKind::Finished,
        });
        assert!(app.save_global_links(vec![link("tap")]));
        assert!(app.shortcuts.last_macro.is_some());
        let mut other = link("other");
        other.chord.usage += 1;
        assert!(app.save_global_links(vec![link("tap"), other]));
        assert!(app.shortcuts.last_macro.is_some());
        // Revisions hash the expanded timeline, so two named copies
        // may have identical revisions without sharing an attempt.
        assert!(app.save_global_links(vec![link("copy")]));
        assert!(app.shortcuts.last_macro.is_none());
        assert_eq!(app.shortcuts.macro_attempt, 1);
    }

    #[test]
    fn full_macro_queue_also_discards_pending_desktop_actions() {
        let mut app = App::workspace(&Context::default());
        let key = Chord {
            usage: 104,
            mods: 0,
        };
        let trigger = Request {
            key,
            devices: Default::default(),
            name: "test".into(),
            revision: [1; 32],
            method: Playback::Queue,
        };
        for _ in 0..31 {
            assert!(app.shortcuts.enqueue(trigger.clone()));
        }
        app.shortcuts.waiting.push_back(Waiting {
            at: PressTime::now(),
            #[cfg(any(windows, target_os = "linux"))]
            media_owner: None,
            link: Link {
                chord: key,
                enabled: true,
                action: Destination::Cycle {
                    model: 0xcc,
                    backward: false,
                },
            },
            targets: Targets::capture(&app),
        });
        assert!(!app.shortcuts.enqueue(trigger));
        assert!(app.shortcuts.waiting.is_empty());
        assert!(app.shortcuts.queue.0.is_empty());
    }

    #[test]
    fn order_repeated_taps_and_cancel_on_edit_or_expiry() {
        let mut q = Queue::default();
        let now = PressTime::now();
        let links = [104, 105].map(|usage| Link {
            chord: Chord { usage, mods: 0 },
            enabled: true,
            action: Destination::Macro {
                name: usage.to_string(),
                revision: [usage; 32],
                method: Playback::Queue,
            },
        });
        let entry = |usage: u8| Request {
            key: Chord { usage, mods: 0 },
            devices: Default::default(),
            name: usage.to_string(),
            revision: [usage; 32],
            method: Playback::Queue,
        };
        for i in [105, 105, 104, 105] {
            assert!(q.push(now, entry(i)));
        }
        for i in [105, 105] {
            assert_eq!(q.pop(now, &links).unwrap().key.usage, i);
        }
        let mut stale = links.clone();
        stale[0].enabled = false;
        assert!(q.pop(now, &stale).is_none() && q.0.is_empty());
        for _ in 0..31 {
            assert!(q.push(now, entry(105)));
        }
        assert!(!q.push(now, entry(105)));
        assert!(
            q.pop((now.instant() + Duration::from_secs(120)).into(), &links)
                .is_none()
                && q.0.is_empty()
        );
    }
    #[test]
    fn each_queued_switch_keeps_the_connection_from_its_own_press() {
        use crate::{bindings::switch::Action, catalog::units::Unit, studio::Output};
        let mut app = App::workspace(&Context::default());
        let key = Chord {
            usage: 104,
            mods: 0,
        };
        let name = String::from("Next");
        let revision = [1; 32];
        let method = Playback::Queue;
        let model = 0x00a7;
        let output = Output::Product(model);
        let next = Action::Navigate {
            model,
            backward: false,
            wrap: true,
        };
        app.library.macros.push(Sequence {
            name: name.clone(),
            steps: vec![Step::Switch(Box::new(next))],
        });
        let links = [Link {
            enabled: true,
            chord: key,
            action: Destination::Macro {
                name: name.clone(),
                revision,
                method,
            },
        }];
        app.hardware.connected.push(model);
        let mut queue = Queue::default();
        for arrival in [1, 2] {
            app.hardware
                .arrivals
                .insert(model, Unit::new(model, b"mouse", arrival));
            app.refresh_shortcut_inputs();
            let now = Instant::now() + Duration::from_millis(1);
            assert!(queue.push(
                now.into(),
                Request {
                    key,
                    name: name.clone(),
                    revision,
                    method,
                    devices: app.macro_devices(&name, now)
                }
            ));
        }
        let now = Instant::now() + Duration::from_millis(1);
        let first = queue.pop(now.into(), &links).unwrap();
        let second = queue.pop(now.into(), &links).unwrap();
        assert!(!first.devices.accepts(&app, output));
        assert!(second.devices.accepts(&app, output));
        // A simultaneous second connection of this model is ambiguous, even
        // if the active editor happens to be showing the original PID.
        app.hardware.connected.push(0x00a8);
        app.hardware
            .arrivals
            .insert(0x00a8, Unit::new(0x00a8, b"receiver", 1));
        assert!(!second.devices.accepts(&app, output));
        let ambiguous = app.macro_devices(&name, now);
        app.hardware.connected.pop();
        assert!(!ambiguous.accepts(&app, output));
        app.hardware.arrivals.clear();
        assert!(!app.macro_devices(&name, now).accepts(&app, output));
    }

    #[test]
    fn an_interrupted_press_discards_appended_requests_without_advancing() {
        let key = Chord {
            usage: 104,
            mods: 0,
        };
        let mut state = State::default();
        state.sequences.insert(key, ([1; 32], 3));
        state.report_attempt(Report {
            key,
            revision: [1; 32],
            method: Playback::Once,
            kind: ResultKind::Active,
        });
        for usage in [105, 106] {
            assert!(state.queue.push(
                PressTime::now(),
                Request {
                    key: Chord { usage, mods: 0 },
                    devices: Default::default(),
                    name: "next".into(),
                    revision: [usage; 32],
                    method: Playback::Queue,
                }
            ));
        }
        state.cancel_playback();
        assert!(state.queue.0.is_empty());
        assert_eq!(state.sequences[&key], ([1; 32], 3));
        assert_eq!(state.macro_attempt, 1);
        assert_eq!(state.last_macro.unwrap().kind, ResultKind::Stopped);
    }

    #[test]
    fn worker_failure_keeps_the_first_error_and_discards_overlapping_requests() {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        let key = Chord {
            usage: 104,
            mods: 0,
        };
        let other = Chord {
            usage: 105,
            mods: 0,
        };
        let revision = [1; 32];
        app.shortcuts.sequences.insert(key, (revision, 2));
        app.shortcuts.report_attempt(Report {
            key,
            revision,
            method: Playback::Once,
            kind: ResultKind::Active,
        });
        assert!(app.shortcuts.queue.push(
            PressTime::now(),
            Request {
                key: other,
                devices: Default::default(),
                name: "queued".into(),
                revision: [2; 32],
                method: Playback::Queue,
            }
        ));
        app.shortcuts.waiting.push_back(Waiting {
            at: PressTime::now(),
            #[cfg(any(windows, target_os = "linux"))]
            media_owner: None,
            link: Link {
                chord: Chord {
                    usage: 106,
                    mods: 0,
                },
                enabled: true,
                action: Destination::Cycle {
                    model: 0xcc,
                    backward: false,
                },
            },
            targets: Targets::capture(&app),
        });
        app.shortcuts.levels.running = true;
        let failed = Err(anyhow::anyhow!("Macro release failed"));
        assert!(
            app.shortcuts
                .worker_progress(Some((key, revision, Playback::Once)), failed)
                .is_none()
        );
        // A second failure from a separate button has no macro assignment.
        assert!(
            app.shortcuts
                .worker_progress(None, Err(anyhow::anyhow!("Button release failed")))
                .is_none()
        );
        app.poll_shortcuts(&ctx);
        assert_eq!(app.desk.message.as_deref(), Some("Macro release failed"));
        assert_eq!(
            app.shortcuts.last_macro.as_ref().unwrap().kind,
            ResultKind::Failed
        );
        assert_eq!(app.shortcuts.macro_attempt, 1);
        assert_eq!(app.shortcuts.sequences[&key], (revision, 2));
        assert!(app.shortcuts.queue.0.is_empty() && app.shortcuts.waiting.is_empty());
        assert!(app.shortcuts.levels.running);
        assert!(!app.halt_on_failure());
        // Only a later attempt can replace the failed report.
        app.shortcuts.stop_for_press(other, [2; 32], Playback::Once);
        assert_eq!(app.shortcuts.macro_attempt, 2);
        assert_eq!(app.shortcuts.last_macro.as_ref().unwrap().key, other);
    }

    #[test]
    fn a_button_release_failure_stops_an_active_queue_before_its_next_step() {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        let key = Chord {
            usage: 104,
            mods: 0,
        };
        app.shortcuts.report_attempt(Report {
            key,
            revision: [1; 32],
            method: Playback::Queue,
            kind: ResultKind::Active,
        });
        assert!(app.shortcuts.queue.push(
            PressTime::now(),
            Request {
                key,
                devices: Default::default(),
                name: "next".into(),
                revision: [1; 32],
                method: Playback::Queue,
            }
        ));
        assert!(
            app.shortcuts
                .worker_progress(None, Err(anyhow::anyhow!("Button release failed")))
                .is_none()
        );
        app.poll_shortcuts(&ctx);
        assert_eq!(app.desk.message.as_deref(), Some("Button release failed"));
        assert_eq!(
            app.shortcuts.last_macro.as_ref().unwrap().kind,
            ResultKind::Stopped
        );
        assert!(app.shortcuts.queue.0.is_empty() && app.shortcuts.sequences.is_empty());
    }

    #[test]
    fn a_second_press_cannot_hide_a_stop_or_release_failure() {
        let a = Chord {
            usage: 104,
            mods: 0,
        };
        let b = Chord {
            usage: 105,
            mods: 0,
        };
        let mut state = State::default();
        let active = || Report {
            key: a,
            revision: [1; 32],
            method: Playback::Toggle,
            kind: ResultKind::Active,
        };
        state.report_attempt(active());
        state.stop_for_press(a, [1; 32], Playback::Toggle);
        assert_eq!(state.macro_attempt, 1);
        assert_eq!(state.last_macro.as_ref().unwrap().kind, ResultKind::Stopped);
        state.report_attempt(active());
        state.stop_for_press(b, [2; 32], Playback::Once);
        assert_eq!(state.macro_attempt, 3);
        assert_eq!(state.last_macro.as_ref().unwrap().key, b);
        assert_eq!(state.last_macro.as_ref().unwrap().kind, ResultKind::Stopped);
        state.last_macro = Some(Report {
            kind: ResultKind::Failed,
            ..active()
        });
        state.stop_error = Some("Failed release".into());
        state.stop_for_press(b, [2; 32], Playback::Queue);
        assert_eq!(state.macro_attempt, 3);
        assert_eq!(state.last_macro.unwrap().kind, ResultKind::Failed);
    }

    #[test]
    fn shortcut_feedback_is_local_to_the_active_assignment_and_clears_on_edit() {
        let key = Chord {
            usage: 104,
            mods: 0,
        };
        let mut link = Link {
            chord: key,
            enabled: true,
            action: Destination::Macro {
                name: "example".into(),
                revision: [1; 32],
                method: Playback::Once,
            },
        };
        let mut state = State::default();
        for attempt in 1..=2 {
            state.report_attempt(Report {
                key,
                method: Playback::Once,
                revision: [1; 32],
                kind: ResultKind::Active,
            });
            state.cancel_playback();
            assert_eq!(state.macro_attempt, attempt);
        }
        let report = state.last_macro.unwrap();
        assert_eq!(report.kind, ResultKind::Stopped);
        assert!(report.message(&link).is_some());
        link.enabled = false;
        assert!(report.message(&link).is_none());
        link.enabled = true;
        link.chord.usage += 1;
        assert!(report.message(&link).is_none());
        link.chord = key;
        if let Destination::Macro { revision, .. } = &mut link.action {
            *revision = [2; 32];
        }
        assert!(report.message(&link).is_none());
    }

    #[test]
    fn previous_saved_desktop_links_still_play_once() {
        let mut old = serde_json::json!({"Macro":{"name":"sample","revision":vec![1;32]}});
        let d = serde_json::from_value::<Destination>(old.take()).unwrap();
        assert!(matches!(
            d,
            Destination::Macro {
                method: Playback::Once,
                ..
            }
        ));
    }
}
