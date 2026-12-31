//! Global session state follows the window, even when a duplicate device
//! opens another editor. Remember the mix and the last working devices,
//! never permissions to monitor, redirect or change the system default.
use super::*;
use crate::catalog::levels::{
    outputs::{Key, List},
    surround::system::{self, Choices, Playback, Selection, Settings},
};
use std::{
    sync::mpsc::{self, Receiver, TryRecvError},
    time::Instant,
};
mod check;
mod controls;
#[cfg(windows)]
mod mixer;
#[cfg(target_os = "macos")]
mod players;

pub(super) const RECOVERY_MESSAGE: &str =
    "Could not confirm that all settings were restored. Check your audio output before continuing.";
#[cfg(windows)]
const APP_OUTPUT_MESSAGE: &str = "Windows did not confirm the app output. Check Volume Mixer.";

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(super) struct Preferences {
    settings: Settings,
    devices: Option<Devices>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct Devices {
    output: Key,
    source: Option<Key>,
}

impl Preferences {
    pub(super) fn valid(self) -> bool {
        self.settings.valid()
            && self.devices.is_none_or(|d| {
                d.output != [0; 32] && d.source.is_none_or(|s| s != d.output && s != [0; 32])
            })
    }
}

#[derive(Default)]
pub(super) struct State {
    settings: Settings,
    remembered: Option<Devices>,
    first_scan_done: bool,
    speaker: super::speakers::Focus,
    setup: check::Setup,
    #[cfg(windows)]
    apps: mixer::Editor,
    #[cfg(windows)]
    app_output_unconfirmed: bool,
    dirty: bool,
    failed_save: bool,
    choices: Option<Choices>,
    scan: Option<Receiver<anyhow::Result<Choices>>>,
    source: Option<Key>,
    output: Option<Key>,
    take_default: bool,
    #[cfg(target_os = "linux")]
    existing: bool,
    #[cfg(target_os = "macos")]
    direct: bool,
    #[cfg(target_os = "macos")]
    players: players::Picker,
    playback: Option<Playback>,
    stopping: bool,
    failed_exit: bool,
    recovery_pending: bool,
    recovery_notice: bool,
    error: Option<String>,
    levels: [u8; 12],
    last_meter: Option<Instant>,
}

impl State {
    fn direct(&self) -> bool {
        #[cfg(target_os = "macos")]
        {
            self.direct
        }
        #[cfg(not(target_os = "macos"))]
        {
            false
        }
    }
    #[cfg(target_os = "macos")]
    fn loopback(&self) -> Option<system::Loopback> {
        let (key, layout) = self.choices.as_ref()?.loopback?;
        (!self.direct() && self.source == Some(key)).then_some(layout)
    }
    #[cfg(target_os = "macos")]
    fn show_loopback_order(&self, ui: &mut Ui) {
        if let Some(layout) = self.loopback() {
            let order = layout
                .lanes
                .into_iter()
                .zip(system::CHANNELS)
                .filter(|(lane, _)| *lane != 0)
                .map(|(lane, name)| format!("{lane} {name}"))
                .collect::<Vec<_>>()
                .join(" · ");
            let heading = if layout.manual {
                tr("Manual")
            } else {
                tr("Speaker positions")
            };
            caption(ui, format!("BlackHole 16ch · {heading} · {order}"));
        }
    }
    fn separate_source(&self) -> bool {
        #[cfg(target_os = "linux")]
        {
            self.existing
        }
        #[cfg(not(target_os = "linux"))]
        {
            !self.direct()
        }
    }
    fn height_source(&self) -> bool {
        // A scan can become stale. Once opened, the active stream map
        // decides whether the four upper speakers are available.
        if let Some(session) = &self.playback {
            return session.heights();
        }
        self.separate_source()
            && self.choices.as_ref().is_some_and(|choices| {
                choices
                    .sources
                    .iter()
                    .any(|&(key, n)| Some(key) == self.source && n == 12)
            })
    }
    fn reset_permissions(&mut self) {
        self.take_default = false;
        #[cfg(target_os = "macos")]
        {
            self.direct = false;
            self.players.reset();
        }
    }
    pub(super) fn writing(&self) -> bool {
        #[cfg(windows)]
        {
            self.apps.writing()
        }
        #[cfg(not(windows))]
        {
            false
        }
    }
    pub(super) fn active(&self) -> bool {
        self.playback.is_some()
    }
    pub(super) fn stop(&mut self) {
        if let Some(s) = &self.playback {
            self.stopping = true;
            s.stop()
        }
    }
    pub(super) fn sync(&mut self, saved: Preferences) {
        if self.dirty || self.failed_save || !saved.valid() {
            return;
        }
        self.remembered = saved.devices;
        let settings = saved.settings;
        if self.settings != settings {
            self.settings = settings;
            self.setup.invalidate_test();
            if let Some(s) = &self.playback {
                s.update(settings);
            }
        }
    }
    pub(super) fn take_changes(&mut self) -> Option<Preferences> {
        std::mem::take(&mut self.dirty).then_some(Preferences {
            settings: self.settings,
            devices: self.remembered,
        })
    }
    pub(super) fn saved(&mut self, ok: bool) {
        self.failed_save = !ok;
    }
    fn poll_apps(&mut self, ctx: &Context) {
        #[cfg(windows)]
        if self.apps.poll(ctx) {
            self.app_output_unconfirmed = true;
            self.recovery_notice = true;
        }
        #[cfg(not(windows))]
        let _ = ctx;
    }
    pub(super) fn stop_for_exit(&mut self, ctx: &Context) -> Option<bool> {
        self.poll_apps(ctx);
        self.stop();
        let Some(playback) = self.playback.as_mut() else {
            return (!self.writing()).then_some(!self.exit_unconfirmed());
        };
        let result = playback.poll()?;
        self.failed_exit = result.is_err();
        self.finish(result);
        (!self.writing()).then_some(!self.exit_unconfirmed())
    }
    fn warnings(&self, exiting: bool) -> impl Iterator<Item = &'static str> {
        let system = self.recovery_pending || (exiting && (self.active() || self.failed_exit));
        #[cfg(windows)]
        let system = system || (exiting && self.apps.writing() && !self.apps.saving_output());
        [
            system.then_some(RECOVERY_MESSAGE),
            #[cfg(windows)]
            (self.app_output_unconfirmed || (exiting && self.apps.saving_output()))
                .then_some(APP_OUTPUT_MESSAGE),
        ]
        .into_iter()
        .flatten()
    }
    pub(super) fn exit_messages(&self) -> impl Iterator<Item = &'static str> {
        self.warnings(true)
    }
    fn exit_unconfirmed(&self) -> bool {
        self.exit_messages().next().is_some()
    }
    pub(super) fn cancel_exit(&mut self) {
        self.failed_exit = false;
    }
    // Consuming a background notice never acknowledges the in-app warning.
    pub(super) fn take_recovery_notice(&mut self, show: bool) -> Option<&'static str> {
        if std::mem::take(&mut self.recovery_notice) && show {
            self.warnings(false).next()
        } else {
            None
        }
    }
    pub(super) fn recovery_dialog(&mut self, ctx: &Context) -> bool {
        if self.warnings(false).next().is_none() {
            return false;
        }
        // Keep the warning until acknowledged, even if another notice
        // arrives or the temporary route ended while hidden in the tray.
        let reply = Modal::new(Id::new("audio-recovery")).show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 62.).clamp(200., 420.));
            heading(ui, tr("System audio"));
            if self.recovery_pending
                && let Some(error) = &self.error
            {
                ui.label(notice(error));
            }
            for message in self.warnings(false) {
                ui.label(tr(message));
            }
            command(ui, tr("Close")).clicked()
        });
        if reply.inner || reply.should_close() {
            self.recovery_pending = false;
            #[cfg(windows)]
            {
                self.app_output_unconfirmed = false;
            }
        }
        true
    }
    fn finish(&mut self, result: anyhow::Result<()>) {
        self.setup.finish(result.is_ok(), self.stopping);
        self.playback = None;
        self.stopping = false;
        self.reset_permissions();
        self.levels = [0; 12];
        self.last_meter = None;
        self.error = result.err().map(|e| {
            if e.is::<system::RestoreError>() && !self.recovery_pending {
                self.recovery_pending = true;
                self.recovery_notice = true;
            }
            e.to_string()
        });
    }
    fn refresh(&mut self) {
        self.setup.invalidate_test();
        self.choices = None;
        self.error = None;
        self.reset_permissions();
        let (tx, rx) = mpsc::channel();
        match std::thread::Builder::new()
            .name("playback-outputs".into())
            .spawn(move || {
                let _ = tx.send(system::choices());
            }) {
            Ok(_) => self.scan = Some(rx),
            Err(e) => self.error = Some(e.to_string()),
        }
    }
    fn remember_open_devices(&mut self) {
        let Some(output) = self.output else { return };
        let source = self.source;
        // Never widen a stored single-player selection to all applications.
        #[cfg(target_os = "macos")]
        let source = source.filter(|_| !self.direct && !self.players.scoped);
        let devices = Devices { output, source };
        if self.remembered != Some(devices) {
            self.remembered = Some(devices);
            self.dirty = true;
        }
    }
    #[cfg(test)]
    pub(super) fn simulate_opened_route(&mut self, source: Key, output: Key) -> Preferences {
        self.source = Some(source);
        self.output = Some(output);
        self.remember_open_devices();
        Preferences {
            settings: self.settings,
            devices: self.remembered,
        }
    }
    fn accept(&mut self, choices: Choices) {
        // Only the first user-requested scan may prefill the controls. Later
        // rescans must preserve edits or leave missing endpoints unselected.
        if !self.first_scan_done
            && self.source.is_none()
            && self.output.is_none()
            && let Some(devices) = self.remembered
        {
            self.output = Some(devices.output);
            self.source = devices.source;
            #[cfg(target_os = "linux")]
            {
                self.existing = self.source.is_some();
            }
        }
        self.first_scan_done = true;
        #[cfg(target_os = "linux")]
        if choices.temporary != system::TemporaryOutput::Available {
            self.existing = true;
        }
        self.output = self.output.filter(|k| choices.output_allowed(*k));
        self.source = self
            .source
            .filter(|k| choices.sources.iter().any(|d| d.0 == *k));
        self.reset_permissions();
        self.choices = Some(choices);
    }
    pub(super) fn poll(&mut self, ctx: &Context, visible: bool) {
        #[cfg(target_os = "macos")]
        self.players.poll(ctx);
        self.poll_apps(ctx);
        self.setup.clients.expire();
        if let Some(rx) = &self.scan {
            match rx.try_recv() {
                Err(TryRecvError::Empty) => ctx.request_repaint_after(Duration::from_millis(75)),
                done => {
                    self.scan = None;
                    match done {
                        Ok(Ok(choices)) => self.accept(choices),
                        Ok(Err(e)) => self.error = Some(e.to_string()),
                        Err(_) => self.error = Some("Audio devices changed.".into()),
                    }
                }
            }
        }
        let Some(playback) = self.playback.as_mut() else {
            return;
        };
        if let Some(result) = playback.poll() {
            self.finish(result);
            return;
        }
        let remember = !self.stopping && !playback.testing() && playback.opened();
        if self
            .last_meter
            .is_none_or(|t| t.elapsed() >= Duration::from_millis(50))
        {
            let peaks = playback.peaks();
            if self.setup.show && remember {
                self.setup
                    .observe(peaks, playback.source_map(), Instant::now());
            }
            for (level, value) in self.levels.iter_mut().zip(peaks) {
                *level = ((u16::from(*level) * 7 / 10) as u8).max(value);
            }
            self.last_meter = Some(Instant::now());
        }
        if remember {
            self.remember_open_devices();
        }
        ctx.request_repaint_after(Duration::from_millis(if visible || self.stopping {
            50
        } else {
            500
        }));
    }
    fn select_devices(&mut self, ui: &mut Ui) {
        ui.horizontal_wrapped(|ui| {
            let label = if self.scan.is_some() {
                tr("Scanning…")
            } else {
                tr("Refresh devices")
            };
            if command(ui, label).clicked() {
                self.refresh();
            }
            let pane = crate::launcher::properties::Pane::Sound;
            if ui.link(tr(pane.label())).clicked()
                && let Err(e) = pane.open()
            {
                self.error = Some(format!("Could not open sound settings. {e}"));
            }
            #[cfg(target_os = "macos")]
            if ui.link(tr("Open Audio MIDI Setup")).clicked()
                && let Err(e) = crate::launcher::properties::audio_midi_setup()
            {
                self.error = Some(format!("Could not open sound settings. {e}"));
            }
        });
        let Some(choices) = &self.choices else { return };
        let list = &choices.outputs;
        ui.label(tr("Headphones"));
        let before = self.output;
        if choices.redirect_targets.is_empty() {
            caption(ui, tr("Choose a physical stereo playback device."));
            return;
        }
        choose(ui, "output", list, &mut self.output, |key| {
            choices
                .output_allowed(key)
                .then(|| list.label(key).to_owned())
        });
        if before != self.output {
            self.setup.invalidate_test();
            if self.source == self.output {
                self.source = None;
            }
            self.take_default = false;
            #[cfg(target_os = "macos")]
            {
                self.direct = false;
                self.players.reset();
            }
        }
        #[cfg(target_os = "macos")]
        if self.output.is_some_and(|key| choices.direct.contains(&key))
            && ui
                .checkbox(
                    &mut self.direct,
                    tr("Process this stereo output in place (experimental)"),
                )
                .changed()
        {
            self.take_default = false;
            self.players.reset();
        }
        #[cfg(target_os = "linux")]
        if choices.temporary == system::TemporaryOutput::Available
            && ui
                .checkbox(&mut self.existing, tr("Use an existing playback output"))
                .changed()
        {
            self.take_default = false;
            self.source = None;
        }
        if self.separate_source() {
            ui.label(tr("Playback source"));
            let before = self.source;
            if choices.sources.iter().any(|p| Some(p.0) != self.output) {
                choose(ui, "source", list, &mut self.source, |k| {
                    let (_, n) = choices
                        .sources
                        .iter()
                        .find(|p| p.0 == k && Some(k) != self.output)?;
                    Some(format!("{}  —  {}", channel_label(*n), list.label(k)))
                });
            } else {
                caption(ui, tr("Connect another playback device."));
                #[cfg(target_os = "linux")]
                match choices.temporary {
                    system::TemporaryOutput::MissingTool => caption(
                        ui,
                        tr(
                            "To create a temporary 7.1 output, install the PipeWire command-line tools (pw-cat).",
                        ),
                    ),
                    system::TemporaryOutput::MissingSocket => caption(
                        ui,
                        tr("Check that PipeWire and pipewire-pulse are running together."),
                    ),
                    _ => {}
                }
                #[cfg(windows)]
                if list.available.len() > 1 {
                    caption(
                        ui,
                        tr(
                            "Choose a Windows source format with assigned speaker positions. Unlabeled multichannel audio cannot be mapped to surround speakers.",
                        ),
                    );
                }
            }
            if before != self.source {
                self.take_default = false;
            }
            if choices
                .sources
                .iter()
                .any(|&(key, n)| Some(key) == self.source && n == 2)
            {
                caption(
                    ui,
                    tr(
                        "This source is set to stereo. For 5.1 or 7.1, choose a multichannel source.",
                    ),
                );
            }
            #[cfg(target_os = "macos")]
            self.show_loopback_order(ui);
        }
        #[cfg(target_os = "macos")]
        {
            let endpoint = if self.direct() {
                self.output
            } else {
                self.source
            };
            self.players.show(ui, endpoint, &choices.player_sources);
            if self.players.scoped {
                self.take_default = false;
            }
            if !self.direct
                && self.players.selected_name().is_some()
                && self
                    .output
                    .is_some_and(|key| choices.redirect_targets.contains(&key))
            {
                ui.checkbox(
                    &mut self.players.redirect,
                    tr("Redirect this app to headphones only"),
                );
                if self.players.redirect {
                    self.redirect_warning(ui);
                }
            }
            if self.direct {
                if self.players.scoped {
                    caption(
                        ui,
                        tr("Only the selected app is processed. Other audio plays normally."),
                    );
                } else {
                    caption(
                        ui,
                        tr(
                            "Play audio before starting. This replaces direct playback on this output, including alerts, until stopped. Includes a short delay. Use a separate source for discrete 7.1.",
                        ),
                    );
                }
                self.volume_warning(ui);
            }
        }
    }
    #[cfg(target_os = "macos")]
    fn redirect_warning(&self, ui: &mut Ui) {
        caption(
            ui,
            tr(
                "The original output plays during startup and if routing stops. Lower the volume on both devices first.",
            ),
        );
    }
    #[cfg(target_os = "macos")]
    fn volume_warning(&self, ui: &mut Ui) {
        caption(
            ui,
            tr(
                "Lower the system volume first. Starting, stopping or a failure can restore playback at system volume.",
            ),
        );
        if self.settings.volume == 100 {
            caption(
                ui,
                tr(
                    "At full app volume, playback after a long pause may resume at system volume before processing.",
                ),
            );
        }
    }

    // Keep Stop above the fold. Endpoint lists are snapshots, and do not
    // become live device selectors during a session.
    fn running(&mut self, ui: &mut Ui) {
        let Some(session) = &self.playback else {
            return;
        };
        let testing = session.testing();
        let label = if self.stopping {
            tr("Stopping…")
        } else if !session.opened() {
            tr("Opening…")
        } else if !testing && session.channels() == 0 {
            tr("Waiting for audio…")
        } else if testing {
            tr("Channel test")
        } else {
            tr("Surround playback")
        };
        ui.horizontal_wrapped(|ui| {
            ui.colored_label(GREEN, label);
            if ui
                .add_enabled(!self.stopping, Button::new(tr("Stop")))
                .clicked()
            {
                self.stop();
            }
        });
        let Some(devices) = &self.choices else { return };
        if let Some(output) = self.output {
            ui.add(Label::new(trf!("Playing through {0}", devices.outputs.label(output))).wrap());
        }
        if testing {
            return;
        }
        if !self.direct()
            && let Some(source) = self.source
        {
            caption(
                ui,
                format!(
                    "{} · {}",
                    tr("Playback source"),
                    devices.outputs.label(source)
                ),
            );
        }
        #[cfg(target_os = "macos")]
        {
            self.show_loopback_order(ui);
            if let Some(name) = self.players.selected_name() {
                caption(ui, format!("{} · {name}", tr("App audio")));
            }
            if self.direct() {
                self.volume_warning(ui);
            } else if self.players.redirect {
                self.redirect_warning(ui);
            }
        }
    }
    fn selection(&self) -> Option<Selection> {
        let choices = self.choices.as_ref()?;
        let output = self.output?;
        if !choices.output_allowed(output) {
            return None;
        }
        #[cfg(target_os = "macos")]
        if self.direct() && !choices.direct.contains(&output) {
            return None;
        }
        if self.separate_source()
            && self
                .source
                .is_none_or(|key| !choices.sources.iter().any(|d| d.0 == key))
        {
            return None;
        }
        let choice = Selection {
            source: if self.direct() {
                Some(output)
            } else {
                self.source
            },
            output,
            take_default: self.take_default.then_some(choices.outputs.active),
            #[cfg(target_os = "macos")]
            direct_stereo: self.direct(),
            #[cfg(target_os = "macos")]
            loopback: self.loopback(),
        };
        #[cfg(target_os = "macos")]
        if !self.players.valid(choice.source)
            || (self.players.scoped && (self.take_default || choice.loopback.is_some()))
            || (self.players.redirect && (!self.players.scoped || self.direct))
        {
            return None;
        }
        choice.valid(&choices.outputs).then_some(choice)
    }
    fn may_switch_default(&self) -> bool {
        #[cfg(target_os = "macos")]
        if self.players.scoped {
            return false;
        }
        !self.direct()
    }
    fn start(&mut self, choice: Selection) {
        #[cfg(target_os = "macos")]
        let opened = self.players.start(choice, self.settings);
        #[cfg(not(target_os = "macos"))]
        let opened = Playback::start(choice, self.settings);
        self.begin(opened);
    }
    fn begin(&mut self, playback: anyhow::Result<Playback>) {
        self.error = None;
        self.failed_exit = false;
        match playback {
            Ok(session) => {
                if session.testing() && session.solo().is_none() {
                    self.setup.sweep(self.output, session.heights());
                }
                self.playback = Some(session);
            }
            Err(e) => self.finish(Err(e)),
        }
    }
}

impl App {
    pub(super) fn audio_source_settings(&mut self, ui: &mut Ui) {
        let busy =
            self.mixer.session.is_some() || self.surround.is_some() || self.processing_apps();
        let state = &mut self.audio_route;
        let mut guide = None;
        compact_card(ui, |ui| {
            guide = setup_heading(ui, tr("System audio"), "system-audio");
            caption(
                ui,
                tr(
                    "Play games, movies and browser audio through headphones. Processing runs locally until you stop it or quit UnSynapsed.",
                ),
            );
            if state.active() {
                state.running(ui);
                return;
            }
            ui.add_enabled_ui(state.scan.is_none(), |ui| state.select_devices(ui));
            #[cfg(target_os = "linux")]
            if state.choices.is_some() {
                let help = if state.separate_source() {
                    tr(
                        "Choose another output as the source. It stays audible. Start at low volume. If stereo sounds louder, check for upmixing in the player or system mixer. No audio is saved.",
                    )
                } else {
                    tr(
                        "Start to create a temporary 7.1 output on PipeWire. Select it in your player or use it as the system default.",
                    )
                };
                caption(ui, help);
            }
            #[cfg(windows)]
            caption(
                ui,
                tr(
                    "Choose a separate playback device or virtual cable as the source. Set it to 7.1 in Windows for eight channels. The original output stays audible.",
                ),
            );
            #[cfg(windows)]
            caption(
                ui,
                tr(
                    "All audio on this output can be heard, including playback from other signed-in users.",
                ),
            );
            #[cfg(target_os = "macos")]
            if !state.direct() && !state.players.redirect {
                let help = if state.source.is_none() || state.loopback().is_some() {
                    tr(
                        "On macOS 14.2 or later, choose a separate output or an installed BlackHole 16ch loopback. Check the speaker assignments in Audio MIDI Setup. A physical source stays audible.",
                    )
                } else {
                    tr(
                        "Choose another output as the source. It stays audible. Start at low volume. If stereo sounds louder, check for upmixing in the player or system mixer. No audio is saved.",
                    )
                };
                caption(ui, help);
            }
            if state.choices.is_some() {
                let ready = state.selection().is_some();
                if state.may_switch_default() {
                    ui.add_enabled(
                        ready,
                        Checkbox::new(
                            &mut state.take_default,
                            tr("Use as the system default until stopped"),
                        ),
                    );
                }
                if state.take_default {
                    caption(
                        ui,
                        tr(
                            "Apps using the system default may need to reopen. Stop restores the previous output unless you switch it yourself.",
                        ),
                    );
                    caption(
                        ui,
                        tr(
                            "If UnSynapsed closes unexpectedly, choose your previous output in system sound settings.",
                        ),
                    );
                }
                if busy {
                    caption(ui, tr("Stop the other playback or mic preview first."));
                }
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .add_enabled(!busy && ready, Button::new(tr("Start")))
                        .clicked()
                        && let Some(choice) = state.selection()
                    {
                        state.start(choice);
                    }
                    if ui
                        .add_enabled(
                            !busy && state.output.is_some(),
                            Button::new(if state.height_source() {
                                tr("Test 7.1.4")
                            } else {
                                tr("Test 7.1")
                            }),
                        )
                        .clicked()
                        && let Some(output) = state.output
                    {
                        state.begin(if state.height_source() {
                            Playback::test_heights(output, state.settings)
                        } else {
                            Playback::test(output, state.settings)
                        });
                    }
                });
                caption(
                    ui,
                    if state.height_source() {
                        tr(
                            "Test 7.1.4 plays twelve short sounds on the selected headphones without changing your system output.",
                        )
                    } else {
                        tr(
                            "Test 7.1 plays eight short sounds on the selected headphones without changing your system output.",
                        )
                    },
                );
            }
            if let Some(error) = &state.error {
                ui.label(notice(error));
            }
        });
        if let Some(url) = guide {
            self.open_website(url);
        }
    }
    #[cfg(any(windows, target_os = "linux"))]
    pub(super) fn audio_app_settings(&mut self, ui: &mut Ui) {
        let state = &mut self.audio_route;
        #[cfg(windows)]
        compact_card(ui, |ui| {
            let source = state.source.filter(|_| {
                state.setup.show
                    && !state.stopping
                    && state
                        .playback
                        .as_ref()
                        .is_some_and(|s| s.opened() && !s.testing())
            });
            state.apps.show(ui, source);
        });
        #[cfg(target_os = "linux")]
        if let Some(session) = &state.playback
            && session.opened()
            && !session.testing()
            && session.streams().available()
            && !state.stopping
        {
            compact_card(ui, |ui| controls::streams(ui, session));
        }
    }
    #[cfg(windows)]
    pub(super) fn audio_input_channels(&mut self, ui: &mut Ui) {
        let state = &mut self.audio_route;
        compact_card(ui, |ui| {
            state.check_setup(ui);
            controls::meter(ui, state);
        });
    }
    pub(super) fn audio_processing_settings(&mut self, ui: &mut Ui) {
        let busy =
            self.mixer.session.is_some() || self.surround.is_some() || self.processing_apps();
        let state = &mut self.audio_route;
        let original = state.settings;
        let can_test =
            !busy && !state.active() && state.choices.is_some() && state.output.is_some();
        let heights = state.height_source();
        let requested = controls::sound(
            ui,
            &mut state.settings,
            &mut state.speaker,
            &state.levels,
            heights,
            can_test,
        );
        #[cfg(not(windows))]
        compact_card(ui, |ui| {
            state.check_setup(ui);
            controls::meter(ui, state);
        });
        controls::enhancement(ui, &mut state.settings);
        if let Some(channel) = requested
            && let Some(output) = state.output
        {
            state.begin(Playback::test_channel(output, state.settings, channel));
        }
        if state.settings != original {
            state.setup.invalidate_test();
            state.dirty = true;
            if let Some(s) = &state.playback {
                s.update(state.settings);
            }
        }
        if state.failed_save && command(ui, tr("Retry save")).clicked() {
            state.dirty = true;
        }
    }
}

fn channel_label(n: u16) -> String {
    // This is the endpoint's mix format, not a guess at the playing track.
    // In particular a six-channel layout need not include an LFE channel.
    if n == 2 {
        tr("Stereo").to_owned()
    } else if n == 12 {
        "7.1.4 PCM".to_owned()
    } else {
        trf!("Source channels · {0}", n)
    }
}

fn choose(
    ui: &mut Ui,
    id: &str,
    list: &List,
    current: &mut Option<Key>,
    label: impl Fn(Key) -> Option<String>,
) {
    let selected = current
        .and_then(&label)
        .unwrap_or_else(|| tr("Select a device").to_owned());
    ComboBox::from_id_salt(("system-audio", id))
        .width(ui.available_width())
        .truncate()
        .selected_text(selected.as_str())
        .show_ui(ui, |ui| {
            for output in &list.available {
                if let Some(text) = label(output.key) {
                    ui.selectable_value(current, Some(output.key), text.as_str())
                        .on_hover_text(text);
                }
            }
        })
        .response
        .on_hover_text(selected);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::levels::outputs::Output;

    fn choices() -> Choices {
        let entry = |i: u8| Output {
            key: [i; 32],
            label: "Audio".into(),
            pid: None,
            blade: None,
        };
        Choices {
            outputs: List {
                available: vec![entry(1), entry(2)],
                active: [1; 32],
            },
            sources: vec![([2; 32], 8)],
            #[cfg(target_os = "linux")]
            temporary: system::TemporaryOutput::Available,
            #[cfg(target_os = "macos")]
            direct: vec![[1; 32]],
            #[cfg(target_os = "macos")]
            player_sources: vec![[1; 32], [2; 32]],
            #[cfg(target_os = "macos")]
            loopback: None,
            redirect_targets: vec![[1; 32]],
        }
    }

    #[test]
    fn setup_guide_never_opens_devices_or_saves_a_listening_confirmation() {
        let mut state = State::default();
        let ctx = Context::default();
        assert!(!state.setup.show);
        state.setup.show = true;
        for ready in [false, true] {
            if ready {
                state.accept(choices());
                state.source = Some([2; 32]);
                state.output = Some([1; 32]);
                state.setup.sweep(state.output, false);
                state.setup.finish(true, false);
            }
            let frame = crate::ui::offscreen_frame(&ctx, Default::default(), |ui| {
                ui.set_width(285.);
                state.check_setup(ui);
            });
            assert!(!frame.shapes.is_empty());
            assert!(state.scan.is_none() && !state.active() && !state.take_default);
            assert!(state.take_changes().is_none());
            assert!(state.setup.clients.checked.is_none());
        }
    }

    #[test]
    fn height_controls_require_a_current_declared_twelve_channel_source() {
        let mut state = State {
            source: Some([2; 32]),
            output: Some([1; 32]),
            ..Default::default()
        };
        #[cfg(target_os = "linux")]
        {
            state.existing = true;
        }
        let mut choices = choices();
        choices.sources[0].1 = 12;
        state.accept(choices);
        assert!(state.height_source());
        assert_eq!(channel_label(12), "7.1.4 PCM");
        let ctx = Context::default();
        state.speaker.upper = true;
        state.speaker.selected = 10;
        for channels in [12, 8, 6, 2] {
            state.choices.as_mut().unwrap().sources[0].1 = channels;
            let heights = state.height_source();
            assert_eq!(heights, channels == 12);
            let frame = crate::ui::offscreen_frame(&ctx, Default::default(), |ui| {
                ui.set_width(300.);
                controls::meter(ui, &state);
                assert_eq!(
                    controls::sound(
                        ui,
                        &mut state.settings,
                        &mut state.speaker,
                        &state.levels,
                        heights,
                        true
                    ),
                    None
                );
            });
            assert!(!frame.shapes.is_empty());
            assert_eq!(state.speaker.upper, heights);
        }
        assert!(state.speaker.selected < 7);
        assert!(!state.active() && !state.take_default);
    }

    #[test]
    fn an_unverified_output_cannot_be_selected_as_headphones() {
        let mut state = State {
            output: Some([2; 32]),
            ..Default::default()
        };
        state.accept(choices());
        assert_eq!(state.output, None);
        let mut changed = choices();
        changed.redirect_targets.clear();
        state.accept(changed);
        state.output = Some([1; 32]);
        state.source = Some([2; 32]);
        assert!(state.selection().is_none());
    }

    #[test]
    fn a_reopened_app_prefills_devices_only_on_request_and_restores_no_grants() {
        let mut state = State::default();
        state.accept(choices());
        state.output = Some([1; 32]);
        state.source = Some([2; 32]);
        state.take_default = true;
        state.remember_open_devices();
        let saved = serde_json::to_string(&state.take_changes().unwrap()).unwrap();
        for token in ["Audio", "take_default", "player", "direct", "redirect"] {
            assert!(!saved.contains(token), "{token}");
        }
        let prefs: Preferences = serde_json::from_str(&saved).unwrap();
        assert!(prefs.valid());
        let mut next = State::default();
        next.sync(prefs);
        assert!(next.scan.is_none() && !next.active() && next.selection().is_none());
        next.accept(choices());
        let selection = next.selection().unwrap();
        assert_eq!(selection.output, [1; 32]);
        assert_eq!(selection.source, Some([2; 32]));
        assert!(!next.direct() && selection.take_default.is_none() && !next.active());
        let mut changed = choices();
        changed.sources.clear();
        next.accept(changed);
        assert!(next.selection().is_none());
        next.accept(choices());
        assert!(next.selection().is_none());
        assert!(next.take_changes().is_none());
    }

    #[test]
    fn a_label_match_or_malformed_preference_cannot_choose_a_route() {
        let mut replacement = State::default();
        let mut settings = Preferences {
            devices: Some(Devices {
                source: Some([2; 32]),
                output: [3; 32],
            }),
            ..Default::default()
        };
        assert!(settings.valid());
        replacement.sync(settings);
        replacement.accept(choices());
        assert!(replacement.output.is_none() && replacement.selection().is_none());
        settings.devices.as_mut().unwrap().output = [2; 32];
        assert!(!settings.valid());
        settings.devices.as_mut().unwrap().output = [0; 32];
        assert!(!settings.valid());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn loopback_order_follows_the_selected_source_and_the_latest_scan() {
        let order_visible = |state: &mut State, expected: &str| {
            let frame = crate::ui::offscreen_frame(&Context::default(), Default::default(), |ui| {
                state.select_devices(ui)
            });
            frame.shapes.iter().any(|shape| {
                matches!(&shape.shape, Shape::Text(t) if t.galley.text().contains(expected))
            })
        };
        let mut state = State::default();
        let mut manual = choices();
        let standard = "1 FL · 2 FR · 3 C · 4 LFE · 5 BL · 6 BR · 7 SL · 8 SR";
        let manual_order = system::Loopback {
            lanes: [1, 2, 3, 4, 5, 6, 7, 8, 0, 0, 0, 0],
            manual: true,
        };
        manual.loopback = Some(([2; 32], manual_order));
        state.accept(manual);
        assert!(state.loopback().is_none());
        assert!(!order_visible(&mut state, standard));
        state.output = Some([1; 32]);
        state.source = Some([2; 32]);
        assert!(order_visible(&mut state, standard));
        assert_eq!(state.selection().unwrap().loopback, Some(manual_order));
        state.remember_open_devices();
        let saved = serde_json::to_string(&state.take_changes().unwrap()).unwrap();
        assert!(!saved.contains("loopback"));
        state.direct = true;
        assert!(!order_visible(&mut state, standard));
        assert!(state.selection().unwrap().loopback.is_none());
        let mut named = choices();
        let factory = system::Loopback {
            lanes: [1, 2, 3, 4, 5, 6, 10, 11, 0, 0, 0, 0],
            manual: false,
        };
        named.loopback = Some(([2; 32], factory));
        state.accept(named);
        assert!(!order_visible(&mut state, standard));
        assert!(order_visible(&mut state, "10 SL · 11 SR"));
        assert_eq!(state.selection().unwrap().loopback, Some(factory));
        state.accept(choices());
        assert_eq!(state.source, Some([2; 32]));
        assert!(!order_visible(&mut state, standard));
        assert!(state.selection().unwrap().loopback.is_none());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_mac_player_session_cannot_be_recalled_as_a_global_tap() {
        let mut state = State::default();
        state.accept(choices());
        state.output = Some([1; 32]);
        state.source = Some([2; 32]);
        state.players.scoped = true;
        state.remember_open_devices();
        let mut next = State::default();
        next.sync(state.take_changes().unwrap());
        next.accept(choices());
        assert!(next.output.is_some() && next.source.is_none());
        assert!(next.selection().is_none() && !next.direct());
    }

    #[test]
    fn refreshed_endpoints_need_new_consent_and_never_select_by_label() {
        let mut state = State::default();
        state.accept(choices());
        assert!(state.selection().is_none());
        state.output = Some([1; 32]);
        if !cfg!(target_os = "linux") {
            state.source = Some([2; 32]);
        }
        state.take_default = true;
        assert!(state.selection().unwrap().take_default.is_some());
        state.accept(choices());
        assert!(state.selection().unwrap().take_default.is_none());
        #[cfg(target_os = "macos")]
        {
            state.direct = true;
            assert!(state.selection().unwrap().direct_stereo);
            state.accept(choices());
            assert!(!state.selection().unwrap().direct_stereo);
        }
        let mut changed = choices();
        changed.outputs.available.remove(0);
        state.accept(changed);
        assert!(state.output.is_none());
        assert!(state.selection().is_none());
        assert!(!state.active());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn an_explicit_linux_source_cannot_fall_back_to_a_virtual_sink() {
        let mut s = State::default();
        s.accept(choices());
        s.output = Some([1; 32]);
        s.existing = true;
        assert!(s.selection().is_none());
        s.source = Some([2; 32]);
        assert_eq!(s.selection().unwrap().source, s.source);
        assert!(s.may_switch_default());
        assert!(s.selection().unwrap().take_default.is_none());
        s.take_default = true;
        assert_eq!(s.selection().unwrap().take_default, Some([1; 32]));
        let mut fresh = choices();
        fresh.sources.clear();
        s.accept(fresh);
        assert!(!s.take_default);
        assert!(s.selection().is_none());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn only_an_unavailable_pipewire_route_needs_the_pw_cat_hint() {
        use system::TemporaryOutput::*;
        let hint_visible = |temporary, has_monitor: bool| {
            let mut state = State {
                output: Some([1; 32]),
                ..Default::default()
            };
            let mut devices = choices();
            devices.temporary = temporary;
            if !has_monitor {
                devices.sources = vec![([1; 32], 2)];
            }
            state.accept(devices);
            let frame = crate::ui::offscreen_frame(&Context::default(), Default::default(), |ui| {
                state.select_devices(ui)
            });
            frame.shapes.iter().any(|shape| {
                matches!(&shape.shape, Shape::Text(t) if t.galley.text().contains("pw-cat"))
            })
        };
        assert!(hint_visible(MissingTool, false));
        assert!(!hint_visible(MissingTool, true));
        assert!(!hint_visible(MissingSocket, false));
        assert!(!hint_visible(Unsupported, false));
        assert!(!hint_visible(Available, false));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn without_a_temporary_output_require_a_source_and_never_remember_default_consent() {
        use system::TemporaryOutput::*;
        for temporary in [Unsupported, MissingTool, MissingSocket] {
            let mut s = State::default();
            let mut pulse = choices();
            pulse.temporary = temporary;
            s.accept(pulse);
            s.output = Some([1; 32]);
            assert!(s.separate_source() && s.selection().is_none());
            s.source = Some([2; 32]);
            assert_eq!(s.selection().unwrap().source, s.source);
            s.take_default = true;
            s.finish(Ok(()));
            assert!(s.selection().unwrap().take_default.is_none());
            assert_eq!(s.selection().unwrap().source, s.source);
        }
    }

    #[test]
    fn restoring_outside_settings_requires_acknowledgment_even_before_a_later_exit() {
        let ctx = Context::default();
        let mut state = State::default();
        state.finish(Err(anyhow::anyhow!("Audio devices changed.")));
        assert!(state.take_recovery_notice(true).is_none());
        assert_eq!(state.stop_for_exit(&ctx), Some(true));
        state.finish(Err(
            anyhow::anyhow!("Speaker disconnected").context(system::RestoreError::OUTPUT)
        ));
        assert!(state.recovery_pending);
        assert_eq!(state.take_recovery_notice(true), Some(RECOVERY_MESSAGE));
        for _ in 0..2 {
            assert!(state.take_recovery_notice(true).is_none());
            assert!(state.exit_unconfirmed());
            assert_eq!(state.stop_for_exit(&ctx), Some(false));
            state.cancel_exit();
        }
        state.recovery_pending = false;
        assert_eq!(state.stop_for_exit(&ctx), Some(true));
        state.finish(Err(system::RestoreError::OUTPUT.into()));
        assert!(state.take_recovery_notice(false).is_none());
        assert!(state.take_recovery_notice(true).is_none());
        assert!(state.exit_unconfirmed());
    }

    #[test]
    fn a_failed_exit_cannot_silently_turn_into_success_on_the_next_frame() {
        let mut state = State {
            failed_exit: true,
            ..Default::default()
        };
        for _ in 0..2 {
            assert_eq!(state.stop_for_exit(&Context::default()), Some(false));
            assert!(state.exit_unconfirmed());
        }
        state.cancel_exit();
        assert_eq!(state.stop_for_exit(&Context::default()), Some(true));
    }
}
