//! Each multi-profile HID device keeps its verified connection. Reading
//! another product must not transfer an authorization or end a polling rule.
//! Other backends (for example cameras) keep their single editor lifetime.
use super::*;
use crate::catalog::listening::{Field as Audio, Guarded as Latency};
use crate::catalog::system::{self, banks::Supply, follow};
use crate::catalog::{PRODUCTS, Session as Editor, onboard, polling::Guarded};
use crate::catalog::{turn, units::Unit};
use actuation::priority::{GamingGate, GateRequest, GateStatus};
#[cfg(test)]
mod power_tests;

impl Session {
    pub(super) fn dispatch_with_power(
        &mut self,
        job: Job,
        send: &impl Fn(Reply),
        current: impl Fn(ShortcutPress) -> bool + 'static,
    ) -> Dispatch {
        if let Job::GlobalBrightness(request, press) = job {
            // The dial can target independent devices. Finish an output's
            // readback or recovery before consulting power for the next one.
            let mut write = Some(WriteEvidence::NotSent);
            let report = self
                .managed_lighting(|s| {
                    write = None;
                    s.global_brightness_if(request, move || current(press))
                })
                .unwrap_or_else(|| crate::brightness::Report {
                    errors: vec![scenes::MANAGEMENT_DISABLED.into()],
                    ..Default::default()
                });
            return (Ok(Reply::GlobalBrightness(report)), None, write);
        }
        let (pid, press, hold) = match &job {
            Job::Backlight(r, press) => (r.pid, *press, None),
            Job::SelectMap(pid, _, action, key, press) => (
                *pid,
                *press,
                matches!(action, crate::bindings::keymaps::Action::Hold(_)).then(|| key.clone()),
            ),
            _ => return self.dispatch_editor(job, send),
        };
        crate::link::with_shortcut_write(
            pid,
            move || {
                if let Some(key) = hold {
                    anyhow::ensure!(key.pressed()?, keymaps::Released);
                }
                anyhow::ensure!(current(press), "The request expired. Confirm again.");
                Ok(())
            },
            || self.dispatch_editor(job, send),
        )
    }

    pub(super) fn dispatch_editor(&mut self, job: Job, send: &impl Fn(Reply)) -> Dispatch {
        // The post-write panel opens a fresh connection. If it observes
        // a different slot, the next physical-switch poll already sees
        // that slot as current and cannot notify the editor of the change.
        let panel = match &job {
            Job::Change(c) | Job::ManualRate(c, _) => Some(c.pid),
            Job::QuickLighting(p) => Some(p.pid),
            _ => None,
        };
        let before = panel
            .and_then(|pid| self.extra.get(pid).observed_panel())
            .filter(|(pid, _, _)| Some(*pid) == panel);
        // An opt-out can arrive during preflight GETs, long before the
        // next worker message. Keep the same permission through each SET.
        // Mixed reconnect requests scope it to individual fields instead.
        let (mut result, status, write) = if job.writes_lighting() {
            let blocked = self.lighting_revoked.clone();
            if self.lighting_disabled || blocked.load(Ordering::Acquire) {
                return (
                    Ok(aborted(job, scenes::MANAGEMENT_DISABLED.into())),
                    None,
                    Some(WriteEvidence::NotSent),
                );
            }
            let pid = job.lighting_pid(self.link.as_ref().map(|l| l.pid));
            scenes::with_management(&blocked, || match pid {
                Some(pid) => {
                    scenes::with_device_target(pid, || self.dispatch_with_updates(job, send))
                }
                None => self.dispatch_with_updates(job, send),
            })
        } else {
            self.dispatch_with_updates(job, send)
        };
        if let Some((pid, reviewed, prior)) = before
            && let Some((current, slot, key)) = self.extra.get(pid).observed_panel()
            && current == pid
            && (reviewed != slot || matches!((&prior, &key), (Some(a), Some(b)) if a != b))
        {
            self.extra.get(pid).invalidate_controls();
            // Some panels report the bank identity themselves. For the
            // others the queued inspection will read it, if available.
            self.extra.switched(pid, slot, key, send);
            match &mut result {
                Ok(
                    Reply::Controls(_, rows)
                    | Reply::QuickLighting(_, _, rows)
                    | Reply::UnverifiedLighting(_, _, rows),
                ) if rows.is_ok() => {
                    *rows = Err("The active profile changed. Read controls again.".into());
                }
                Ok(Reply::RefreshedAfterError(_, rows, _)) => rows.clear(),
                _ => {}
            }
        }
        (result, status, write)
    }

    pub(super) fn replace_turns(
        &mut self,
        mut rules: Vec<(Unit, turn::Rule)>,
        send: &impl Fn(Reply),
    ) {
        // A batch can span several devices. Discard stale entries without
        // losing another mouse's updated rules or preventing a stop.
        rules.retain(|(unit, rule)| self.arrival(rule.target.pid) == Some(*unit));
        self.extra.replace_turns(rules, send);
    }
}

// Applying a change consumes the editor's snapshot, even on a stale
// preset or lost ACK. Re-read the controls once in the same arrival
// scope. The new rows rearm the editor, never confirm the failed edit.
pub(super) fn change_reply(
    pid: u16,
    control: crate::catalog::Control,
    edit: Result<()>,
    read: impl FnOnce(u16) -> Result<crate::catalog::Readings>,
) -> Reply {
    use crate::catalog::Control;
    if let Err(e) = edit {
        if (control.keyboard_backlight(pid)
            || e.is::<crate::catalog::quick_lighting::StaleLighting>()
            || matches!(
            control,
            Control::PlaybackEq
                | Control::MicEq
                | Control::BluetoothEq(_)
                | Control::Haptics
                | Control::HapticProfile
                | Control::HapticGain
        ))
            // Reading a legacy receiver can switch it to remote mode. After
            // a failed restore, wait for an explicit read from the user.
            && !e.chain().any(|s| s.to_string() == crate::catalog::sound::RESTORE_FAILED)
            && let Ok(rows) = read(pid)
        {
            let error = e.context(format!("Unconfirmed {} edit", control.label()));
            return Reply::RefreshedAfterError(pid, rows, format!("{error:#}"));
        }
        let error = e.context("Change could not be verified. Read the device again");
        return Reply::Controls(pid, Err(format!("{error:#}")));
    }
    Reply::Controls(pid, read(pid).map_err(|e| format!("{e:#}")))
}

#[derive(Default)]
pub(super) struct Devices {
    other: Editor,
    pub screens: BTreeMap<u16, system::screen::Service>,
    linked: BTreeMap<u16, Editor>,
    pub(super) local: BTreeMap<u16, side_buttons::Applied>,
    policies: BTreeMap<(u16, u8), Guarded>,
    turns: Vec<(Unit, turn::Switch)>,
    latency: BTreeMap<u16, Latency>,
    gaming: BTreeMap<u16, crate::catalog::gaming::Rule>,
    hybrid_deferred: BTreeMap<u16, crate::catalog::units::Unit>,
    snap_tap: BTreeMap<u16, GamingGate>,
    snap_tap_power: Option<(Instant, bool)>,
    power: BTreeMap<u16, follow::Rule>,
    cooling: BTreeMap<u16, system::cooling::session::Rule>,
    fans: BTreeMap<u16, crate::catalog::vent::session::Rule>,
    game: bool,
    gaming_game: bool,
    presets: crate::catalog::game_audio::Bank,
}

// Stop one device or drain all devices in key order. Take ownership before
// restoring settings so a failed restore cannot leave a stale active rule.
fn take_rule<T>(rules: &mut BTreeMap<u16, T>, only: Option<u16>) -> Option<(u16, T)> {
    match only {
        Some(pid) => rules.remove_entry(&pid),
        None => rules.pop_first(),
    }
}

#[derive(Debug, PartialEq, Eq)]
enum AutomaticGate {
    Ready,
    Wait(Unit),
    Stale,
}

fn automatic_gate(
    previous: Option<Unit>,
    arrival: Option<Unit>,
    protected: Option<Unit>,
) -> AutomaticGate {
    if let Some(previous) = previous
        && arrival != Some(previous)
    {
        return if arrival.is_none() && protected == Some(previous) {
            AutomaticGate::Wait(previous)
        } else {
            AutomaticGate::Stale
        };
    }
    protected.map_or(AutomaticGate::Ready, AutomaticGate::Wait)
}

#[test]
fn sleeping_and_resumed_workers_reject_old_snap_tap_requests() {
    let mut devices = Devices::default();
    let send = |_| panic!("No gate is active");
    let before = Instant::now();
    assert!(devices.allows_snap_tap(before));
    devices.pause_snap_tap(true, &send);
    let during = Instant::now();
    assert!(!devices.allows_snap_tap(before));
    assert!(!devices.allows_snap_tap(during));
    assert!(!devices.allows_snap_tap(during + Duration::from_secs(1)));
    devices.pause_snap_tap(false, &send);
    assert!(!devices.allows_snap_tap(before));
    assert!(!devices.allows_snap_tap(during));
    assert!(devices.allows_snap_tap(Instant::now() + Duration::from_secs(1)));
    // Sleep and resume may coalesce into a single wake.
    let before = Instant::now();
    devices.pause_snap_tap(false, &send);
    assert!(!devices.allows_snap_tap(before));
}

#[test]
fn linked_bluetooth_profiles_have_separate_editors_until_disconnect() {
    let mut devices = Devices::default();
    let profiles: Vec<_> = PRODUCTS
        .keys()
        .copied()
        .filter(|&pid| onboard::bluetooth(pid))
        .collect();
    assert!(profiles.contains(&0x00e9));
    for &pid in &profiles {
        devices.get(pid);
        // A foreground switch may inspect and clear this editor even when
        // the user is still adjusting a different device in the window.
        assert!(devices.linked.contains_key(&pid), "{pid:04X}");
    }
    assert_eq!(devices.linked.len(), profiles.len());
    devices.forget_removed(&[0x00e9]);
    assert_eq!(devices.linked.len(), 1);
    assert!(devices.linked.contains_key(&0x00e9));
    devices.forget_removed(&[]);
    assert!(devices.linked.is_empty());
}

#[test]
fn failed_audio_edit_recovers_fresh_controls_without_confirming_the_change() {
    use crate::catalog::{Control, Value};
    let pid = 0x568;
    let read = |p| {
        assert_eq!(p, pid);
        Ok(vec![
            (
                Control::PlaybackEq,
                Ok(Value::BandEq(crate::catalog::bands::Bank {
                    index: 8,
                    enabled: Some(true),
                    gains: Some([2; 10]),
                })),
            ),
            (
                Control::HapticGain,
                Err("Unexpected haptic response".into()),
            ),
        ])
    };
    for control in [
        Control::PlaybackEq,
        Control::MicEq,
        Control::Haptics,
        Control::HapticProfile,
        Control::HapticGain,
    ] {
        let error = || Err(anyhow::anyhow!("Original error"));
        let Reply::RefreshedAfterError(id, rows, message) =
            change_reply(pid, control, error(), read)
        else {
            panic!("expected a recovery read");
        };
        assert_eq!(id, pid);
        assert_eq!(rows, read(pid).unwrap());
        assert_eq!(
            message,
            format!("Unconfirmed {} edit: Original error", control.label())
        );
        assert!(matches!(
            change_reply(pid, control, error(), |_| anyhow::bail!("Gone")),
            Reply::Controls(_, Err(message)) if message.contains("Original error")
        ));
        assert!(matches!(
            change_reply(pid, control, Ok(()), read),
            Reply::Controls(_, Ok(rows)) if rows == read(pid).unwrap()
        ));
    }
    assert!(matches!(
        change_reply(
            0x555,
            Control::PlaybackEq,
            Err(anyhow::anyhow!("No ACK").context(crate::catalog::sound::RESTORE_FAILED)),
            |_| panic!("uncertain receiver mode")
        ),
        Reply::Controls(_, Err(message)) if message.contains(crate::catalog::sound::RESTORE_FAILED)
    ));
    assert!(matches!(
        change_reply(
            pid,
            Control::SilenceTimeout,
            Err(anyhow::anyhow!("Stale")),
            |_| panic!("unrelated edit")
        ),
        Reply::Controls(_, Err(_))
    ));
}

#[test]
fn refresh_a_keyboard_after_a_failed_profile_level_check_without_confirming_the_write() {
    use crate::catalog::{Control, Value};
    let control = Control::Brightness {
        tx: 0x1f,
        extended: true,
        zone: 5,
    };
    let reply = change_reply(
        0x0228,
        control,
        Err(anyhow::anyhow!("USB timeout")),
        |pid| {
            assert_eq!(pid, 0x0228);
            Ok(vec![(control, Ok(Value::Brightness(0)))])
        },
    );
    assert!(
        matches!(reply, Reply::RefreshedAfterError(0x0228, rows, reason)
        if rows.len() == 1 && reason.contains("USB timeout"))
    );
    assert!(!control.keyboard_backlight(0x00a7));
}

#[test]
fn background_button_rules_cannot_follow_another_mouse_or_receiver() {
    use crate::product::{Assignment, Profiles};
    fn rule(pid: u16) -> turn::Rule {
        let mut set = Profiles::default();
        set.entries.get_mut(&set.selected).unwrap()[0].insert(
            "Button4".into(),
            Assignment {
                binding: Binding::new(ActionKind::Perfect180),
                name: None,
            },
        );
        turn::Game::save(
            &mut set,
            "Button4",
            false,
            Some(turn::Game {
                approved_for: Some(pid),
                ..Default::default()
            }),
        );
        turn::Rule::saved(pid, &set).pop().unwrap()
    }
    let direct = Unit::new(0xeb, b"direct", 1);
    let radio = Unit::new(DOCK, b"receiver", 1);
    let rules = vec![(direct, rule(0xeb)), (radio, rule(0xea))];
    let mut state = Session::default();
    state.arrivals.extend([(0xeb, direct), (DOCK, radio)]);
    state.radios.insert(0xea, DOCK);
    state.replace_turns(rules.clone(), &|_| unreachable!());
    assert_eq!(state.extra.turns.len(), 2);
    state.arrivals.insert(0xeb, Unit::new(0xeb, b"direct", 2));
    state.replace_turns(rules.clone(), &|_| unreachable!());
    assert_eq!(state.extra.turns.len(), 1);
    assert_eq!(state.extra.turns[0].0, radio);
    state.radios.clear();
    state.replace_turns(rules, &|_| unreachable!());
    assert!(!state.extra.turns_pending());
}

impl Devices {
    pub(super) fn forget_power_lighting(&mut self) {
        self.power.clear();
    }
    pub(super) fn retain_power_lighting(&mut self, ids: &[u16]) {
        self.power.retain(|pid, _| ids.contains(pid));
    }
    pub fn get(&mut self, pid: u16) -> &mut Editor {
        self.editor_and_profiles(pid).0
    }

    pub(super) fn editor_and_profiles(
        &mut self,
        pid: u16,
    ) -> (&mut Editor, &mut BTreeMap<u16, side_buttons::Applied>) {
        let editor = if pid == crate::catalog::hanbo::PID
            || system::dual_power(pid)
            || Audio::Latency.supported(pid)
            || PRODUCTS
                .get(&pid)
                .and_then(crate::catalog::gaming::control)
                .is_some()
            || crate::catalog::turn::capable(pid)
            || onboard::bluetooth(pid)
            || onboard::spec(pid).is_some_and(|s| s.slots > 1)
            || PRODUCTS.get(&pid).is_some_and(|p| p.switching())
        {
            self.linked.entry(pid).or_default()
        } else {
            &mut self.other
        };
        (editor, &mut self.local)
    }
    #[cfg(any(windows, target_os = "macos", test))]
    pub fn pause_snap_tap(&mut self, blocked: bool, send: &impl Fn(Reply)) {
        // Never perform a table write during a power transition. A dirty
        // table needs a fresh read and a gesture after resume.
        self.snap_tap_power = Some((Instant::now(), blocked));
        self.snap_tap.retain(|&pid, gate| {
            if matches!(gate.status(), GateStatus::Running | GateStatus::Stopping) {
                gate.pause();
                send(Reply::SnapTapGateStopped(pid));
            }
            gate.retain()
        });
    }

    fn allows_snap_tap(&self, requested: Instant) -> bool {
        self.snap_tap_power
            .is_none_or(|(changed, blocked)| !blocked && requested > changed)
    }

    pub fn actuation(
        &mut self,
        mut request: actuation::Request,
        unit: Option<crate::catalog::units::Unit>,
        radios: &crate::pairing::radio::Routes,
    ) -> Result<Box<actuation::Snapshot>> {
        use actuation::priority::Feature;
        let pid = request.pid;
        self.snap_tap.retain(|_, gate| gate.retain());
        if let Some(command) = request.gate.take() {
            anyhow::ensure!(
                self.allows_snap_tap(command.requested_at()),
                "Snap Tap session ended"
            );
            anyhow::ensure!(request.edit.is_none(), "Invalid Snap Tap request");
            let unit = unit.context("Reconnect the keyboard and read switches")?;
            anyhow::ensure!(
                pid == unit.pid && !radios.contains_key(&pid),
                "Snap Tap connection changed"
            );
            match command {
                GateRequest::Start(start) => {
                    anyhow::ensure!(
                        !self.snap_tap.contains_key(&pid),
                        "Snap Tap session already active"
                    );
                    let mut gate = start.open(pid, unit, radios)?;
                    let result = gate
                        .tick()
                        .and_then(|_| gate.view())
                        .map_err(|e| Self::snap_tap_error(&mut gate, e));
                    if gate.retain() {
                        self.snap_tap.insert(pid, gate);
                    }
                    return result.map(Box::new);
                }
                GateRequest::Restore(recovery) => {
                    let gate = self
                        .snap_tap
                        .get_mut(&pid)
                        .context("Snap Tap session ended")?;
                    gate.recover(recovery, unit)?;
                    self.snap_tap.remove(&pid);
                    return request.run(radios);
                }
            }
        }
        if let Some(gate) = self.snap_tap.get(&pid) {
            anyhow::ensure!(Some(gate.unit()) == unit, "Snap Tap connection changed");
            anyhow::ensure!(
                request
                    .edit
                    .as_ref()
                    .is_none_or(|(_, delta)| !delta.priority.contains_key(&Feature::Tap)),
                "Turn off the Gaming Mode condition before editing native Snap Tap"
            );
        }
        let mut snapshot = request.run(radios).inspect_err(|_| {
            if let Some(gate) = self.snap_tap.get_mut(&pid)
                && gate.status() == GateStatus::Running
            {
                // An unreadable table cannot keep running behind an
                // editor showing only the local profile.
                gate.pause();
            }
        })?;
        if let Some(gate) = self.snap_tap.get_mut(&pid)
            && gate.status() == GateStatus::Running
            && let Err(e) = gate.overlay(&mut snapshot)
        {
            // Never discard the only trusted before-image on a conflicting read.
            gate.pause();
            return Err(e);
        }
        Ok(snapshot)
    }
    fn snap_tap_error(gate: &mut GamingGate, error: anyhow::Error) -> anyhow::Error {
        match gate.finish() {
            Ok(()) => error,
            Err(restore) => error.context(format!(
                "Could not safely restore native Snap Tap: {restore:#}"
            )),
        }
    }
    fn snap_tap_stopped(&mut self, pid: u16, restore: bool, send: &impl Fn(Reply)) -> Result<()> {
        if let Some(gate) = self.snap_tap.get_mut(&pid)
            && matches!(gate.status(), GateStatus::Running | GateStatus::Stopping)
        {
            let result = if restore {
                gate.finish()
            } else {
                gate.pause();
                Ok(())
            };
            send(Reply::SnapTapGateStopped(pid));
            result?;
        }
        self.snap_tap.retain(|_, gate| gate.retain());
        Ok(())
    }
    pub fn tick_snap_tap(
        &mut self,
        arrivals: &BTreeMap<u16, crate::catalog::units::Unit>,
        radios: &crate::pairing::radio::Routes,
        send: &impl Fn(Reply),
    ) {
        self.snap_tap.retain(|&pid, gate| {
            if !gate.retain() {
                return false;
            }
            if radios.contains_key(&pid) || arrivals.get(&pid) != Some(&gate.unit()) {
                // Dropping the owner records any possible unconfirmed write.
                // Never open a replacement device for cleanup.
                send(Reply::SnapTapGateStopped(pid));
                send(Reply::Error("Snap Tap connection changed".into()));
                return false;
            }
            let result = match gate.status() {
                GateStatus::Running => match gate.tick() {
                    Ok(()) => return true,
                    Err(e) => Err(Self::snap_tap_error(gate, e)),
                },
                GateStatus::Stopping => gate.finish(),
                // Physical returns never arm, poll or automatically restore
                // a suspended table. Wait for the explicit recovery gesture.
                _ => return gate.retain(),
            };
            send(Reply::SnapTapGateStopped(pid));
            if let Err(e) = result {
                send(Reply::Error(format!(
                    "Native Snap Tap automation stopped. Read switches again. {e:#}"
                )));
            }
            gate.retain()
        });
    }
    pub fn game_presets(
        &mut self,
        request: crate::catalog::game_audio::Request,
        routes: &crate::pairing::radio::Routes,
    ) -> Vec<crate::catalog::game_audio::Report> {
        let list = self.presets.select(request, routes);
        for report in &list {
            report.refresh(self.get(report.pid));
        }
        list
    }
    pub fn restore_settings(
        &mut self,
        mut request: crate::catalog::restore::Request,
        master: crate::catalog::units::Unit,
        radios: &crate::pairing::radio::Routes,
        lighting: Option<&Arc<AtomicBool>>,
        activated: &mut Option<Status>,
    ) -> Result<usize> {
        use crate::catalog::{Change, Control};
        let pid = request.unit.pid;
        let lighting = lighting.filter(|_| !self.power.contains_key(&pid));
        let rules = request.rules.clone();
        let unit = request.unit;
        if rules.activate_polling {
            *activated = self.activate_profile_rate(unit, master, radios, &rules)?;
            return Ok(0);
        }
        // A switching rule owns both the temporary rate and any separately
        // confirmed desktop selector. Never restore the same fields twice.
        if rules.polling.is_some() {
            request.skip_polling();
        }
        let count = request.restore(master, radios, lighting, |control| {
            self.presets.requested(pid, control)
                || control == Control::SmartDimming
                    && !crate::catalog::smart_dimming::available(pid, radios.get(&pid).copied())
                || !control.rates_for(pid).is_empty() && self.policies.keys().any(|k| k.0 == pid)
                || matches!(control, Control::GameMode { .. } | Control::BladeGame)
                    && self.gaming.contains_key(&pid)
                || control == Control::Listening(Audio::Latency) && self.latency.contains_key(&pid)
                || matches!(control, Control::Dpi { .. } | Control::Stages { .. })
                    && self.local.contains_key(&pid)
        })?;
        let polling = rules.polling.filter(|_| {
            let slot = rules.slot.as_ref().map_or(0, |s| s.id);
            !self.policies.contains_key(&(pid, slot))
        });
        let game = rules.game.filter(|(c, _)| {
            !self.presets.requested(pid, *c)
                && !self.gaming.contains_key(&pid)
                && !self.latency.contains_key(&pid)
        });
        if polling.is_some() {
            *activated = self.activate_profile_rate(unit, master, radios, &rules)?;
        }
        if game.is_none() {
            return Ok(count);
        }
        // The temporary rule must own the editor that ticks it. Never
        // resume it from an old UI reading or an unrelated profile.
        let editor = self.get(pid);
        let rows = editor.read_via(pid, radios)?;
        if let Some(slot) = rules.slot.as_ref() {
            anyhow::ensure!(
                editor.observed_key().as_ref() == Some(slot),
                "Profile changed before resuming rules"
            );
        }
        if let Some((control, next)) = game {
            let previous = rows
                .iter()
                .find(|(c, _)| *c == control)
                .and_then(|(_, v)| v.as_ref().ok())
                .copied()
                .context("Read the current game setting before resuming")?;
            if previous != next {
                self.select_audio(
                    Change {
                        pid,
                        control,
                        previous,
                        next,
                    },
                    &mut None,
                )?;
            }
        }
        Ok(count)
    }
    fn activate_profile_rate(
        &mut self,
        unit: crate::catalog::units::Unit,
        master: crate::catalog::units::Unit,
        radios: &crate::pairing::radio::Routes,
        rules: &crate::catalog::restore::Rules,
    ) -> Result<Option<Status>> {
        let pid = unit.pid;
        anyhow::ensure!(
            master.endpoint(pid) == unit && radios.get(&pid).copied().unwrap_or(pid) == master.pid,
            "Device connection changed"
        );
        let key = (pid, rules.slot.as_ref().map_or(0, |s| s.id));
        let desired = rules.polling.or_else(|| {
            rules.desktop_polling.map(|hz| Rule {
                pid,
                desktop: hz,
                fullscreen: hz,
            })
        });
        if desired.is_none() && !self.policies.contains_key(&key) {
            return Ok(None);
        }
        // Capture the foreground before choosing a rate. No focus debounce
        // or intermediate desktop restore on an approved profile switch.
        let full = if rules.polling.is_some() {
            foreground::polling_active()
                .context("Full-screen detection unavailable")?
                .0
        } else {
            false
        };
        // Revalidate using a fresh editor. read_via clears its target first;
        // a transient open/read error must not destroy the running editor.
        let mut fresh = Editor::default();
        crate::catalog::units::Scope::Device(master).run(|| fresh.read_via(pid, radios))?;
        *self.get(pid) = fresh;
        let mut previous = self.policies.remove(&key);
        let policy =
            crate::catalog::units::Scope::Device(master).run(|| -> Result<Option<Guarded>> {
                let editor = self.get(pid);
                // Guarded verifies the full profile identity before any write.
                // A stop without a replacement must verify the same target.
                if desired.is_none() {
                    anyhow::ensure!(
                        editor.observed_key() == rules.slot,
                        "The active slot no longer matches this profile"
                    );
                }
                if let Some(rule) = desired {
                    let policy = Guarded::handover(
                        editor,
                        rule,
                        full,
                        rules.desktop_polling == Some(rule.desktop),
                        rules.slot.as_ref(),
                        &mut previous,
                    );
                    match policy {
                        Ok(policy) => Ok(rules.polling.map(|_| policy)),
                        Err(error) => {
                            // The engine returns an owner only after a
                            // verified failure before any possible SET.
                            if let Some(old) = previous {
                                self.policies.insert(key, old);
                            }
                            Err(error)
                        }
                    }
                } else {
                    // No approved incoming rate: safely retire the old rule
                    // without granting writes to an unconfirmed local draft.
                    if let Some(old) = previous {
                        old.verify_handover(editor)?;
                        old.finish(editor)?;
                    }
                    Ok(None)
                }
            })?;
        Ok(policy.map(|policy| {
            let status = policy.status();
            self.policies.insert(key, policy);
            status
        }))
    }

    /// These controls use Link for every SET. A rule selection can
    /// succeed with a GET alone, and stages check a fresh table before
    /// sending. Observe only the edit, never the following panel read.
    pub(super) fn observed_change(
        &mut self,
        change: crate::catalog::Change,
        write: &mut Option<WriteEvidence>,
    ) -> Result<()> {
        use crate::catalog::Control;
        use crate::link::EditWrite;
        let stored_eq = change.control == Control::PlaybackEq
            && crate::catalog::bands::order::supports(change.pid);
        if !stored_eq
            && !matches!(
                change.control,
                Control::GameMode { .. }
                    | Control::BladeGame
                    | Control::Listening(Audio::Latency)
                    | Control::SmartDimming
                    | Control::Stages { .. }
            )
        {
            return self.select_audio(change, write);
        }
        let (result, transfer) = crate::link::observe_edit(|| self.select_audio(change, write));
        match transfer {
            EditWrite::NotSent => *write = Some(WriteEvidence::NotSent),
            // An EQ rollback can acknowledge its own command after failure.
            EditWrite::Acknowledged if !stored_eq && result.is_err() && write.is_none() => {
                *write = Some(WriteEvidence::Sent);
            }
            _ => {}
        }
        result
    }

    fn select_audio(
        &mut self,
        change: crate::catalog::Change,
        write: &mut Option<crate::catalog::WriteEvidence>,
    ) -> Result<()> {
        if matches!(
            change.control,
            crate::catalog::Control::GameMode { .. } | crate::catalog::Control::BladeGame
        ) {
            let pid = change.pid;
            let game = if change.next == crate::catalog::Value::FullscreenOnly {
                // Do not replace an existing rule or write a guessed state
                // when the foreground query fails.
                foreground::gaming::automatic_active()
                    .context("Could not read fullscreen state. Try again.")?
            } else {
                self.gaming_game
            };
            let prior = self.gaming.remove(&pid);
            match crate::catalog::gaming::Rule::select(self.get(pid), prior, change, game) {
                Ok(rule) => {
                    self.hybrid_deferred.remove(&pid);
                    if let Some(rule) = rule {
                        self.gaming.insert(pid, rule);
                    }
                    return Ok(());
                }
                Err(error) => {
                    if let Some(rule) = prior
                        && rule.verify_current(self.get(pid)).is_ok()
                    {
                        self.gaming.insert(pid, rule);
                    } else {
                        self.hybrid_deferred.remove(&pid);
                    }
                    return Err(error);
                }
            }
        }
        if change.control != crate::catalog::Control::Listening(Audio::Latency) {
            self.get(change.pid).apply_observed(change, write)?;
            self.presets.manual(change.pid, change.control);
            return Ok(());
        }
        let pid = change.pid;
        let prior = self.latency.remove(&pid);
        let game = self.game;
        match Latency::select(self.get(pid), prior, change, game) {
            Ok(rule) => {
                if let Some(rule) = rule {
                    self.latency.insert(pid, rule);
                }
                Ok(())
            }
            Err(error) => {
                if let Some(rule) = prior
                    && rule.verify_current(self.get(pid)).is_ok()
                {
                    self.latency.insert(pid, rule);
                }
                Err(error)
            }
        }
    }
    pub fn overlay_audio(&mut self, pid: u16, rows: &mut crate::catalog::Readings) {
        if let Some(rule) = self.gaming.get(&pid).copied()
            && !rule.overlay(self.get(pid), rows)
        {
            self.gaming.remove(&pid);
        }
        if self.latency.get(&pid).is_some_and(|r| !r.overlay(rows)) {
            self.latency.remove(&pid);
        }
    }
    pub(super) fn hybrid_pending(&self) -> std::collections::BTreeSet<crate::catalog::units::Unit> {
        self.hybrid_deferred
            .iter()
            .filter(|entry| self.gaming.contains_key(entry.0))
            .map(|(_, unit)| *unit)
            .collect()
    }

    fn advance_gaming(
        &mut self,
        linked: bool,
        fullscreen: Option<bool>,
        scope: &impl Fn(u16) -> (Option<Unit>, Option<Unit>),
        send: &impl Fn(Reply),
    ) {
        for (pid, mut rule) in std::mem::take(&mut self.gaming) {
            let (arrival, protection) = scope(pid);
            let gate = automatic_gate(self.hybrid_deferred.get(&pid).copied(), arrival, protection);
            if gate == AutomaticGate::Stale {
                self.hybrid_deferred.remove(&pid);
                // The old rule's link/slot is no longer authorized. The
                // ordinary profile/editor refresh can create a new rule.
                continue;
            }
            let target = if rule.fullscreen() {
                fullscreen
            } else if linked || self.hybrid_deferred.contains_key(&pid) {
                Some(self.gaming_game)
            } else {
                None
            };
            let Some(target) = target else {
                self.gaming.insert(pid, rule);
                continue;
            };
            if !rule.needs_transition(target) {
                // A game/fullscreen state change may cancel a queued OFF.
                let was_deferred = self.hybrid_deferred.remove(&pid).is_some();
                if was_deferred || !linked || rule.fullscreen() || gate != AutomaticGate::Ready {
                    self.gaming.insert(pid, rule);
                    continue;
                }
                // Preserve the existing Native linked-game read validation.
            }
            if let AutomaticGate::Wait(unit) = gate {
                // The worker does not wait on the UI or restore another
                // owner's Guard. The visible owner sees this exact arrival.
                self.hybrid_deferred.insert(pid, unit);
                self.gaming.insert(pid, rule);
                continue;
            }
            self.hybrid_deferred.remove(&pid);
            match rule.transition(self.get(pid), target) {
                Ok(()) => {
                    self.gaming.insert(pid, rule);
                }
                Err(e) => {
                    let message = format!("Gaming Mode stopped. Read controls again. {e:#}");
                    send(Reply::Controls(pid, Err(message.clone())));
                    send(Reply::Error(message));
                }
            }
        }
        self.hybrid_deferred
            .retain(|pid, _| self.gaming.contains_key(pid));
    }

    pub(super) fn retry_hybrid_automatic(
        &mut self,
        scope: &impl Fn(u16) -> (Option<Unit>, Option<Unit>),
        send: &impl Fn(Reply),
    ) {
        if self.hybrid_deferred.is_empty() {
            return;
        }
        // A canceled rule or physical profile change cannot leave a stale
        // request. Recompute foreground state rather than storing old ON/OFF.
        let fullscreen = self
            .hybrid_deferred
            .keys()
            .any(|pid| self.gaming.get(pid).is_some_and(|rule| rule.fullscreen()))
            .then(foreground::gaming::automatic_active)
            .flatten();
        self.advance_gaming(false, fullscreen, scope, send);
    }

    pub fn gaming_games(
        &mut self,
        game: bool,
        scope: &impl Fn(u16) -> (Option<Unit>, Option<Unit>),
        send: &impl Fn(Reply),
    ) {
        if self.gaming_game != game {
            self.gaming_game = game;
            self.advance_gaming(true, None, scope, send);
        }
    }

    pub fn audio_games(&mut self, game: bool, send: &impl Fn(Reply)) {
        if self.game == game {
            return;
        }
        self.game = game;
        for (pid, mut rule) in std::mem::take(&mut self.latency) {
            match rule.transition(self.get(pid), game) {
                Ok(()) => {
                    self.latency.insert(pid, rule);
                }
                Err(e) => {
                    let reason = format!(
                        "Smart Switcher stopped. Refresh headset {pid:04X} to continue. {e:#}"
                    );
                    send(Reply::Controls(pid, Err(reason.clone())));
                    send(Reply::Error(reason));
                }
            }
        }
    }
    pub fn receiver_quality(&mut self, pid: u16) -> Option<u8> {
        self.linked
            .get_mut(&pid)
            .unwrap_or(&mut self.other)
            .receiver_quality(pid)
    }

    pub fn battery(
        &mut self,
        pid: u16,
        routes: &crate::pairing::radio::Routes,
    ) -> Result<crate::catalog::Battery> {
        self.linked
            .get_mut(&pid)
            .unwrap_or(&mut self.other)
            .battery(pid, routes)
    }
    pub fn forget_removed(&mut self, connected: &[u16]) {
        self.presets.retain(connected);
        self.local.retain(|pid, _| connected.contains(pid));
        self.linked.retain(|pid, _| connected.contains(pid));
        self.gaming.retain(|pid, _| connected.contains(pid));
        self.hybrid_deferred
            .retain(|pid, _| connected.contains(pid));
        self.snap_tap.retain(|pid, _| connected.contains(pid));
        self.latency.retain(|pid, _| connected.contains(pid));
        self.power.retain(|pid, _| connected.contains(pid));
        self.cooling.retain(|pid, _| connected.contains(pid));
        self.fans.retain(|pid, _| connected.contains(pid));
        self.policies.retain(|(pid, _), _| connected.contains(pid));
        self.turns
            .retain(|(_, s)| connected.contains(&s.rule.target.pid));
        self.screens.retain(|pid, service| {
            service.forget(connected);
            connected.contains(pid) || service.running().is_some()
        });
        self.other.forget_removed(connected);
    }
    fn status(&self, pid: u16) -> Vec<Status> {
        self.policies
            .range((pid, 0)..=(pid, 255))
            .map(|(_, p)| p.status())
            .collect()
    }
    pub fn reply(&self, pid: u16, message: String) -> Reply {
        Reply::Polling(pid, self.status(pid), message)
    }
    pub fn inspected(&mut self, pid: u16, explicit: bool, send: &impl Fn(Reply)) {
        let editor = if explicit || crate::catalog::display::supported(pid) {
            self.get(pid)
        } else if let Some(session) = self.linked.get_mut(&pid) {
            session
        } else {
            return;
        };
        if let Some(links) = editor.display_connections(pid) {
            send(Reply::DisplayConnections(links));
        }
        let observed = editor.observed();
        let key = if explicit && let Some((device, slot)) = observed {
            let key = editor.observed_control_key();
            send(Reply::CatalogSlot(device, slot, key.clone()));
            key
        } else {
            None
        };
        let bank = (pid, observed.map_or(0, |(_, slot)| slot));
        let (Some(policy), Some(session)) = (self.policies.get(&bank), self.linked.get(&pid))
        else {
            return;
        };
        let checked = if explicit {
            policy.check_inspection(session, key.as_ref())
        } else {
            policy.check_readings(session)
        };
        if let Err(error) = checked {
            self.policies.remove(&bank);
            // Publish the removal before Controls replaces the editor rows.
            // A polling error status would invalidate them and request a reread.
            send(self.reply(pid, String::new()));
            send(Reply::Error(format!("Smart Polling stopped. {error:#}")));
        }
    }
    pub fn start(&mut self, rule: Rule, slot: Option<&Slot>) -> Result<()> {
        let reviewed = (rule.pid, slot.map_or(0, |key| key.id));
        anyhow::ensure!(
            !self.policies.contains_key(&reviewed),
            "Stop switching on this profile first."
        );
        let policy = Guarded::start_reviewed(self.get(rule.pid), rule, slot)?;
        let key = (rule.pid, policy.status().slot);
        anyhow::ensure!(
            key == reviewed,
            "Active polling profile changed. Read controls again"
        );
        anyhow::ensure!(
            !self.policies.contains_key(&key),
            "Stop switching on this profile first."
        );
        self.policies.insert(key, policy);
        Ok(())
    }
    pub fn revise_rate(&mut self, expected: Status, rule: Rule, full: bool) -> Result<()> {
        let key = (expected.rule.pid, expected.slot);
        let policy = self
            .policies
            .get_mut(&key)
            .context("Smart Polling is no longer active")?;
        anyhow::ensure!(
            policy.status().rule == expected.rule,
            "Smart Polling settings changed"
        );
        let session = self.linked.get_mut(&key.0).context("Disconnected")?;
        if let Err(e) = policy.revise(session, rule, full) {
            // Do not restore or retry after an uncertain device write.
            self.policies.remove(&key);
            return Err(e.context("Smart Polling stopped. Check the current rate"));
        }
        Ok(())
    }
    pub fn stop(&mut self, pid: u16, slot: u8) -> Result<()> {
        if let Some(policy) = self.policies.remove(&(pid, slot)) {
            policy.finish(self.get(pid))?;
        }
        Ok(())
    }
    pub fn stop_all(
        &mut self,
        only: Option<u16>,
        lighting: &Arc<AtomicBool>,
        protected: &impl Fn(u16) -> Option<crate::catalog::units::Unit>,
        send: &impl Fn(Reply),
    ) -> Result<()> {
        let keys = self
            .policies
            .keys()
            .copied()
            .filter(|(pid, _)| only.is_none_or(|target| *pid == target))
            .collect::<Vec<_>>();
        let mut result = self.pause_turns(only);
        for report in self.presets.stop(only) {
            report.refresh(self.get(report.pid));
            if let Err(e) = report.result {
                result = Err(anyhow::anyhow!(e));
            }
        }
        let hanbo = crate::catalog::hanbo::PID;
        if only.is_none_or(|id| id == hanbo)
            && let Some(c) = self.linked.get_mut(&hanbo)
            && let Err(e) = c.cooler_tick(true)
        {
            result = Err(e);
        }
        for (pid, status) in self.screens.values_mut().filter_map(|s| s.stop(only)) {
            if let Err(message) = &status {
                result = Err(anyhow::anyhow!("{message}"));
            }
            send(Reply::ScreenStatus(pid, status.map(Box::new)));
        }
        while let Some((_, rule)) = take_rule(&mut self.fans, only) {
            if let Err(e) = rule.stop() {
                result = Err(e);
            }
        }
        while let Some((_, rule)) = take_rule(&mut self.cooling, only) {
            if let Err(e) = rule.stop() {
                result = Err(e);
            }
        }
        while let Some((pid, mut rule)) = take_rule(&mut self.power, only) {
            if let Err(e) = lighting_groups::temporary_device_lighting(pid, lighting, || {
                rule.restore(self.get(pid))
            }) {
                result = Err(e);
            }
        }
        let gates: Vec<_> = self
            .snap_tap
            .keys()
            .copied()
            .filter(|pid| only.is_none_or(|id| id == *pid))
            .collect();
        for pid in gates {
            if let Err(e) = self.snap_tap_stopped(pid, true, send) {
                result = Err(e.context("Could not restore native Snap Tap"));
            }
        }
        while let Some((pid, rule)) = take_rule(&mut self.gaming, only) {
            self.hybrid_deferred.remove(&pid);
            if protected(pid).is_some() {
                result = Err(anyhow::anyhow!(
                    "Advanced Shortcut Control restoration unconfirmed. Reconnect the device."
                ));
            } else if let Err(e) = rule.finish(self.get(pid)) {
                result = Err(e.context("Could not restore Gaming Mode"));
            }
        }
        while let Some((pid, rule)) = take_rule(&mut self.latency, only) {
            if let Err(e) = rule.finish(self.get(pid)) {
                result = Err(e.context("Could not restore headset latency"));
            }
        }
        for (pid, slot) in keys {
            let message = match self.stop(pid, slot) {
                Ok(()) => String::new(),
                Err(e) => {
                    let message = format!("Smart Polling stopped. Check the desktop rate. {e:#}");
                    result = Err(e);
                    message
                }
            };
            send(self.reply(pid, message));
        }
        result
    }
    // A deliberate selector change is an opportunity to restore the desktop
    // rate before leaving a slot. No writes are made to inactive profiles.
    pub fn prepare(&mut self, job: &Job, send: &impl Fn(Reply)) -> Result<()> {
        use crate::catalog::{Value, onboard::Request as R};
        if let Job::Change(c) = job
            && c.control == crate::catalog::Control::PerformanceMode
        {
            anyhow::ensure!(
                !self.cooling.contains_key(&c.pid),
                "Stop the current fan rule before changing the performance mode."
            );
        }
        if let Job::Change(c) = job
            && c.pid == crate::catalog::vent::PAD
            && matches!(c.next, Value::Vent(_))
        {
            self.pad_available()?;
        }
        // A local or onboard profile handover retires a native table
        // override before the old bank is left. A physical switch has
        // already left it: never try to restore into the incoming bank.
        let tap_change = match job {
            Job::Switch(t) if !t.mouse => Some((t.pid, !t.resume_only)),
            Job::Memory(R::Activate(inv, ..)) => Some((inv.pid, true)),
            Job::Memory(R::Store(plan)) => Some((plan.source.pid, true)),
            Job::SelectMap(pid, ..) => Some((*pid, true)),
            Job::CalibrateKeys(r) if !r.reads_only() => Some((r.pid, true)),
            _ => None,
        };
        if let Some((pid, restore)) = tap_change {
            self.snap_tap_stopped(pid, restore, send)?;
            // Allow navigation back to the old slot for recovery. A store,
            // calibration or map change could erase its identity or table.
            anyhow::ensure!(
                !self.snap_tap.contains_key(&pid)
                    || matches!(job, Job::Switch(_) | Job::Memory(R::Activate(..))),
                "Check the original Snap Tap table before changing this keyboard."
            );
        }
        let changed = match job {
            Job::Switch(t) if !t.mouse => Some(t.pid),
            Job::Memory(R::Activate(inv, ..)) => Some(inv.pid),
            Job::Memory(R::Store(plan)) => Some(plan.source.pid),
            Job::Button(t, Some(_), ..) => Some(t.pid),
            Job::StoreButton(review) => Some(review.target().pid),
            _ => None,
        };
        if let Some(pid) = changed {
            let paused = self.pause_turns(Some(pid));
            if let Job::Button(target, Some(_), ..) = job {
                // The button editor supersedes the previous game rule. Wait
                // for the UI's verified replacement, even on a failed write.
                self.turns.retain(|(_, s)| s.rule.target != *target);
            }
            paused?;
        }
        let pid = match job {
            Job::Switch(t) if !t.mouse => t.pid,
            Job::Memory(R::Activate(inv, ..)) => inv.pid,
            Job::Memory(R::Store(plan)) => {
                let pid = plan.source.pid;
                anyhow::ensure!(
                    !self.policies.contains_key(&(pid, plan.slot))
                        && !self.policies.contains_key(&(pid, 0)),
                    "Stop Smart Polling on the destination profile before saving it."
                );
                pid
            }
            Job::Change(c) if matches!(c.next, Value::Polling(_)) => {
                anyhow::bail!("Review the polling rate on the current profile first.")
            }
            Job::ManualRate(c, _) => {
                let slot = self.get(c.pid).observed().map_or(0, |(_, i)| i);
                anyhow::ensure!(
                    !self.policies.contains_key(&(c.pid, slot))
                        && !self.policies.contains_key(&(c.pid, 0)),
                    "The active polling rule changed. Edit the desktop rate from its Smart Polling card."
                );
                return Ok(());
            }
            _ => return Ok(()),
        };
        let slot = self.get(pid).observed().map_or(0, |(_, i)| i);
        // A physical change has already left the former slot. A manual
        // change can still restore its indicator while the old slot is
        // active. Never write to a different slot to finish an old rule.
        let destination = match job {
            Job::Switch(t) if !t.mouse => Some((t.target.id, t.resume_only)),
            Job::Memory(R::Activate(_, id)) => Some((*id, false)),
            _ => None,
        };
        if let Some((id, already_switched)) = destination
            && self.gaming.get(&pid).is_some_and(|r| !r.follows(id))
            && let Some(rule) = self.gaming.remove(&pid)
            && !already_switched
            && rule.follows(slot)
        {
            rule.finish(self.get(pid))?;
        }
        // Same-slot software profile handovers must not bounce through
        // the desktop rate. If a verified physical switch already occurred,
        // the previous slot is no longer safe to write at all.
        if destination.is_some_and(|(id, already_switched)| id == slot || already_switched) {
            return Ok(());
        }
        if let Some(policy) = self.policies.get_mut(&(pid, slot)) {
            let Some(session) = self.linked.get_mut(&pid) else {
                anyhow::bail!("Read the device again")
            };
            // Restoring the desktop rate can be the only state change if
            // the switch stays on this slot, fails, or saves another slot.
            match policy.step(session, Some(false)) {
                Ok(true) => send(self.reply(pid, String::new())),
                Ok(false) => {}
                Err(e) => {
                    self.policies.remove(&(pid, slot));
                    send(self.reply(pid, format!("Smart Polling stopped. {e:#}")));
                    return Err(e);
                }
            }
        }
        Ok(())
    }
    pub fn turns_pending(&self) -> bool {
        !self.turns.is_empty()
    }
    fn replace_turns(&mut self, rules: Vec<(Unit, turn::Rule)>, send: &impl Fn(Reply)) {
        let mut old = std::mem::take(&mut self.turns);
        for (unit, rule) in rules {
            if let Some(i) = old.iter().position(|(u, s)| *u == unit && s.rule == rule) {
                self.turns.push(old.swap_remove(i));
            } else {
                self.turns.push((unit, turn::Switch::new(rule)));
            }
        }
        for (_, mut s) in old {
            if let Some(editor) = self.linked.get_mut(&s.rule.target.pid)
                && let Err(e) = s.finish(editor)
            {
                send(Reply::Error(format!(
                    "Check Perfect 180 on the mouse. {e:#}"
                )));
            }
        }
    }
    pub fn pause_turns(&mut self, only: Option<u16>) -> Result<()> {
        let mut result = Ok(());
        for (_, s) in &mut self.turns {
            let pid = s.rule.target.pid;
            if only.is_none_or(|p| p == pid)
                && let Some(editor) = self.linked.get_mut(&pid)
                && let Err(e) = s.finish(editor)
            {
                result = Err(e);
            }
        }
        result
    }
    pub fn focus_turns(&mut self, routes: &crate::pairing::radio::Routes, send: &impl Fn(Reply)) {
        if self.turns.is_empty() {
            return;
        }
        let focus = foreground::target();
        self.turns.retain_mut(|(unit, s)| {
            let pid = s.rule.target.pid;
            let editor = self.linked.entry(pid).or_default();
            // This can open the same editor used for interactive button
            // changes, well after the original UI request was dispatched.
            let changed = on_unit(Some(*unit), || -> Result<()> {
                if !editor.has_turn_link(pid) {
                    editor.read_via(pid, routes)?;
                }
                s.step(editor, focus.as_ref())
            });
            if let Err(e) = changed {
                send(Reply::Error(format!(
                    "Perfect 180 stopped on button {}. {e:#}",
                    s.rule.target.id
                )));
                return false;
            }
            true
        });
    }
    pub fn sample_dpi(&mut self, send: &impl Fn(Reply)) {
        for controller in self
            .linked
            .values_mut()
            .chain(std::iter::once(&mut self.other))
        {
            if let Some(dpi) = controller.sample_dpi() {
                send(Reply::ObservedDpi(dpi));
            }
        }
    }
    // This check runs before ending temporary DPI, mappings or lighting.
    // A missing observation still gets a fresh directory check at dispatch.
    pub(super) fn stale_switch(&self, ticket: &profiles::Switch) -> bool {
        !ticket.mouse
            && self
                .linked
                .get(&ticket.pid)
                .and_then(Editor::observed_panel)
                .is_some_and(|(pid, id, key)| {
                    pid == ticket.pid && ticket.source_changed(id, key.as_ref())
                })
    }
    pub(super) fn switched(&mut self, pid: u16, slot: u8, key: Option<Slot>, send: &dyn Fn(Reply)) {
        self.local.remove(&pid);
        self.gaming.remove(&pid);
        if let Some(gate) = self.snap_tap.get_mut(&pid)
            && matches!(gate.status(), GateStatus::Running | GateStatus::Stopping)
        {
            gate.pause();
            send(Reply::SnapTapGateStopped(pid));
        }
        send(Reply::CatalogSlot(pid, slot, key));
    }
    pub fn tick(
        &mut self,
        scope: &impl Fn(u16) -> (Option<Unit>, Option<Unit>),
        send: &impl Fn(Reply),
    ) {
        for (pid, result) in self
            .screens
            .values_mut()
            .filter_map(system::screen::Service::tick)
        {
            send(Reply::ScreenStatus(pid, result.map(Box::new)));
        }
        let switched: Vec<_> = self
            .linked
            .values_mut()
            .filter_map(|session| {
                let (pid, slot) = session.physical_switch()?;
                Some((pid, slot, session.observed_control_key()))
            })
            .collect();
        for (pid, slot, key) in switched {
            self.switched(pid, slot, key, send);
        }
        let fullscreen = self.gaming.values().any(|rule| rule.fullscreen());
        // All fullscreen automatic features share the current focus policy.
        let gaming = (fullscreen || !self.policies.is_empty())
            .then(foreground::gaming::automatic_active)
            .flatten();
        if !self.policies.is_empty() {
            self.rates(gaming, send);
        }
        // Unknown foreground is not a transition. Pending linked-game
        // rules are retried here even when the game's state did not change.
        self.advance_gaming(false, gaming, scope, send);
    }

    fn rates(&mut self, full: Option<bool>, send: &impl Fn(Reply)) {
        let mut changes = BTreeMap::<u16, String>::new();
        let now = std::time::Instant::now();
        self.policies.retain(|(pid, _), policy| {
            let result = self
                .linked
                .get_mut(pid)
                .context("Disconnected")
                .and_then(|s| policy.tick(s, full, now));
            match result {
                Err(e) => {
                    changes.insert(
                        *pid,
                        format!("Smart Polling stopped. Check the rate. {e:#}"),
                    );
                    false
                }
                Ok(true) => {
                    changes.entry(*pid).or_default();
                    true
                }
                Ok(false) => true,
            }
        });
        for (pid, msg) in changes {
            send(self.reply(pid, msg));
        }
    }
}

impl Devices {
    pub fn power_status(&self) -> follow::Active {
        self.power
            .iter()
            .map(|(&pid, r)| (pid, r.status()))
            .collect()
    }
    pub fn has_power_rule(&self, pid: u16) -> bool {
        self.power.contains_key(&pid)
    }
    pub(super) fn backlight(
        &mut self,
        request: backlight::Request,
        memory: &mut backlight::Memory,
        routes: &crate::pairing::radio::Routes,
        supply: impl FnOnce() -> Supply,
    ) -> Result<u8> {
        let pid = request.pid;
        let Some(rule) = self.power.get_mut(&pid) else {
            return memory.apply(request, routes);
        };
        anyhow::ensure!(!routes.contains_key(&pid), "Keyboard connection changed");
        let editor = self
            .linked
            .get_mut(&pid)
            .context("Read the system lights first.")?;
        rule.backlight(editor, memory, request, supply)
    }
    pub fn stop_power(&mut self, pid: u16) -> Result<()> {
        if let Some(mut old) = self.power.remove(&pid) {
            old.restore(self.get(pid))?;
        }
        Ok(())
    }
    pub fn power_edit(&mut self, request: follow::Request) -> Result<()> {
        let pid = request.pid;
        let prior = self.power.remove(&pid);
        if let Some(rule) = follow::Rule::change(
            prior,
            self.get(pid),
            request,
            Supply::sample(),
            crate::activity::sample(),
        )? {
            self.power.insert(pid, rule);
        }
        Ok(())
    }
}
impl Session {
    pub(super) fn tick_power(&mut self, send: &impl Fn(Reply)) {
        if !self.extra.power.is_empty() {
            self.update_power(|| (Supply::sample(), crate::activity::sample()), send);
        }
    }
    fn update_power(
        &mut self,
        sample: impl FnOnce() -> (Supply, crate::activity::Activity),
        send: &impl Fn(Reply),
    ) {
        self.managed_lighting(|state| {
            let (supply, activity) = sample();
            let devices = &mut state.extra;
            devices.power.retain(|&pid, rule| {
                let Some(session) = devices.linked.get_mut(&pid) else {
                    return false;
                };
                if !scenes::device_pid_allowed(pid) {
                    return false;
                }
                let result =
                    scenes::with_device_target(pid, || rule.tick(session, supply, activity));
                if state.lighting_revoked.load(Ordering::Acquire) {
                    return false;
                }
                match result {
                    Ok(changes) => {
                        if !changes.is_empty() {
                            send(Reply::PowerChanged(pid, changes));
                        }
                        true
                    }
                    Err(e) => {
                        let more = scenes::with_device_target(pid, || rule.restore(session))
                            .err()
                            .map_or(String::new(), |e| format!("\n{e:#}"));
                        send(Reply::Error(format!("Power lighting stopped. {e:#}{more}")));
                        false
                    }
                }
            });
        });
    }
}

impl Devices {
    pub fn cooling_edit(
        &mut self,
        r: system::cooling::session::Request,
        attempted: &mut bool,
    ) -> Result<()> {
        use system::cooling::session::Rule;
        let pid = r.pid;
        if let Some((plan, previous)) = r.plan {
            anyhow::ensure!(
                !self.cooling.contains_key(&pid),
                "Stop following power changes before selecting new settings"
            );
            if matches!(plan, system::cooling::session::Policy::HyperBoost { .. }) {
                anyhow::ensure!(
                    !self.fans.contains_key(&crate::catalog::vent::PAD)
                        && !self.cooling.values().any(Rule::hyperboost),
                    "Stop the current fan rule before changing the performance mode."
                );
            }
            let rule = Rule::start(self.get(pid), pid, r.profile, plan, previous, attempted)?;
            self.cooling.insert(pid, rule);
        } else if let Some(rule) = self.cooling.remove(&pid) {
            *attempted = true;
            rule.stop()?;
        }
        Ok(())
    }
}

impl Session {
    pub(super) fn tick_cooling(
        &mut self,
        send: &impl Fn(Reply),
    ) -> system::cooling::session::Active {
        if self.extra.cooling.is_empty() {
            return BTreeMap::new();
        }
        let mut active = BTreeMap::new();
        for (pid, mut rule) in std::mem::take(&mut self.extra.cooling) {
            match rule.tick() {
                Ok(()) => {
                    active.insert(pid, rule.status());
                    self.extra.cooling.insert(pid, rule);
                }
                Err(e) => {
                    let extra = rule
                        .stop()
                        .err()
                        .map_or(String::new(), |error| format!("\n{error:#}"));
                    // Inventory removes rules on a changed arrival before
                    // another tick. Pair the error with that same connection.
                    send(Reply::CoolingStopped(
                        pid,
                        self.arrival(pid),
                        format!(
                            "Automatic fan control stopped.\n{e:#}{extra}\nRead the current fan settings."
                        ),
                    ));
                }
            }
        }
        active
    }
}

impl Devices {
    pub(super) fn pad_available(&self) -> Result<()> {
        anyhow::ensure!(
            !self.cooling.values().any(|rule| rule.hyperboost()),
            "Stop HyperBoost before changing cooling pad settings."
        );
        anyhow::ensure!(
            !self.fans.contains_key(&crate::catalog::vent::PAD),
            "Stop the current fan session before starting another"
        );
        Ok(())
    }

    pub fn fan_edit(&mut self, r: crate::catalog::vent::session::Request) -> Result<()> {
        use crate::catalog::vent::session::Rule;
        let pid = r.pid;
        if r.start.is_some() {
            if pid == crate::catalog::vent::PAD {
                self.pad_available()?;
            } else {
                anyhow::ensure!(
                    !self.fans.contains_key(&pid),
                    "Stop the current fan session before starting another"
                );
            }
            if let Some(rule) = Rule::begin(self.get(pid), r)? {
                self.fans.insert(pid, rule);
            }
        } else if let Some(rule) = self.fans.remove(&pid) {
            rule.stop()?;
        }
        Ok(())
    }
    pub fn tick_fans(&mut self, send: &impl Fn(Reply)) -> crate::catalog::vent::session::Active {
        let mut active = BTreeMap::new();
        if let Some(c) = self.linked.get_mut(&crate::catalog::hanbo::PID)
            && let Err(e) = c.cooler_tick(false)
        {
            send(Reply::Error(format!(
                "Radiator control stopped.\n{e:#}\nCheck the cooling settings."
            )));
        }
        for (pid, mut rule) in std::mem::take(&mut self.fans) {
            match rule.tick() {
                Ok(()) => {
                    active.insert(pid, rule.status());
                    self.fans.insert(pid, rule);
                }
                Err(e) => {
                    let result = rule
                        .stop()
                        .err()
                        .map_or(String::new(), |e| format!("\n{e:#}"));
                    send(Reply::Error(format!(
                        "Fan session stopped.\n{e:#}{result}\nCheck the fan settings."
                    )));
                }
            }
        }
        active
    }
}

#[cfg(test)]
mod hybrid_automatic_gate_tests {
    use super::*;

    #[test]
    fn deferred_automatic_write_requires_same_native_arrival() {
        let usb = Unit::new(0x02b3, b"fixture", 1);
        let replacement = Unit::new(0x02b3, b"fixture", 2);
        let receiver = Unit::new(0x02b4, b"receiver", 1);
        assert_eq!(
            automatic_gate(None, Some(usb), Some(usb)),
            AutomaticGate::Wait(usb)
        );
        assert_eq!(
            automatic_gate(Some(usb), Some(usb), None),
            AutomaticGate::Ready
        );
        assert_eq!(
            automatic_gate(Some(usb), Some(replacement), None),
            AutomaticGate::Stale
        );
        assert_eq!(
            automatic_gate(Some(usb), None, Some(usb)),
            AutomaticGate::Wait(usb)
        );
        assert_eq!(automatic_gate(Some(usb), None, None), AutomaticGate::Stale);
        assert_eq!(
            automatic_gate(None, Some(receiver), None),
            AutomaticGate::Ready
        );
    }
}
