//! Match physical channels to the selected profile. Hardware mute indicators
//! can silence the initial mix, but never enable a muted route or start audio.
use super::*;
use crate::catalog::mixer::surface::{Reader, Snapshot};
use anyhow::{Result, ensure};
use std::time::Instant;

/// A single input report. Do not pass this through Assignments or start
/// the mixer. A missing response must never look like ‘48 V off’.
pub(super) struct Status {
    unit: Unit,
    since: Instant,
    reader: Option<Reader>,
    last: Option<Snapshot>,
}

impl Desk {
    pub(super) fn mic_status(&mut self, ui: &mut Ui, app: &App) -> Option<Snapshot> {
        let Some(unit) = app.hardware.arrival(PID).filter(|u| {
            u.pid == PID
                && !u.bluetooth
                && !app.product.preview
                && app.hardware.connected.contains(&PID)
        }) else {
            self.status = None;
            return None;
        };
        if let Some(active) = &self.surface {
            self.status = None;
            return active.previous.filter(|_| active.unit == unit);
        }
        if self
            .status
            .as_ref()
            .is_some_and(|s| s.unit != unit || s.since.elapsed() >= Duration::from_secs(10))
        {
            self.status = None;
        }
        let pending = self.status.as_ref().is_some_and(|s| s.reader.is_some());
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(!pending, Button::new(tr("Read mic and 48 V status")))
                .clicked()
            {
                self.status = Some(Status {
                    unit,
                    since: Instant::now(),
                    reader: Reader::status(unit).ok(),
                    last: None,
                });
            }
            caption(ui, tr("Read only"));
        });
        let status = self.status.as_mut()?;
        if let Some(reader) = &status.reader {
            match reader.next() {
                Ok(None) if status.since.elapsed() < Duration::from_secs(3) => {
                    caption(ui, tr("Reading…"));
                    ui.ctx().request_repaint_after(Duration::from_millis(40));
                    return None;
                }
                Ok(Some(snapshot)) if status.since.elapsed() < Duration::from_secs(3) => {
                    status.last = Some(snapshot);
                }
                _ => {}
            }
            status.reader = None;
        }
        ui.ctx()
            .request_repaint_after(Duration::from_secs(10).saturating_sub(status.since.elapsed()));
        if status.last.is_some() {
            caption(ui, tr("Last reading · refresh after changing equipment."));
        } else {
            caption(
                ui,
                tr("Could not read Audio Mixer status. Check USB and HID permissions."),
            );
        }
        status.last
    }
}

pub(super) struct Surface {
    reader: Reader,
    unit: Unit,
    initial: Instant,
    pub previous: Option<Snapshot>,
    pub live: Console,
    save: Option<Instant>,
}
impl Surface {
    pub fn open(c: Console, unit: Unit) -> Result<Self> {
        Ok(Self {
            reader: Reader::start(unit)?,
            unit,
            initial: Instant::now(),
            previous: None,
            live: c,
            save: None,
        })
    }
    pub fn saved(&mut self, c: Console) {
        self.live = c;
        self.save = None;
    }
    fn receive(&mut self, lib: &Library) -> Result<Option<bool>> {
        let mut bleep = None;
        while let Some(now) = self.reader.next()? {
            let settings = lib
                .products
                .get(&PID)
                .and_then(|p| p.preferences.get(&p.selected));
            let map = Assignments::new(settings);
            let previous = self.previous.replace(now);
            let mut c = self.live;
            map.apply(&mut c, previous, now);
            if c != self.live {
                self.live = c;
                if previous.is_some() {
                    self.save = Some(Instant::now());
                }
            }
            bleep = Some(now.down & Snapshot::BLEEP != 0 && map.bleep == "Bleep");
        }
        ensure!(
            self.previous.is_some() || self.initial.elapsed() < Duration::from_secs(3),
            "Timed out reading the mixer surface."
        );
        Ok(bleep)
    }
}
pub(in crate::ui) const MAPPING: &str = "Channel / Button Mapping";
pub(in crate::ui) fn default_action(field: &str) -> &'static str {
    match field {
        "Channel 1 Input" => "Mic",
        "Channel 2 Input" => "Game",
        "Channel 3 Input" => "Chat",
        "Channel 4 Input" => "Music",
        "Bleep Button" => "Bleep",
        "Mic Mute Button (Long Press)" => "Toggle Voice Changer",
        _ => "Mute All",
    }
}

struct Assignments<'a> {
    channels: [usize; 4],
    buses: [Option<usize>; 4],
    bleep: &'a str,
    hold: &'a str,
}
impl<'a> Assignments<'a> {
    fn new(fields: Option<&'a Preferences>) -> Self {
        let get = |field: &str| {
            let k = preference_key("Customize", MAPPING, field);
            match fields.and_then(|p| p.get(&k)) {
                Some(Preference::Choice(s)) if s != "Default" => s.as_str(),
                _ => default_action(field),
            }
        };
        let channels = std::array::from_fn(|i| {
            let key = format!("Channel {} Input", i + 1);
            INPUTS.iter().position(|n| *n == get(&key)).unwrap_or(0)
        });
        let buses = std::array::from_fn(|i| {
            let entry = get(&format!("Channel {} Mute", i + 1));
            BUSES
                .iter()
                .position(|n| Some(*n) == entry.strip_prefix("Mute "))
        });
        Self {
            channels,
            buses,
            bleep: get("Bleep Button"),
            hold: get("Mic Mute Button (Long Press)"),
        }
    }
    fn apply(&self, c: &mut Console, previous: Option<Snapshot>, now: Snapshot) {
        let Some(old) = previous else {
            for (i, &input) in self.channels.iter().enumerate() {
                if now.muted & (1 << i) != 0 {
                    mute(c, Some(input), self.buses[i], true);
                }
            }
            if now.muted & Snapshot::MIC != 0 {
                c.inputs[0].enabled = false;
            }
            return;
        };
        let rising = now.down & !old.down;
        for (i, &input) in self.channels.iter().enumerate() {
            if now.faders[i] != old.faders[i] {
                c.inputs[input].value = now.faders[i];
            }
            if rising & (1 << i) != 0 {
                mute(c, Some(input), self.buses[i], false);
            }
        }
        if rising & Snapshot::MIC != 0 {
            c.inputs[0].enabled ^= true;
        }
        if rising & Snapshot::BLEEP != 0 {
            toggle(c, self.bleep);
        }
        if rising & Snapshot::HOLD != 0 {
            toggle(c, self.hold);
        }
    }
}

fn mute(c: &mut Console, input: Option<usize>, bus: Option<usize>, force: bool) {
    let routes = |b: usize, i: usize| {
        allowed(b, i) && bus.is_none_or(|k| k == b) && input.is_none_or(|k| k == i)
    };
    // The mute state is independent of routing. Unmuting cannot subscribe
    // a channel that was never selected for the destination.
    let off = force
        || (0..BUSES.len())
            .any(|b| (0..INPUTS.len()).any(|i| routes(b, i) && c.routing[b][i] && !c.muted[b][i]));
    for (b, row) in c.muted.iter_mut().enumerate() {
        for (i, m) in row.iter_mut().enumerate() {
            if routes(b, i) && c.routing[b][i] {
                *m = off;
            }
        }
    }
}
fn toggle(c: &mut Console, action: &str) {
    match action {
        "Toggle Mute All" => mute(c, None, None, false),
        "Toggle Voice Changer" => c.effects.voice ^= true,
        "Toggle Echo Reverb" => c.effects.reverb ^= true,
        "Toggle Key Shifter" => c.effects.shift ^= true,
        "Toggle Vocal Fading" => c.effects.fade ^= true,
        _ => {
            if let Some(target) = action.strip_prefix("Toggle Mute ") {
                if let Some(i) = INPUTS.iter().position(|s| *s == target) {
                    mute(c, Some(i), None, false);
                } else if let Some(b) = BUSES.iter().position(|s| *s == target) {
                    c.outputs[b].enabled ^= true;
                }
            }
        }
    }
}

impl State {
    fn follow_surface(&mut self, app: &mut App, leaving: bool, ctx: &Context) -> Result<()> {
        let desk = &mut self.desk;
        if leaving {
            desk.status = None;
            desk.review = None;
            desk.editing = None;
        }
        let Some((name, saved)) = desk.active.as_ref() else {
            return Ok(());
        };
        let waiting = desk.waiting();
        if (waiting && leaving)
            || !app.hardware.connected.contains(&PID)
            || desk
                .surface
                .as_ref()
                .is_some_and(|surface| app.hardware.arrival(PID) != Some(surface.unit))
            || selected(&app.library) != (name.clone(), *saved)
            || (!waiting && self.session.is_none())
        {
            self.close_desk();
            return Ok(());
        }
        if let Some(surface) = &mut desk.surface {
            ctx.request_repaint_after(Duration::from_millis(16));
            let before = surface.live;
            let bleep = surface.receive(&app.library)?;
            if waiting && surface.previous.is_some() {
                ensure!(
                    !app.routing_audio() && self.session.is_none(),
                    "Another audio session is running."
                );
                self.session = Some(Session::start_console(&surface.live)?);
            }
            if let Some(session) = &self.session {
                if let Some(held) = bleep {
                    session.bleep(held);
                }
                if let Some((_, edited)) = &mut desk.editing {
                    if bleep.is_some() {
                        // Preserve in-progress on-screen edits. Overlay only the
                        // physical changes which arrived during this drag.
                        merge(edited, before, surface.live);
                    }
                } else if surface
                    .save
                    .is_some_and(|t| leaving || t.elapsed() >= Duration::from_millis(400))
                {
                    ensure!(
                        app.save_console(name, surface.live),
                        "Could not save mixer changes."
                    );
                    surface.saved(surface.live);
                    desk.active = Some((name.clone(), surface.live));
                }
            }
        }
        if (leaving || desk.editing.is_none())
            && let Some((_, stored)) = &desk.active
        {
            let live = desk.working(*stored);
            self.sync_levels(live)?;
        }
        Ok(())
    }
    // A deferred Quit can still be vetoed. Only a live desk or one
    // awaiting its first report owns capture. Leave idle edits alone.
    pub(in crate::ui) fn stop_live_desk(&mut self) {
        if self.desk.active.is_some() {
            self.close_desk();
        }
    }
    pub(in crate::ui) fn close_desk(&mut self) {
        if self.pid == Some(PID) {
            self.routes.cancel();
        }
        if let Some(s) = &self.session
            && s.pid == PID
        {
            s.stop();
        }
        self.desk.active = None;
        self.desk.applied = None;
        self.desk.editing = None;
        self.desk.surface = None;
        self.desk.status = None;
        self.desk.review = None;
    }
    pub(in crate::ui::mixer) fn watch_console(
        &mut self,
        app: &mut App,
        leaving: bool,
        ctx: &Context,
    ) {
        if let Err(e) = self.follow_surface(app, leaving, ctx) {
            self.close_desk();
            app.info(format!("Mixer stopped. {e:#}"));
        }
    }
}
impl Desk {
    pub(super) fn waiting(&self) -> bool {
        self.surface.as_ref().is_some_and(|s| s.previous.is_none())
    }
    pub(super) fn working(&self, saved: Console) -> Console {
        self.surface.as_ref().map_or(saved, |s| s.live)
    }
}
fn merge(edited: &mut Console, before: Console, after: Console) {
    for (i, l) in edited.inputs.iter_mut().enumerate() {
        if before.inputs[i].value != after.inputs[i].value {
            l.value = after.inputs[i].value;
        }
        if before.inputs[i].enabled != after.inputs[i].enabled {
            l.enabled = after.inputs[i].enabled;
        }
    }
    for (b, l) in edited.outputs.iter_mut().enumerate() {
        if before.outputs[b].enabled != after.outputs[b].enabled {
            l.enabled = after.outputs[b].enabled;
        }
    }
    for (bus, row) in edited.muted.iter_mut().enumerate() {
        for (i, muted) in row.iter_mut().enumerate() {
            if before.muted[bus][i] != after.muted[bus][i] {
                *muted = after.muted[bus][i];
            }
        }
    }
    for (dest, a, b) in [
        (
            &mut edited.effects.voice,
            before.effects.voice,
            after.effects.voice,
        ),
        (
            &mut edited.effects.reverb,
            before.effects.reverb,
            after.effects.reverb,
        ),
        (
            &mut edited.effects.shift,
            before.effects.shift,
            after.effects.shift,
        ),
        (
            &mut edited.effects.fade,
            before.effects.fade,
            after.effects.fade,
        ),
    ] {
        if a != b {
            *dest = b;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn starting() -> Snapshot {
        Snapshot {
            faders: [70, 38, 15, 81],
            down: 0,
            muted: 0,
            phantom: false,
            mic_jack: true,
            line_in: true,
        }
    }
    #[test]
    fn deferred_quit_keeps_idle_desk_edits_and_reviews_until_actual_close() {
        for editing in [true, false] {
            let ctx = Context::default();
            let mut app = App::workspace(&ctx);
            let (worker, script) = Worker::scripted();
            app.worker = worker;
            app.send(Job::StopPairing);
            let (id, Job::StopPairing, _) = script.next_request().unwrap() else {
                panic!("missing work")
            };
            let (name, mut draft) = selected(&app.library);
            draft.inputs[0].value = 37;
            let edit = editing.then_some((name.clone(), draft));
            let review = (!editing).then_some((name, draft, None));
            app.mixer.desk.editing = edit.clone();
            app.mixer.desk.review = review.clone();
            app.tray = Some(crate::tray::Tray::mock(&ctx, true, true));
            let _ = ctx.run_logic(&RawInput::default(), |ctx| app.poll_tray(ctx));
            assert!(app.exit_after_io && !app.closing);
            assert_eq!(app.mixer.desk.editing, edit);
            assert_eq!(app.mixer.desk.review, review);
            script.deliver(Some(id), Reply::Acknowledged);
            app.replies();
            let _ = ctx.run_logic(&RawInput::default(), |ctx| app.poll_tray(ctx));
            assert!(app.mixer.desk.editing.is_none() && app.mixer.desk.review.is_none());
            assert!(app.mixer.session.is_none());
        }
    }
    #[test]
    fn quit_revokes_a_surface_waiting_for_its_first_report_before_io_finishes() {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        let (worker, script) = Worker::scripted();
        app.worker = worker;
        app.send(Job::StopPairing);
        let (id, Job::StopPairing, _) = script.next_request().unwrap() else {
            panic!("missing work")
        };
        let (reader, sender) = Reader::simulated();
        let unit = Unit::new(PID, b"mixer", 1);
        app.hardware.connected = vec![PID];
        app.hardware.arrivals.insert(PID, unit);
        app.mixer.pid = Some(PID);
        app.mixer.desk.active = Some(selected(&app.library));
        app.mixer.desk.surface = Some(Surface {
            unit,
            reader,
            initial: Instant::now(),
            previous: None,
            live: Console::default(),
            save: None,
        });
        assert!(app.mixer.desk.waiting());
        app.tray = Some(crate::tray::Tray::mock(&ctx, true, true));
        let _ = ctx.run_logic(&RawInput::default(), |ctx| app.poll_tray(ctx));
        assert!(app.exit_after_io && app.pending == Some(id));
        assert!(app.mixer.desk.active.is_none() && !app.mixer.desk.waiting());
        assert!(sender.send(Ok(starting())).is_err());
        assert!(app.mixer.session.is_none());
    }
    #[test]
    fn status_by_itself_never_adjusts_audio_or_hides_an_unknown_reading() {
        let mut console = Console::default();
        let original = console;
        let a = Assignments::new(None);
        let mut changed = starting();
        changed.phantom = true;
        changed.mic_jack = false;
        a.apply(&mut console, Some(starting()), changed);
        assert_eq!(console, original);

        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        let unit = Unit::new(PID, b"mixer", 1);
        let mut desk = Desk::default();
        app.hardware.connected = vec![PID];
        app.hardware.arrivals.insert(PID, unit);
        let read = |app: &App, desk: &mut Desk| {
            let mut displayed = None;
            crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
                displayed = desk.mic_status(ui, app);
            });
            displayed
        };
        assert_eq!(read(&app, &mut desk), None);
        assert!(desk.status.is_none());
        let status = || Status {
            unit,
            since: Instant::now(),
            reader: None,
            last: Some(changed),
        };
        desk.status = Some(status());
        assert_eq!(read(&app, &mut desk), Some(changed));
        desk.status.as_mut().unwrap().last = None;
        assert_eq!(read(&app, &mut desk), None);
        desk.status = Some(status());
        desk.status.as_mut().unwrap().since -= Duration::from_secs(10);
        assert_eq!(read(&app, &mut desk), None);
        assert!(desk.status.is_none());
        desk.status = Some(status());
        app.hardware
            .arrivals
            .insert(PID, Unit::new(PID, b"mixer", 2));
        assert_eq!(read(&app, &mut desk), None);
        assert!(desk.status.is_none() && desk.surface.is_none() && desk.active.is_none());
        assert!(app.mixer.session.is_none() && app.library.products.is_empty());
    }
    #[test]
    fn initial_position_and_held_keys_never_change_profile() {
        let mut c = Console::default();
        c.inputs[0].enabled = false;
        c.routing[2][3] = true;
        let copy = c;
        let a = Assignments::new(None);
        let mut now = starting();
        now.down = 0xef;
        a.apply(&mut c, None, now);
        assert_eq!(c, copy);
        a.apply(&mut c, Some(now), now);
        assert_eq!(c, copy);
        let prev = now;
        now.down = 0;
        now.faders[1] = 89;
        a.apply(&mut c, Some(prev), now);
        assert_eq!(c.inputs[3].value, 89);
        let before = c.routing;
        a.apply(
            &mut c,
            Some(now),
            Snapshot {
                down: 2 | Snapshot::HOLD,
                ..now
            },
        );
        assert!(c.muted[2][3] && c.effects.voice);
        assert_eq!(c.routing, before);
    }
    #[test]
    fn hardware_mutes_are_scoped_and_never_create_new_routes() {
        let mut fields = Preferences::default();
        for (key, value) in [
            ("Channel 1 Mute", "Mute Stream Mix"),
            ("Channel 1 Input", "Music"),
            ("Bleep Button", "Toggle Mute Line Out"),
            ("Mic Mute Button (Long Press)", "Toggle Echo Reverb"),
        ] {
            fields.insert(
                preference_key("Customize", MAPPING, key),
                Preference::Choice(value.into()),
            );
        }
        let mut c = Console::default();
        c.routing[0][2] = true;
        c.routing[1][2] = true;
        c.routing[3][2] = true;
        let routes = c.routing;
        let a = Assignments::new(Some(&fields));
        let now = starting();
        a.apply(&mut c, None, Snapshot { muted: 32, ..now });
        assert!(!c.inputs[0].enabled);
        let tap = Snapshot {
            down: 1 | Snapshot::BLEEP | Snapshot::HOLD,
            ..now
        };
        a.apply(&mut c, Some(now), tap);
        assert!(!c.muted[0][2] && c.muted[1][2] && !c.muted[3][2]);
        assert!(!c.outputs[2].enabled && c.effects.reverb);
        a.apply(&mut c, Some(tap), tap);
        assert!(!c.outputs[2].enabled && c.effects.reverb);
        toggle(&mut c, "Toggle Mute All");
        assert!(c.muted[0][2] && c.muted[1][2] && c.muted[3][2]);
        toggle(&mut c, "Toggle Mute All");
        assert_eq!(c.routing, routes);
        assert_eq!(c.muted, [[false; 7]; 4]);
        assert!(!c.inputs[0].enabled);
    }
    #[test]
    fn simultaneous_fader_and_editor_gestures_merge_independently() {
        let before = Console::default();
        let mut draft = before;
        draft.inputs[0].value = 60;
        draft.effects.semitones = -1;
        let mut hardware = before;
        hardware.inputs[0].enabled = false;
        hardware.inputs[2].value = 99;
        hardware.effects.shift = true;
        hardware.muted[2][1] = true;
        draft.muted[0][3] = true;
        merge(&mut draft, before, hardware);
        assert_eq!(draft.inputs[0].value, 60);
        assert!(!draft.inputs[0].enabled);
        assert_eq!(draft.inputs[2].value, 99);
        assert_eq!(draft.effects.semitones, -1);
        assert!(draft.effects.shift);
        assert!(draft.muted[2][1] && draft.muted[0][3]);
    }
}
