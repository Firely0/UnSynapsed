//! Stream Mixer presets live in desktop preferences. Loading a preset is
//! always silent until the user approves the individual capture routes.
use super::*;
use crate::catalog::levels::surround::broadcast::{
    Bank, CHANNELS, Devices, Feed, MIC, N, OUTPUTS, Preset, Session, accepts_mic,
};
use std::sync::mpsc::{self, Receiver, TryRecvError};
pub(super) mod console;
mod presets;
mod routes;
mod strips;
mod taps;

#[derive(Default)]
pub(super) struct State {
    pub session: Option<Session>,
    devices: Option<Result<Devices, String>>,
    scan: Option<Receiver<Result<Devices, String>>>,
    draft: Option<Bank>,
    dialog: Option<Dialog>,
    peaks: [u8; N + 4],
    desk: console::Desk,
    routes: routes::Bindings,
    taps: Option<taps::Watch>,
    pid: Option<u16>,
    page: Option<(Option<u16>, usize, usize)>,
}
enum Dialog {
    Start,
    Rename(String),
    Remove,
    Reset,
}
impl State {
    pub(super) fn stop_taps(&mut self) {
        self.taps = None;
    }
    fn meters(&mut self, peaks: [u8; N + 4]) {
        for (last, next) in self.peaks.iter_mut().zip(peaks) {
            *last = last.saturating_sub(7).max(next);
        }
    }
    fn visit(&mut self, pid: u16, key: (Option<u16>, usize, usize)) {
        self.page = Some(key);
        if self.pid != Some(pid) {
            self.taps = None;
            self.routes = Default::default();
            self.dialog = None;
            self.draft = None;
            self.pid = Some(pid);
            self.devices = None;
            self.scan = None;
        }
        if self.devices.is_none() && self.scan.is_none() {
            self.refresh();
        }
    }
    fn refresh(&mut self) {
        self.routes.cancel();
        self.desk.cancel_review();
        self.dialog = None;
        let (tx, rx) = mpsc::sync_channel(1);
        self.scan = Some(rx);
        if let Err(e) = std::thread::Builder::new()
            .name("mixer-devices".into())
            .spawn(crate::catalog::units::scoped(move || {
                let _ = tx.send(Devices::scan().map_err(|e| format!("{e:#}")));
            }))
        {
            self.scan = None;
            self.devices = Some(Err(e.to_string()));
        }
    }
    pub(super) fn clear(&mut self, pid: u16) {
        if pid == crate::catalog::levels::surround::broadcast::console::PID {
            self.close_desk();
        }
        if let Some(s) = &self.session
            && s.pid == pid
        {
            s.stop();
        }
        if self.pid == Some(pid) {
            self.taps = None;
            self.routes.cancel();
            self.devices = None;
            self.scan = None;
            self.dialog = None;
            self.draft = None;
        }
    }
    fn change(&mut self, p: &Preset) -> bool {
        if let Some(s) = &self.session
            && s.adjust(p).is_err()
        {
            s.stop();
            return false;
        }
        true
    }
}
impl App {
    pub(super) fn poll_broadcast(&mut self, ctx: &Context) {
        let leaving = self
            .mixer
            .page
            .take_if(|previous| {
                self.page != Screen::Product || self.product.scroll_key() != *previous
            })
            .is_some();
        let mut state = std::mem::take(&mut self.mixer);
        state.routes.expire();
        state.watch_console(self, leaving, ctx);
        state.check_tap_scope(self, ctx, leaving);
        self.mixer = state;
        if leaving {
            self.mixer.routes = Default::default();
            self.mixer.dialog = None;
            if let Some(b) = self.mixer.draft.take()
                && !self.save_mixers(&b)
            {
                let saved = self.mixer_presets();
                let p = saved.presets[&saved.current].clone();
                self.mixer.change(&p);
            }
        }
        let state = &mut self.mixer;
        if let Some(scan) = &state.scan {
            match scan.try_recv() {
                Ok(list) => {
                    state.devices = Some(list);
                    state.scan = None;
                }
                Err(TryRecvError::Disconnected) => {
                    state.devices = Some(Err("Audio device scan interrupted.".into()));
                    state.scan = None;
                }
                Err(TryRecvError::Empty) => ctx.request_repaint_after(Duration::from_millis(80)),
            }
        }
        let Some(s) = &mut state.session else {
            return;
        };
        if !self.hardware.connected.contains(&s.pid) {
            s.stop();
        }
        if let Some(result) = s.poll() {
            let mixer = if s.pid == crate::catalog::levels::surround::broadcast::console::PID {
                "Audio Mixer"
            } else {
                "Stream Mixer"
            };
            state.session = None;
            state.taps = None;
            state.routes.cancel();
            if result.is_err() {
                // The next page visit refreshes labels and missing assignments.
                // Never open an audio route to discover a replacement.
                state.devices = None;
            }
            state.close_desk();
            state.peaks.fill(0);
            match result {
                Err(e) => self.info(format!("{mixer} stopped. {e:#}")),
                Ok(()) => self.msg = format!("{mixer} stopped."),
            }
        } else {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
    }
    pub(super) fn choose_mixer_preset(&mut self, id: u32) {
        let mut bank = self.mixer_presets().clone();
        if !bank.presets.contains_key(&id)
            || self.mixer.draft.is_some()
            || self
                .mixer
                .session
                .as_ref()
                .is_some_and(|s| s.pid == crate::catalog::levels::surround::broadcast::console::PID)
        {
            return;
        }
        bank.current = id;
        if self.save_mixers(&bank) {
            self.mixer.routes.cancel();
            self.mixer.dialog = None;
            let p = &bank.presets[&id];
            let title = presets::preset_name(id, &p.name);
            self.msg = if self.mixer.change(p) {
                trf!("Stream Mixer · {0}", title)
            } else {
                trf!(
                    "{0} uses different audio devices. Start Stream Mixer to use them.",
                    title
                )
            };
        }
    }
    pub(super) fn stream_mixer(&mut self, ui: &mut Ui, pid: u16) {
        let mut state = std::mem::take(&mut self.mixer);
        state.visit(pid, self.product.scroll_key());
        let finishing = state.draft.is_some();
        let mut bank = state
            .draft
            .take()
            .unwrap_or_else(|| self.mixer_presets().clone());
        let connected = self.hardware.connected.contains(&pid);
        let active = state.session.is_some();
        let same = state.session.as_ref().is_none_or(|s| s.pid == pid);
        let mut dragging = false;
        let mut rebind = false;
        ui.add_space(14.);
        ui.add_enabled_ui(same, |ui| {
            ui.add_enabled_ui(!state.routes.editing(),|ui| {
                let before = bank.current;
                card(ui, |ui| state.presets(self, ui, &mut bank));
                if bank.current != before {
                    state.routes.cancel();
                }
            });
            card(ui, |ui| {
                let p = bank.presets.get_mut(&bank.current).unwrap();
                let wide = ui.available_width() >= 700.;
                ui.horizontal_wrapped(|ui| {
                    heading(ui, tr("Stream Mixer"));
                    if let Some(s) = &state.session {
                        header_status(
                            ui,
                            if s.started() { tr("Live") } else { tr("Opening…") },
                            s.started(),
                        );
                    }
                    let actions = |ui: &mut Ui| {
                        if ui
                            .add_enabled(
                                state.scan.is_none(),
                                Button::new(tr("Refresh devices")).corner_radius(4),
                            )
                            .clicked()
                        {
                            state.refresh();
                        }
                        if let Some(s) = &state.session {
                            if command(ui, tr("Stop mixer")).clicked() {
                                s.stop();
                            }
                        } else {
                            let ready = connected
                                && !self.routing_audio()
                                && state.scan.is_none()
                                && state.devices.as_ref().is_some_and(Result::is_ok);
                            if primary(ui, tr("Start mixer"), ready) {
                                let devices = state.devices.as_ref().unwrap().as_ref().unwrap();
                                match p.check(pid, devices) {
                                    Ok(()) => state.dialog = Some(Dialog::Start),
                                    Err(e) => self.info(e.to_string()),
                                }
                            }
                        }
                    };
                    if wide {
                        trailing_card_actions(ui, actions);
                    } else {
                        ui.horizontal_wrapped(actions);
                    }
                });
                let pane = crate::launcher::properties::Pane::Mixer;
                if ui
                    .link(
                        RichText::new(tr(pane.label()))
                            .size(14.)
                            .color(INK)
                            .underline(),
                    )
                    .clicked()
                    && let Err(e) = pane.open()
                {
                    self.info(format!("Could not open sound settings. {e}"));
                }
                if !connected {
                    caption(ui, tr("Connect the device to start mixing."));
                }
                if self.routing_audio() {
                    caption(
                        ui,
                        tr("Stop the current audio preview or routing session first."),
                    );
                }
                if !same {
                    caption(
                        ui,
                        tr("Another device has an active mixer. Stop it in the title bar."),
                    );
                }
                if state.scan.is_some() {
                    caption(ui, tr("Reading local audio devices…"));
                }
                if let Some(Err(e)) = &state.devices {
                    caption(ui, notice(e));
                }
                if let Some(s) = &state.session {
                    state.meters(s.peaks());
                    ui.ctx().request_repaint_after(Duration::from_millis(28));
                }
                if let Some(Ok(devices)) = &state.devices {
                    if devices.inputs.available.is_empty() {
                        caption(
                            ui,
                            tr("No recording devices available. Check microphone access, then refresh to add inputs."),
                        );
                    }
                    if matches!(state.dialog, Some(Dialog::Start)) {
                        let controls = connected && !active && state.scan.is_none() && !self.routing_audio();
                        if let Some(confirmed) = review(ui, p, devices, controls) {
                            state.dialog = None;
                            if confirmed
                                && controls
                                && let Err(e) = p
                                    .check(pid, devices)
                                    .and_then(|_| Session::start(pid, p))
                                    .map(|s| state.session = Some(s))
                            {
                                self.info(e.to_string());
                            }
                        }
                    }
                    if same && state.scan.is_none() && state.dialog.is_none() {
                        let live = state.session.as_ref().filter(|_| connected && !self.routing_audio());
                        if let Some(next) = state.routes.stream(ui,pid,live,devices,p) {
                            *p = next;
                            rebind = true;
                        }
                    }
                    ui.add_enabled_ui(!matches!(state.dialog, Some(Dialog::Start)) && !rebind, |ui| {
                        dragging = strips::show(
                            ui,
                            pid,
                            devices,
                            p,
                            &state.peaks,
                            state.session.is_some(),
                        );
                    });
                }
            });
        });
        if rebind {
            state.taps = None;
        } else if same && connected && !self.product.preview {
            state.tap_card(self, ui, pid, &mut bank, dragging || finishing);
        } else {
            state.taps = None;
        }
        if rebind {
            if let (Some(session), Some(Ok(devices))) = (&mut state.session, &state.devices)
                && session.started()
                && self.save_mixers(&bank)
            {
                if let Err(e) = session.rebind(&bank.presets[&bank.current], devices) {
                    session.stop();
                    self.info(format!("Mixer stopped. {e:#}"));
                }
                state.peaks.fill(0);
            }
        } else if bank == *self.mixer_presets() {
            // A drag can end back at its original value.
            if finishing && same && state.session.is_some() {
                state.change(&bank.presets[&bank.current]);
            }
        } else {
            if dragging {
                state.change(&bank.presets[&bank.current]);
                state.draft = Some(bank);
            } else if self.save_mixers(&bank) {
                if !state.change(&bank.presets[&bank.current]) {
                    self.info("Mixer stopped because the audio devices changed. Review the routes before starting again.");
                }
            } else {
                let b = self.mixer_presets();
                state.change(&b.presets[&b.current]);
            }
        }
        self.mixer = state;
    }
}
fn review(ui: &mut Ui, p: &Preset, devices: &Devices, ready: bool) -> Option<bool> {
    review_routes(
        ui,
        devices,
        p.feeds().map(|(i, f)| (CHANNELS[i], f)),
        OUTPUTS.into_iter().zip(p.outputs),
        ready,
    )
}
fn review_routes(
    ui: &mut Ui,
    devices: &Devices,
    feeds: impl Iterator<Item = (&'static str, Feed)>,
    outputs: impl Iterator<Item = (&'static str, Option<crate::catalog::levels::outputs::Key>)>,
    ready: bool,
) -> Option<bool> {
    let mut decision = None;
    ui.separator();
    overline(ui, tr("REVIEW AUDIO ROUTING"));
    for (name, f) in feeds {
        let kind = match f {
            Feed::Input(_) => tr("Record input"),
            Feed::Output(_) => tr("Listen to output"),
        };
        ui.label(format!(
            "{kind} · {} · {}",
            tr(name),
            devices.source(f).label_or(f.key(), tr("Unavailable"))
        ));
    }
    for (name, k) in outputs {
        if let Some(id) = k {
            ui.label(format!(
                "{} → {}",
                tr(name),
                devices.outputs.label_or(id, tr("Unavailable"))
            ));
        }
    }
    caption(
        ui,
        tr(
            "These inputs stay open even when muted. Output capture hears every app playing there. Use headphones to avoid feedback and a separate virtual output for your streaming app. Audio stops when you hide UnSynapsed in the tray.",
        ),
    );
    ui.horizontal_wrapped(|ui| {
        if command(ui, tr("Cancel")).clicked() {
            decision = Some(false);
        }
        if primary(ui, tr("Start audio"), ready) {
            decision = Some(true);
        }
    });
    ui.separator();
    decision
}
