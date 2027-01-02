use crate::{
    bindings::*,
    device::{Area as Section, Snapshot},
    i18n::{Language, input_caption, notice, tr, trf},
    model::*,
    recorder::Recorder,
    worker::{Job, Reply, RequestId, Worker},
};
use eframe::egui::*;
use product_page::input_location;
use std::time::Duration;
mod art;
mod assignment;
mod audio_route;
mod automatic;
mod automatic_audio;
mod boards;
mod catalog_replies;
mod characters;
mod confirmation;
mod control_target;
mod cooler;
mod customize;
mod desktop;
mod device_pages;
mod discovery;
mod dpi_specs;
mod file_browser;
mod focus;
mod game_keys;
mod game_lighting;
mod games;
mod guides;
pub(crate) mod hardware;
mod imports;
mod keyboard;
mod levels;
mod macro_replies;
mod macros;
mod matcher;
mod mixer;
mod mouse_replies;
mod navigation;
mod notifications;
mod onboard;
mod photos;
mod pixels;
mod plates;
mod polling_edit;
mod ports;
mod preset;
pub(crate) mod product_page;
#[cfg(target_os = "linux")]
mod raptors;
mod reconnect;
mod report;
use navigation::Screen;
mod firmware;
mod profiles;
mod regions;
mod resume;
mod save_feedback;
mod sensitivity;
mod shortcuts;
mod speakers;
mod studio;
mod style;
mod switching;
mod sync;
#[cfg(test)]
mod test_input;
mod units;
mod updates;
#[cfg(target_os = "linux")]
mod wayland;
mod welcome;
mod window;
mod wireless;
pub use art::icon;
pub(crate) use desktop::{DesktopStartup, ImportTarget};
use style::*;
pub(crate) use units::Window;

/// Run a frame without a renderer. egui requires texture uploads to be
/// consumed or explicitly discarded, even when only inspecting geometry.
pub(crate) fn offscreen_frame(
    ctx: &Context,
    input: RawInput,
    draw: impl FnMut(&mut Ui),
) -> FullOutput {
    let mut frame = ctx.run_ui(input, draw);
    frame.textures_delta.clear();
    frame
}

const FX: [&str; 11] = [
    "Off",
    "Static",
    "Breathing",
    "Spectrum",
    "Wave",
    "Reactive",
    "Dual breathing",
    "Battery Level",
    "Fire",
    "Tidal",
    "Audio Meter",
];
fn choice(ui: &mut Ui, id: &str, options: &[(u16, &str)], v: &mut u16) {
    ComboBox::from_id_salt(id)
        .selected_text(tr(options
            .iter()
            .find(|o| o.0 == *v)
            .map_or("Select", |o| o.1)))
        .show_ui(ui, |ui| {
            for &(x, t) in options {
                ui.selectable_value(v, x, tr(t));
            }
        });
}
fn onboard_macro_name(snap: &Snapshot, id: u16) -> String {
    match snap.display_name(id) {
        None => tr("Macro • name unavailable").into(),
        Some(name) if snap.needs_macro_slot(name) => trf!("{0} (slot {1})", name, id),
        Some(name) => name.clone(),
    }
}

/// Keep macro names and physical key legends opaque, even when they happen to
/// match a translated UI label such as Save, Home or Delete.
fn action_text(report: &[u8; 7], name: impl Fn(u16) -> String) -> String {
    use ActionKind::*;
    let id = u16::from_be_bytes([report[2], report[3]]);
    match ActionKind::from_report(report) {
        Some(MacroHeld) => trf!("{0} · held", name(id)),
        Some(MacroToggle) => trf!("{0} · toggle", name(id)),
        Some(MacroRepeat | Shortcut | TurboKey) => describe(report, name),
        _ => notice(describe(report, name)),
    }
}

fn key_menu(ui: &mut Ui, v: &mut u16) {
    ComboBox::from_id_salt("key")
        .selected_text(key_name(*v as u8))
        .width(204.)
        .show_ui(ui, |ui| {
            for (base, choices) in [(4, KEYS), (224, MODS)] {
                for (i, s) in choices.iter().enumerate() {
                    let key = base + i as u16;
                    ui.selectable_value(v, key, *s);
                }
            }
        });
}
fn hz_menu(ui: &mut Ui, id: &str, v: &mut u16, rates: &[u16]) {
    ComboBox::from_id_salt(id)
        .selected_text(format!("{v} Hz"))
        .show_ui(ui, |ui| {
            for &rate in rates {
                ui.selectable_value(v, rate, format!("{rate} Hz"));
            }
        });
}
pub struct App {
    devices: units::Navigation,
    tray: Option<crate::tray::Tray>,
    notices: notifications::State,
    temperatures: crate::catalog::system::cooling::TemperatureHistory,
    exit_after_io: bool,
    finishing_exit: bool,
    close_after_edits: bool,
    closing: bool,
    startup: window::Startup,
    updates: updates::State,
    firmware: firmware::State,
    // Stop local input and restore temporary wheel modes before Worker::drop.
    game_keys: game_keys::State,
    turns: Vec<crate::catalog::turn::Rule>,
    pending_turn: Option<crate::catalog::turn::Pending>,
    mixer: mixer::State,
    automatic_audio: automatic_audio::State,
    surround: Option<crate::catalog::levels::surround::Session>,
    audio_route: audio_route::State,
    game_lights: game_lighting::State,
    app_audio: std::collections::BTreeMap<crate::catalog::levels::Flow, levels::AppSession>,
    #[cfg(any(windows, target_os = "macos"))]
    audio_cables: product_page::settings::CablePicker,
    playback: std::collections::BTreeMap<u16, crate::catalog::onboard::local::Session>,
    mouse_shifts: product_page::MouseShifts,
    playback_errors: std::collections::BTreeMap<u16, (String, String)>,
    wake: crate::wake::Wake,
    worker: Worker,
    writes: automatic::Writes,
    polling_edits: polling_edit::Queue,
    switching: switching::State,
    resume: resume::State,
    studio: studio::State,
    shortcuts: shortcuts::State,
    games: games::State,
    profile_edits: automatic::ProfileEdits,
    remembered: automatic::remember::State,
    welcome: Option<welcome::Welcome>,
    imports: imports::Imports,
    pair: wireless::PairDialog,
    dock_light: Option<(crate::catalog::units::Unit, crate::device::DockLight, Light)>,
    wifi: wireless::WifiDialog,
    artwork: art::Artwork,
    desk: desktop::Desktop,
    hardware: hardware::Browser,
    report: report::State,
    reconnect: reconnect::State,
    saves: save_feedback::State,
    product: product_page::Page,
    photos: photos::Photos,
    tops: photos::Photos,
    boards: photos::Photos,
    illustrations: photos::Photos,
    sides: photos::Photos,
    pid: u16,
    online: bool,
    pending: Option<RequestId>,
    scan: Option<RequestId>,
    connect_after_scan: bool,
    stopped: bool,
    msg: String,
    notice: String,
    page: Screen,
    snap: Snapshot,
    verified_keys: sync::VerifiedKeys,
    p: Profile,
    save_as: std::collections::BTreeMap<Target, String>,
    library: Library,
    load_error: Option<String>,
    zone: u8,
    plate: usize,
    emote_stream: std::sync::Weak<crate::chroma::GameLink>,
    freyja: crate::catalog::freyja::Playback,
    game_haptics: hardware::game_haptics::Panel,
    wheel_monitor: Option<u16>,
    shift: bool,
    selected: u8,
    action: Binding,
    local_macro: Option<String>,
    seq: Sequence,
    recorder: Option<Recorder>,
    editor: macros::Editor,
    onboard: Option<onboard::Dialog>,
    following_slot: bool,
    preview_mouse: bool,
    confirmation: Option<Job>,
    profile_menu: profiles::menu::State,
    profile_name: Option<profiles::names::Dialog>,
    profile_removal: Option<(profiles::Group, String)>,
}
impl App {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        install: std::sync::mpsc::Sender<crate::update::Staged>,
        rollback: bool,
        restart: bool,
        desktop: DesktopStartup,
    ) -> Self {
        let ctx = &cc.egui_ctx;
        let mut a = Self::workspace(ctx);
        if restart {
            a.startup = window::Startup::AwaitFrame;
        }
        a.detect_devices();
        a.set_library(Library::load(route(a.pid).model));
        a.desk.dock = a.live_profile(Target::Dock);
        a.restore_profiles();
        if a.init_desktop(desktop) {
            a.initial_language(Language::detect).activate();
        }
        a.first_macro();
        configure(ctx);
        a.tray = crate::tray::Tray::new(cc);
        if !restart && !rollback && a.tray.is_some() && a.start_in_tray() {
            a.startup = window::Startup::ToTray(None);
        }
        a.updates.install = Some(install);
        if rollback {
            a.info("The update could not start. UnSynapsed restored the previous version.");
        }
        a
    }
    fn poll_temperatures(&mut self, ctx: &Context) {
        ctx.request_repaint_after(self.temperatures.poll(&self.wake));
    }

    fn workspace(ctx: &Context) -> Self {
        Self::with_art(ctx, art::Artwork::load(ctx))
    }
    fn with_art(ctx: &Context, artwork: art::Artwork) -> Self {
        let wake = Self::repaint(ctx);
        let worker = Worker::start(wake.clone());
        Self::from_parts(artwork, wake, worker)
    }

    // Build the editor around its simulated queues from the start. Creating
    // and immediately dropping a real worker adds an idle thread per fixture.
    #[cfg(test)]
    fn scripted(ctx: &Context) -> (Self, crate::worker::script::Script) {
        let (worker, script) = Worker::scripted();
        let app = Self::from_parts(art::Artwork::load(ctx), Self::repaint(ctx), worker);
        (app, script)
    }

    fn repaint(ctx: &Context) -> crate::wake::Wake {
        // Polling games and shortcuts shares one repaint callback per app.
        let repaint = ctx.clone();
        crate::wake::Wake::new(move || repaint.request_repaint())
    }

    fn from_parts(artwork: art::Artwork, wake: crate::wake::Wake, worker: Worker) -> Self {
        Self {
            devices: Default::default(),
            mixer: Default::default(),
            automatic_audio: Default::default(),
            surround: None,
            audio_route: Default::default(),
            game_lights: Default::default(),
            app_audio: Default::default(),
            #[cfg(any(windows, target_os = "macos"))]
            audio_cables: Default::default(),
            playback: Default::default(),
            mouse_shifts: Default::default(),
            playback_errors: Default::default(),
            tray: None,
            notices: Default::default(),
            temperatures: Default::default(),
            exit_after_io: false,
            finishing_exit: false,
            close_after_edits: false,
            closing: false,
            startup: window::Startup::Normal,
            updates: Default::default(),
            firmware: Default::default(),
            worker,
            wake,
            writes: Default::default(),
            polling_edits: Default::default(),
            switching: Default::default(),
            resume: Default::default(),
            studio: Default::default(),
            shortcuts: Default::default(),
            games: Default::default(),
            game_keys: Default::default(),
            turns: Vec::new(),
            pending_turn: None,
            profile_edits: Default::default(),
            remembered: Default::default(),
            welcome: None,
            imports: Default::default(),
            pair: Default::default(),
            dock_light: None,
            wifi: Default::default(),
            artwork,
            desk: desktop::Desktop::default(),
            hardware: hardware::Browser::default(),
            report: Default::default(),
            reconnect: Default::default(),
            saves: Default::default(),
            product: product_page::Page::default(),
            photos: photos::Photos::products(),
            tops: photos::Photos::top(),
            boards: photos::Photos::boards(),
            illustrations: photos::Photos::guides(),
            sides: photos::Photos::sides(),
            pid: default_route().id,
            online: false,
            pending: None,
            scan: None,
            connect_after_scan: false,
            stopped: false,
            msg: "Reading the device…".into(),
            notice: String::new(),
            page: Screen::Dashboard,
            snap: Snapshot::default(),
            verified_keys: Default::default(),
            p: Profile::default(),
            save_as: Default::default(),
            library: Library::default(),
            load_error: None,
            zone: 4,
            plate: default_route().model.plates.len(),
            emote_stream: Default::default(),
            freyja: Default::default(),
            game_haptics: Default::default(),
            wheel_monitor: None,
            shift: false,
            selected: 2,
            action: Binding::default(),
            local_macro: None,
            seq: Sequence::default(),
            recorder: None,
            editor: macros::Editor::default(),
            onboard: None,
            following_slot: false,
            preview_mouse: false,
            confirmation: None,
            profile_menu: Default::default(),
            profile_name: None,
            profile_removal: None,
        }
    }
    fn set_library(&mut self, result: anyhow::Result<Library>) {
        // Permissions to intercept desktop keys never follow library data.
        self.stop_keyboard_blocks();
        self.stop_native_taps();
        self.macro_library_changed();
        match result {
            Ok(l) => {
                self.library = l;
                self.load_error = None
            }
            Err(e) => {
                self.load_error = Some(format!(
                    "Local library could not load. Saving disabled. {e:#}"
                ));
                self.library = Library::default()
            }
        }
        self.recheck_game_returns();
    }
    fn resolve_confirmation(&mut self, yes: bool) {
        if yes {
            self.recheck_saves();
        }
        if yes && self.hardware.inventory_failed() {
            return;
        }
        let Some(mut job) = self.confirmation.take() else {
            return;
        };
        if matches!(&job, Job::Polling(..)) && !self.take_rate_review(&job) && yes {
            self.info("The device, profile or connection changed. Review Smart Polling again.");
            return;
        }
        if !yes {
            if matches!(&job, Job::Button(..)) {
                self.resume.revision = None;
            }
            if let Job::Change(change) = job {
                self.cancel_live_change(change);
            }
            return;
        }
        if let Job::ControllerLed(request) = &mut job
            && !self.approve_controller_led(request)
        {
            return;
        }
        if let Job::ReturnXbox(request) = &mut job
            && !self.approve_xbox_return(request)
        {
            return;
        }
        if let Job::StoreButton(plan) = &mut job {
            plan.approve(&self.library);
        }
        if let Job::ActivateButtons(request) = &mut job {
            request.approve();
        }
        if let Job::PlayFire(review, token) = job {
            self.confirm_fire(review, token);
            return;
        }
        if let Job::QuickLighting(plan) = &mut job {
            plan.approve_review();
        }
        if !matches!(job, Job::Tracking(..)) || self.save_profile_tracking() {
            self.send(job);
        }
    }
    // Background links don't own a UI completion, but must pin the same
    // physical arrival as an interactive edit.
    fn submit(&mut self, job: Job) -> anyhow::Result<RequestId> {
        self.studio.yield_startup(&job);
        let arrival = match &job {
            Job::LightingRule(rule) => self.hardware.lighting_arrival(rule.pid),
            Job::Change(c) if c.control == crate::catalog::Control::SmartDimming => {
                self.hardware.smart_dimming_arrival(c.pid)
            }
            _ => job.arrival_pid().and_then(|pid| self.hardware.arrival(pid)),
        };
        #[cfg(windows)]
        if let Some(after) = self.hybrid_after(&job) {
            return self.worker.submit_after_hybrid(job, arrival, after);
        }
        self.worker.submit_on(job, arrival)
    }
    fn send(&mut self, job: Job) {
        if !matches!(job, Job::ControllerPulse(_))
            && job.arrival_pid() == Some(crate::catalog::gamepad::lighting::PID)
        {
            self.stop_controller_pulse();
        }
        // A new UI operation invalidates a held wheel gesture. Its own
        // request temporarily takes the gesture out of Shortcuts.
        self.stop_fly();
        // Auto-detect on an already open route is a read. Reopening it
        // tears down local settings and would also synthesize an arrival.
        if let Job::Open(pid) = &job
            && self.online
            && *pid == self.pid
            && self.snap.slot != 0
        {
            if self.ready() {
                self.read_assignments();
            }
            return;
        }
        if let Job::StoreButton(plan) = &job
            && (!plan.approved() || !self.current_button_store(plan))
        {
            self.info("The mouse, slot or assignment changed. Review this button again.");
            return;
        }
        if let Job::QuickLighting(plan) = &job
            && let Some(request) = plan.storage()
            && self.static_color_request(plan.pid).as_ref() != Some(request)
        {
            self.info("The device, profile or color changed. Review the color again.");
            return;
        }
        if let Job::Activate(ticket, _) = &job
            && (self.pending.is_some() || !self.current_activation(ticket))
        {
            self.info("The mouse, profile or macro changed. Select the profile again.");
            return;
        }
        if let Job::LiveButtons(request) = &job
            && (self.pending.is_some() || !self.current_plan(&request.plan))
        {
            self.info("The profile or mouse changed. Select the profile again.");
            return;
        }
        if let Job::ActivateButtons(request) = &job
            && !self.current_catalog_activation(request)
        {
            self.info("The profile changed. Select it again to review macro uploads.");
            return;
        }
        if job.writes_lighting()
            && (self.hardware.lighting_disabled
                || job
                    .lighting_pid(Some(route(self.pid).pid))
                    .is_some_and(|pid| self.hardware.lighting_opted_out(pid))
                || matches!(&job,Job::Scene(_,arrivals)|Job::StartupScene(_,arrivals,_)
                   if arrivals.values().any(|unit| self.hardware.lighting_excluded.contains(&unit.folder()))))
        {
            if matches!(
                job,
                Job::ReviewOnboard(_) | Job::StoreOnboard(_) | Job::Memory(_) | Job::Apply(..)
            ) {
                self.info("This profile includes lighting. Enable Manage device lighting in Settings → Lighting to write it, or change individual settings instead.");
            } else {
                self.msg = "Manage device lighting is off in Settings → Lighting.".into();
            }
            return;
        }
        if self.inactive_catalog_edit(&job) {
            self.info("This profile is a local preview. Activate its slot in Onboard profiles before changing live settings, or review a save to that slot.");
            return;
        }
        if self.mouse_preview()
            && !(self.live_mouse()
                && matches!(
                    &job,
                    Job::Tracking(..)
                        | Job::Edit(_, crate::device::EditTarget::Overlay(_), _, _, _)
                ))
            && (matches!(&job, Job::Tracking(..))
                || matches!(&job, Job::Apply(_, profile, _) | Job::Edit(_,_,_,profile,_) if profile.target == Target::Mouse))
        {
            self.info(if self.live_mouse() {
                "Local buttons and DPI are active. Use Onboard profiles to review changes to the stored settings."
            } else {
                "This is a local preview. Select the profile to activate it or use Onboard profiles to review a save."
            });
            return;
        }
        if let Job::Button(t, Some(edit), ..) = &job
            && edit.upload.is_some()
            && !self.current_button_upload(*t, edit)
        {
            self.resume.revision = None;
            self.info("The profile or macro changed. Review this assignment again.");
            return;
        }
        if let Job::Assign(request, _) = &job
            && !self.current_assignment(request)
        {
            self.info("The assignment or macro changed. Save the button again to write it.");
            return;
        }
        let browser = matches!(
            job,
            Job::Inspect(_)
                | Job::DefaultAudio(_)
                | Job::MicSource(_)
                | Job::SystemAudio(_)
                | Job::SampleRate(..)
                | Job::Switch(crate::worker::profiles::Switch { mouse: false, .. })
                | Job::Memory(_)
                | Job::SelectMap(..)
                | Job::CalibrateKeys(_)
                | Job::Actuation(_)
                | Job::PowerLight(_)
                | Job::Indicators(_)
                | Job::Cooling(_)
                | Job::Fans(_)
                | Job::Screen(_)
                | Job::LightingRule(_)
                | Job::Change(_)
                | Job::ManualRate(..)
                | Job::Controller(..)
                | Job::ReturnXbox(_)
                | Job::ControllerLed(_)
                | Job::ControllerPulse(_)
                | Job::Oled(_)
                | Job::Emote(_)
                | Job::Switchblade(..)
                | Job::Freyja(_)
                | Job::SampleSurface(_)
                | Job::ReviewStaticColor(_)
                | Job::ReviewHeadsetLighting(..)
                | Job::TestHeadsetColors(_)
                | Job::QuickLighting(_)
                | Job::Boss(_)
                | Job::Button(..)
                | Job::StoreButton(_)
                | Job::LiveButtons(_)
                | Job::ActivateButtons(_)
                | Job::Polling(..)
                | Job::ReviseRate(..)
                | Job::StopRate(..)
                | Job::Wheel(..)
        );
        if self.pending.is_some() || self.remembered_write(&job) {
            let message = "Another device operation is in progress. Try again after it finishes.";
            if browser {
                self.hardware.message = message.into()
            } else {
                self.msg = message.into()
            }
            return;
        }
        let sampling = matches!(job, Job::Controller(..));
        let paired_scan = matches!(job, Job::ScanBluetooth) && self.devices.current.is_none();
        let opened = matches!(job, Job::Open(_));
        let keys = matches!(job, Job::ReadKeys(..));
        let preparing = matches!(job, Job::PrepareDelete(_));
        let reviewing = matches!(job, Job::ReviewOnboard(_) | Job::ExportOnboard(..));
        let storing = matches!(job, Job::StoreOnboard(_));
        let scan = matches!(job, Job::Upload(..) | Job::ReadMacroStorage(_))
            || matches!(&job, Job::Apply(_, _, inputs) if !inputs.local.is_empty());
        let importing = matches!(job, Job::Import(_));
        let inspect = if let Job::Inspect(pid) = &job {
            Some(*pid)
        } else {
            None
        };
        #[cfg(windows)]
        let mut hybrid_request_pid = None;
        // The native main Gaming Mode control must never write its LED
        // while Hybrid is holding the temporary driver-mode lease.
        #[cfg(windows)]
        if let Job::Change(change) = &job
            && crate::catalog::gaming::hybrid::test_connection(change.pid)
            && matches!(
                change.control,
                crate::catalog::Control::GameMode { .. } | crate::catalog::Control::BladeGame
            )
        {
            if self.hybrid_transition_busy(change.pid) {
                self.info("Another device operation is in progress. Try again after it finishes.");
                return;
            }
            if self.hybrid_waiting_for_off(change.pid)
                && change.next != crate::catalog::Value::Toggle(false)
            {
                self.info("Switch Gaming Mode off to rearm Advanced Shortcut Control.");
                return;
            }
            if self.hybrid_change_relevant(change.pid) {
                if !self.stop_hybrid_before_change(change.pid, change.next) {
                    return;
                }
                hybrid_request_pid = Some(change.pid);
            }
        }
        // Confirmed reconnect settings can also include native Gaming Mode.
        // Release this exact arrival before sending that restore, then wait
        // for the existing acknowledgement/fresh-read transition.
        #[cfg(windows)]
        if let Job::RestoreSettings(request) = &job
            && request.touches_gaming_mode()
            && crate::catalog::gaming::hybrid::test_connection(request.unit.pid)
        {
            let pid = request.unit.pid;
            if self.hybrid_transition_busy(pid) || self.hybrid_waiting_for_off(pid) {
                self.info("Another device operation is in progress. Try again after it finishes.");
                return;
            }
            if self.game_keys.hybrid.active_unit() == Some(request.unit) {
                if !self.stop_hybrid_before_change(pid, crate::catalog::Value::Toggle(true)) {
                    return;
                }
                hybrid_request_pid = Some(pid);
            }
        }
        // A pending slot/profile switch must never run behind a live
        // Hybrid Guard. Release before submitting the profile operation.
        #[cfg(windows)]
        if let Some(pid) = job.hybrid_profile_change_pid() {
            if self.hybrid_transition_busy(pid) {
                self.info("Another device operation is in progress. Try again after it finishes.");
                return;
            }
            if self
                .game_keys
                .hybrid
                .active_unit()
                .is_some_and(|unit| unit.pid == pid)
            {
                if !self.stop_hybrid_before_change(pid, crate::catalog::Value::Toggle(true)) {
                    return;
                }
                hybrid_request_pid = Some(pid);
            }
        }
        // A profile read must see the normal device mode. Release a
        // temporary input session before accessing this device, including
        // before a review that will be compared with a later profile write.
        let to_stop = self
            .playback
            .iter()
            .filter_map(|(&pid, session)| {
                use crate::catalog::onboard::Request::{Inspect, Review};
                let temporary = session.replacing() != 0 && session.needs_mode();
                let stop = match &job {
                    Job::Memory(req) => {
                        req.pid() == pid
                            && (temporary || !matches!(req, Inspect(_) | Review(_, _, false)))
                    }
                    Job::Switch(ticket) => ticket.pid == pid,
                    Job::LiveButtons(request) => request.plan.pid == pid,
                    Job::ActivateButtons(request) => request.plan().pid == pid,
                    Job::SelectMap(target, ..) => *target == pid,
                    Job::CalibrateKeys(req) => req.pid == pid && !req.reads_only(),
                    Job::Actuation(req) => req.pid == pid && temporary,
                    Job::PowerLight(request) => temporary && request.pid == pid,
                    Job::Cooling(r) => temporary && r.pid == pid,
                    Job::Fans(r) => temporary && r.pid == pid,
                    Job::SampleSurface(r) => r.pid == pid,
                    Job::Change(change) | Job::ManualRate(change, _) => {
                        temporary && change.pid == pid
                    }
                    Job::Boss(_) => temporary && pid == crate::product::boss::MODEL,
                    Job::Button(target, ..) => temporary && target.pid == pid,
                    Job::StoreButton(plan) => plan.target().pid == pid,
                    Job::Inspect(id) => *id == pid && session.blocks_inspect(),
                    Job::Pair(..) | Job::Unpair(..) => temporary,
                    _ => false,
                };
                stop.then_some(pid)
            })
            .collect::<Vec<_>>();
        for pid in to_stop {
            if !self.stop_playback(pid) {
                return;
            }
        }
        if let Job::Button(target, Some(_), ..) = &job {
            self.turns.retain(|s| s.target != *target);
        }
        if let Job::Oled(r) = &job
            && r.edit.is_some()
        {
            self.hardware.oled_progress = Some(r.progress.clone());
            if matches!(
                r.edit,
                Some((
                    _,
                    crate::catalog::oled::Edit::Use { .. } | crate::catalog::oled::Edit::System(_)
                ))
            ) && let Some(p) = crate::catalog::PRODUCTS.get(&r.pid)
            {
                let name = self
                    .library
                    .products
                    .get(&p.model)
                    .map(|s| s.selected.clone())
                    .unwrap_or_else(|| crate::product::Profiles::default().selected);
                self.hardware.oled_profile = Some((r.pid, name));
            }
        }
        let restore_edits = self.restore_edits(&job);
        let restore_button = self.restore_button(&job);
        let mouse_edit = self.mouse_edit(&job);
        let rule_edit = self.rule_edit(&job);
        self.pin_session_rate(&job, rule_edit.is_some());
        let dock_write = match &job {
            Job::Apply(Section::Lights, p, _)
                if p.target == Target::Dock
                    && !Profile::reserved_name(&p.name)
                    && self.library.profiles.contains(p) =>
            {
                Some(p.clone())
            }
            _ => None,
        };
        let levels_read = matches!(&job, Job::SystemAudio(r) if r.edit.is_none());
        let save = self.save_request(&job, mouse_edit.as_ref());
        self.prepare_report(&job);
        let Ok(id) = self.submit(job) else {
            self.worker_stopped();
            return;
        };
        self.reconnect.edits = restore_edits;
        self.reconnect.button = restore_button;
        self.remembered.pending = mouse_edit;
        self.reconnect.rule = rule_edit;
        self.switching.dock_write = dock_write;
        self.pending = Some(id);
        if paired_scan {
            self.devices.paired_scan = Some(id);
            self.devices.paired_checks.clear();
            self.devices.paired_error = None;
        }
        self.saves.begin(save);
        #[cfg(windows)]
        if let Some(pid) = hybrid_request_pid {
            self.bind_hybrid_request(pid, id);
        }
        if sampling || levels_read || paired_scan {
            return;
        }
        if browser {
            if let Some(pid) = inspect {
                self.hardware.started(pid);
            }
            self.hardware.message = "Waiting for the device…".into();
            return;
        }
        self.editor.loading = importing;
        self.msg = if reviewing {
            "Reading onboard profiles and checking macros…"
        } else if storing {
            "Saving and verifying the onboard profile. Keep the mouse connected."
        } else if preparing {
            "Checking the onboard macro and assignments before deletion…"
        } else if scan {
            "Checking onboard macros and button assignments. Scanning all profiles can take a minute."
        } else if keys {
            "Reading both layers. Close other Razer software if button reads stall."
        } else if opened {
            "Reading the device…"
        } else {
            "Waiting for device…"
        }
        .into();
        if opened {
            self.writes = Default::default();
            self.online = false;
        }
    }
    fn worker_stopped(&mut self) {
        self.shortcuts.suspend();
        self.clear_onboard();
        self.stopped = true;
        self.recheck_device_context();
        self.pending_turn = None;
        self.pending = None;
        self.hardware.oled_progress = None;
        self.scan = None;
        self.devices.paired_scan = None;
        self.devices.paired_checks.clear();
        self.devices.paired_error = None;
        self.online = false;
        self.editor.loading = false;
        self.editor.storage = None;
        let reason = "Device worker stopped. Reopen UnSynapsed to reconnect.";
        self.firmware.stopped(reason);
        self.hardware.receiver_slots.clear();
        self.pair.checked(Err(reason.into()));
        self.pair.finished(Err(reason.into()));
        self.msg = reason.into();
        self.hardware.message = reason.into();
    }
    fn ready(&self) -> bool {
        self.online && !self.hardware.inventory_failed() && self.pending.is_none()
    }
    fn complete(&self, area: Section) -> bool {
        self.ready() && self.snap.complete(area)
    }
    fn apply(&mut self, section: Section) {
        if self.complete(section) {
            let mut local = vec![];
            if matches!(section, Section::Keys | Section::All) {
                for m in &self.library.macros {
                    if self.p.local_names().any(|n| n == &m.name) {
                        match m.playable(&self.library.macros) {
                            Ok(seq) => local.push(seq.into_owned()),
                            Err(e) => {
                                self.info(format!("Cannot apply “{}” · {e:#}", m.name));
                                return;
                            }
                        }
                    }
                }
            }
            let Some(slot) = self.current_mouse_slot() else {
                self.info("Refresh the mouse to identify the active profile.");
                return;
            };
            let ask = matches!(section, Section::All | Section::Lights) || !local.is_empty();
            let inputs = crate::worker::ApplyInputs {
                bank: Some((self.pid, slot)),
                local,
            };
            let job = Job::Apply(section, Box::new(self.p.clone()), inputs);
            if ask {
                self.confirmation = Some(job);
            } else {
                self.send(job);
            }
        }
    }
    fn replies(&mut self) {
        while !self.stopped {
            let event = match self.worker.rx.try_recv() {
                Ok(event) => event,
                Err(std::sync::mpsc::TryRecvError::Empty) => break,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.worker_stopped();
                    break;
                }
            };
            let completed = event.finish(&mut self.pending);
            // A late reply must finish its bookkeeping but can never approve
            // startup replay or a shortcut on a replacement endpoint.
            let expired = completed && self.recheck_saves();
            let invalid;
            let stale = expired || (completed && self.wrong_mouse_slot(&event.reply));
            let failed_check = match &event.reply {
                Reply::Updated(s, ..) | Reply::Activated(_, s, _) => s.save.filter(|r| r.failed()),
                _ => None,
            };
            let checked = if stale {
                invalid =
                    Reply::Error("The device or profile changed. Read controls again.".into());
                &invalid
            } else if let Some(failure) = failed_check {
                invalid = Reply::Error(failure.message().unwrap_or_default().into());
                &invalid
            } else {
                &event.reply
            };
            let previous_save = self.saves.revision();
            let mut report = completed.then(|| self.report_reply(&event)).flatten();
            if stale {
                report = None;
            }
            let scroll_ready = !completed || self.finish_scroll_save(checked);
            if !scroll_ready {
                self.reconnect.button = None;
                self.resume.revision = None;
            }
            let resuming = event.finish(&mut self.resume.activating);
            let tray_request = event.finish(&mut self.switching.tray_request);
            let dock_write = completed
                .then(|| self.switching.dock_write.take())
                .flatten();
            if completed {
                self.confirm_mouse_edit(checked);
                // Preserve revocation after an uncertain rate change, even
                // if the original device is no longer here.
                let revoke = matches!(&event.reply, Reply::UnconfirmedRate(..))
                    || matches!(&event.reply, Reply::Polling(_, _, warning) if !warning.is_empty());
                self.confirm_restore_edits(
                    if revoke { &event.reply } else { checked },
                    event.write,
                );
                self.confirm_revision(checked);
            }
            if let Some(id) = event.completed {
                self.resume_inspected(id, checked);
                self.shortcuts.finish_device_step(id, checked);
            }
            let turn = if completed {
                self.pending_turn.take()
            } else {
                None
            };
            if event.finish(&mut self.scan) && self.hardware.message == "Checking USB devices…" {
                self.hardware.message.clear();
            }
            let paired_scan = event.finish(&mut self.devices.paired_scan) && completed && !stale;
            self.finish_rate_edit(completed, checked);
            let dedicated_edit = completed && self.saves.is_dedicated_edit();
            let save = self.finish_save(completed, &event);
            if save == save_feedback::Disposition::Discard {
                // Consume all matching completion bookkeeping, but never
                // repopulate a replacement editor with the previous reply.
                // A stale switch can still leave a prompt for a tray user.
                if tray_request && completed {
                    self.show_tray_prompt();
                }
                continue;
            }
            if let Some(result) = report.as_mut() {
                result.record_save(save, self);
            }
            match event.reply {
                #[cfg(windows)]
                Reply::InputSupport(pid, report) => {
                    if completed
                        && self.hardware.selected == Some(pid)
                        && self.hardware.connected.contains(&pid)
                    {
                        let report = self.hardware.record_input_check(pid, report);
                        self.info(self.windows_input_report(pid, report));
                    }
                }
                #[cfg(windows)]
                Reply::LightingOwner(_, _) if !completed => continue,
                #[cfg(windows)]
                Reply::LightingOwner(pid, result) => self.lighting_owner_received(pid, result),
                Reply::Acknowledged => {}
                Reply::Firmware(target, version) => {
                    self.firmware.installed(event.completed, target, version)
                }
                Reply::OnboardExport(slot, snapshot, warnings) => {
                    if completed {
                        self.onboard_exported(slot, *snapshot, warnings);
                    }
                }
                Reply::OnboardReview(review) => self.onboard_reviewed(completed, review),
                Reply::OnboardStored(review) => self.remember_onboard(*review),
                Reply::Panel(pid, result) => self.panel_result(pid, result),
                Reply::HeadsetLighting(pid, result) => {
                    if completed && !stale {
                        self.reviewed_headset(pid, result);
                    }
                }
                Reply::HeadsetTest(pid, result) => {
                    if completed && !stale {
                        self.tested_headset(pid, result);
                    } else if let Err(error) = result {
                        self.info(error);
                    }
                }
                Reply::LightingRules {
                    adaptive,
                    reset,
                    classic,
                } => {
                    self.hardware.lighting_rules = adaptive;
                    self.hardware.game_lighting_holds = reset;
                    self.hardware.classic_lights = classic;
                }
                #[cfg(any(target_os = "windows", target_os = "macos"))]
                Reply::DesktopPowerCapabilities(caps) => {
                    self.hardware.desktop_power_capabilities = caps;
                }
                #[cfg(any(windows, target_os = "macos"))]
                Reply::InputPower {
                    blocked,
                    generation,
                } => self.hybrid_power_changed(blocked, generation),
                Reply::PowerRules(status) => self.hardware.power_rules = status,
                Reply::Indicators(result) => self.receive_indicators(result),
                Reply::Cooling(status) => self.hardware.fan_rules = status,
                Reply::CoolingStopped(pid, unit, message) => {
                    self.cooling_stopped(pid, unit, message)
                }
                Reply::Fans(status) => self.hardware.fan_sessions = status,
                Reply::PadShortcut(generation, result) => {
                    if completed && !stale {
                        self.receive_pad_shortcut(generation, result);
                    }
                }
                Reply::DisplayConnections(links) => self.hardware.display_connections(links),
                Reply::ScreenStatus(pid, value) => self.screen_status_received(pid, value),
                Reply::PowerChanged(pid, changes) => self.power_changed(pid, changes),
                Reply::LightingRule(pid, result) => self.lighting_rule_received(pid, result),
                Reply::Scene(result) => self.scene_result(result),
                Reply::SceneTokens(tokens) => self.studio.tokens(&tokens),
                Reply::SceneTimings(samples) => {
                    for sample in samples {
                        self.remember_frame_timing(sample);
                    }
                }
                Reply::Slots(pid, result) => self.linked_slots_read(pid, result),
                Reply::MacroStorage(pid, result) => {
                    if completed {
                        self.macro_storage_read(pid, result);
                    }
                }
                Reply::Switched(result) => self.switched(result),
                Reply::ObservedDpi(change) => self.notify_dpi(change.pid, change.slot, change.dpi),
                Reply::CalibrateKeys(pid, result) => self.switch_calibration_reply(pid, result),
                Reply::Actuation(pid, result) => {
                    if result.as_ref().map_or(true, |s| !s.snap_tap_gated) {
                        self.retire_native_tap(pid);
                    }
                    self.product.switches.received(pid, result);
                }
                Reply::SnapTapGateStopped(pid) => {
                    self.retire_native_tap(pid);
                    self.product.switches.gate_stopped(pid);
                }
                Reply::GlobalBrightness(report) => {
                    self.brightness_received();
                    self.msg = report.message();
                    if let Some(pid) = self.hardware.selected
                        && report.refresh.contains(&pid)
                    {
                        self.hardware.queue_read(pid);
                    }
                }
                Reply::Backlight(pid, result) => {
                    self.msg = match result {
                        Ok(value) => format!("Keyboard brightness · {value}%"),
                        Err(e) => e,
                    };
                    self.hardware.queue_read(pid);
                }
                Reply::LiveButtons(result) => match result {
                    Ok(plan) if completed || plan.selection().is_none() => {
                        self.live_buttons_applied(plan)
                    }
                    Ok(_) => {}
                    Err(e) => {
                        if completed {
                            self.hardware.message.clone_from(&e.message);
                        }
                        self.info(e.message);
                    }
                },
                Reply::LiveButtonUpload(request) => {
                    self.review_live_upload(request, completed, resuming)
                }
                Reply::ActivationUpload(request) => {
                    self.review_activation_upload(request, completed, resuming)
                }
                Reply::Activated(request, s, keys) => {
                    if completed {
                        self.activated_mouse(*request, *s, keys);
                    }
                }
                Reply::Sensitivity(result) => self.sensitivity_received(result),
                Reply::SlotChanged(snapshot) => self.mouse_slot_changed(*snapshot),
                Reply::CatalogUpload(t, edit) => self.review_catalog_upload(t, *edit, completed),
                Reply::AssignmentUpload(request) => {
                    self.review_assignment_upload(request, completed)
                }
                Reply::Dock(result) => {
                    if completed {
                        self.pair.inspected(&mut self.hardware, result);
                    }
                }
                Reply::ReleasedRadio(unit, pid) => self.released_radio(unit, pid),
                Reply::DockLight(unit, write, result) => {
                    if completed {
                        self.dock_light_received(unit, write, result);
                    }
                }
                Reply::Found(id, choices) => {
                    if self.pending == Some(id) {
                        self.pair.found = Some((id, choices));
                    }
                }
                Reply::Unpaired(result) => self.receiver_unpaired(result),
                Reply::Paired(result) => self.receiver_paired(result),
                Reply::Tracking(now) => self.tracking_received(now),
                Reply::DockSleep(check) => self.remember_dock_sleep(check),
                Reply::LightingStopped(rules, msg) => {
                    self.snap.rules = rules;
                    self.msg = msg;
                }
                Reply::RateStopped(msg) => self.mouse_rate_stopped(msg, dedicated_edit),
                Reply::Polling(pid, rules, status) => {
                    self.catalog_polling_received(pid, rules, status, completed)
                }
                Reply::WirelessPresence(unit, result) => {
                    let automatic = self
                        .automatic_audio
                        .presence(event.completed, unit, &result);
                    if !automatic {
                        self.reconnect.presence(unit, result);
                    }
                }
                Reply::SettingsRestored(unit, result, _) => self.settings_restored(unit, result),
                Reply::Products(result, explicit) => {
                    self.products_received(result, explicit, paired_scan)
                }
                Reply::Boss(outcome) => self.boss_received(outcome),
                Reply::Button(target, result, write, review) => {
                    if let Some(turn) = turn
                        && write
                        && let Ok(bytes) = &result
                    {
                        self.confirm_turn(turn, target, *bytes);
                    }
                    if completed && scroll_ready && self.hardware.selected == Some(target.pid) {
                        self.receive_catalog_button(target, result, write, review);
                        if save == save_feedback::Disposition::Stored
                            && let Some(message) = self.last_save_summary(target.pid, None)
                        {
                            self.hardware.message = message;
                        }
                    }
                }
                Reply::ButtonStored(target, result) => {
                    self.stored_button_received(target, result, expired)
                }
                Reply::SpeakerPreset(pid, result) => self.preset_received(pid, result),
                Reply::CameraDefaults(unit, result) => self.camera_defaults_received(unit, result),
                Reply::CameraView(unit, result) => self.camera_view_received(unit, result),
                Reply::Speakers(write, result) => self.speakers_received(write, result),
                Reply::Mic(result) => match result {
                    Ok(message) => self.msg = message,
                    Err(e) => self.info(e),
                },
                Reply::SampleRate(pid, profile, result) => self.received_rate(pid, profile, result),
                Reply::Pod(result) => {
                    self.hardware
                        .forget_reading(crate::catalog::onboard::pod::PID);
                    if self.hardware.selected == Some(crate::catalog::onboard::pod::PID) {
                        self.hardware.readings.clear();
                        self.hardware.message.clear();
                    }
                    self.info(match result {
                        Ok(s) => s.into(),
                        Err(e) => e,
                    });
                }
                Reply::DefaultAudio(r, result) => self.default_received(r, result),
                Reply::MicSource(pid, result) => {
                    self.hardware.mic_source.receive(pid, result);
                    if self.hardware.message == "Waiting for the device…" {
                        self.hardware.message.clear()
                    }
                }
                Reply::SystemAudio(pid, flow, channels) => {
                    if self.hardware.selected == Some(pid) && self.hardware.connected.contains(&pid)
                    {
                        self.hardware.mixer.received(pid, flow, channels);
                        if self.hardware.message == "Waiting for the device…" {
                            self.hardware.message.clear()
                        }
                    }
                }
                Reply::GamePresets(changes) => self.game_preset_results(changes),
                Reply::OledStatus(screens) => self.hardware.displays = screens,
                Reply::Oled(pid, writing, result) => self.oled_received(pid, writing, result),
                Reply::ControllerPulse(tag, result) => self.controller_pulse_received(tag, result),
                Reply::Freyja(result) => self.freyja_received(result),
                Reply::Switchblade(unit, result) => self.switchblade_received(unit, result),
                Reply::Emote(result) => self.emote_received(result),
                Reply::Controller(pid, result) => self.pad_result(pid, result),
                Reply::Surface(pid, result) => self.mat_result(pid, result),
                #[cfg(target_os = "linux")]
                Reply::Raptor(result) => match result {
                    Ok(target) => self.raptor_selected(target),
                    Err(message) => {
                        self.desk.raptor_jump = None;
                        self.info(message);
                    }
                },
                Reply::UnconfirmedRate(pid, message) => {
                    self.verify_keyboard_blocks(pid, None);
                    self.profile_controls_received(pid, Err(message), false);
                }
                Reply::RefreshedAfterError(pid, rows, message) => {
                    self.profile_controls_received(pid, Ok(rows), true);
                    if self.hardware.selected == Some(pid) {
                        self.hardware.message = message;
                    }
                }
                Reply::Controls(pid, result) => self.controls_received(pid, result),
                Reply::MapStatus(pid, id, held) => {
                    self.msg = if held {
                        format!("Keymap {id} · Release the shortcut to switch back.")
                    } else {
                        format!("Back to keymap {id}.")
                    };
                    self.notify_map(pid, id);
                }
                Reply::Memory(pid, result) => {
                    if !self.finish_cycle(pid, event.completed, &result)
                        && let Some(result) = self.macro_review_reply(pid, result)
                    {
                        self.catalog_memory_received(pid, result);
                    }
                }
                Reply::CatalogSlot(pid, slot, key) => self.catalog_slot_received(pid, slot, key),
                Reply::XboxReturn(unit, result) => self.xbox_return_received(unit, result),
                Reply::ControllerLed(unit, writing, result) => {
                    self.controller_led_received(unit, writing, result)
                }
                Reply::UsbMode(pid, mode) => self.usb_mode_received(pid, mode),
                Reply::StreamLevel(pid, n, result) => self.stream_level_received(pid, n, result),
                Reply::StaticColorReview(pid, result) => self.static_color_reviewed(pid, result),
                Reply::UnverifiedLighting(pid, slot, result) => {
                    self.unverified_lighting_received(pid, slot, result)
                }
                Reply::QuickLighting(pid, slot, result) => {
                    self.quick_lighting_received(pid, slot, result, save)
                }
                Reply::Wheel(pid, result, write, monitor) => {
                    self.wheel_monitor = monitor;
                    if self.product.opened(pid) {
                        self.hardware.message = self.product.wheel_received(result, write);
                    }
                }
                Reply::BrowserStopped(pid, message) => {
                    self.wheel_monitor = None;
                    if self.product.opened(pid) {
                        self.product.wheel_stopped();
                        self.hardware.message = message;
                    } else {
                        self.msg = message;
                    }
                }
                Reply::Connected(pid, s) => self.mouse_connected(pid, *s),
                Reply::Updated(s, msg, uploaded, keys) => {
                    self.mouse_updated(*s, msg, uploaded, keys, dedicated_edit, dock_write)
                }
                Reply::DeleteReady(ticket) => self.review_macro_deletion(ticket, completed),
                Reply::Imported(id, seq) => self.onboard_macro_imported(id, seq),
                Reply::WriteFailed(msg) => {
                    let msg = if dedicated_edit {
                        self.saved_message(msg, None)
                    } else {
                        msg
                    };
                    self.writes = Default::default();
                    // A failed Apply or upload can need attention even when
                    // transient status messages are turned off.
                    self.info(&msg);
                    self.hardware.message.clone_from(&msg);
                    self.msg = msg;
                }
                Reply::Error(msg) if paired_scan => self.devices.paired_error = Some(msg),
                Reply::Error(msg) => {
                    let msg = if dedicated_edit {
                        self.saved_message(msg, None)
                    } else {
                        msg
                    };
                    if dedicated_edit {
                        self.writes = Default::default();
                        self.info(&msg);
                    }
                    if completed {
                        self.onboard_review_failed(&msg);
                        if self.page == Screen::Macro
                            && self.desk.message.is_none()
                            && report.as_ref().is_some_and(|r| r.failed_onboard_macro())
                        {
                            self.info(&msg);
                        }
                        self.editor.loading = false;
                        self.hardware.message.clone_from(&msg);
                    }
                    self.msg = msg;
                }
                Reply::Tick(power, charging, rate, status) => {
                    self.desk.mouse_unavailable = power.is_none();
                    self.snap.battery = power;
                    self.snap.charging = charging;
                    self.snap.update_polling(rate);
                    self.notice = status
                }
            }
            if let Some(mut result) = report {
                // Only a receipt produced by this reply belongs on its preview.
                // A quiet restore may leave the previous receipt untouched.
                let revision = self.saves.revision();
                if revision != previous_save {
                    result.save_revision = Some(revision);
                }
                self.record_report(result);
            }
            if tray_request {
                self.show_tray_prompt();
            }
        }
    }
    fn select_button(&mut self, id: u8) {
        self.desk.navigator = Default::default();
        self.reset_assignment_link();
        self.selected = id;
        let key = u16::from(id) + 256 * u16::from(self.shift);
        self.local_macro = self
            .p
            .maps
            .get(&key)
            .filter(|b| b.kind.is_macro() && b.value == 0)
            .and_then(|_| self.p.macro_names.get(&key).cloned());
        self.action = self
            .p
            .maps
            .get(&key)
            .cloned()
            .or_else(|| self.snap.bindings.get(&key).and_then(Binding::from_report))
            .unwrap_or_else(|| Binding::new(ActionKind::SavedSetting));
    }

    fn choose_action(&mut self, kind: ActionKind) {
        self.reset_assignment_link();
        self.local_macro = None;
        self.action = Binding::new(kind);
        if kind.is_macro() {
            self.action.value = self.snap.ids.first().copied().unwrap_or(0);
        }
    }

    fn assignment_panel(&mut self, ctx: &Context) {
        let model = route(self.pid).model;
        let key = u16::from(self.selected) + 256 * u16::from(self.shift);
        let title = if let Some(&(base, n)) = model.plates.get(self.plate) {
            plates::label(base, n, self.selected)
        } else {
            model
                .buttons
                .iter()
                .find(|(k, _)| *k == self.selected)
                .map_or(tr("Button"), |v| tr(v.1))
                .into()
        };
        let types = assignment::MOUSE
            .iter()
            .copied()
            .filter(|&kind| assignment::mouse_kind(key, kind))
            .collect::<Vec<_>>();
        let drawer = assignment::Drawer {
            id: Id::new(("mouse-assignment", key)),
            title: &title,
            current: self.action.clone(),
            display_kind: self.action.kind,
            types: &types,
            pid: self.pid,
            model: WIRED,
            dynamic: false,
            ports: [None; 2],
            wheel: None,
            local: false,
            restore: crate::product::defaults::mouse(key).is_some(),
            menu: crate::product::defaults::mouse_menu(key),
        };
        self.desk
            .changes
            .begin(drawer.id, &self.action, self.local_macro.as_deref());
        if drawer.show(ctx, self, |app, ui, footer, next| {
            use assignment::{Pick, Tab};
            match next {
                Some(Pick::Tab(Tab::Output(kind))) => app.choose_action(kind),
                Some(Pick::Tab(Tab::Original)) => {
                    if let Some(b) = crate::product::defaults::mouse(key) {
                        app.action = b;
                        app.local_macro = None;
                    }
                }
                Some(Pick::Set(b, name)) => {
                    app.action = b;
                    app.local_macro = name;
                }
                _ => {}
            }
            app.action_options(ui, model.max_dpi, &types);
            app.assignment_buttons(ui, footer, key);
        }) && !self.defer_assignment(assignment::Leave::Close)
        {
            self.desk.assignment = false;
            self.reset_assignment_link();
        }
    }

    fn action_options(&mut self, ui: &mut Ui, max_dpi: u16, types: &[ActionKind]) {
        use ActionKind::*;
        let key = u16::from(self.selected) + 256 * u16::from(self.shift);
        if let Some(original) = crate::product::defaults::mouse(key) {
            let text = original
                .encode()
                .map(|r| action_text(&r, |_| String::new()))
                .unwrap_or_default();
            if small(ui, trf!("Default · {0}", text))
                .on_hover_text(tr("Restore this switch’s onboard action on Save"))
                .clicked()
            {
                self.reset_assignment_link();
                self.local_macro = None;
                self.action = original;
            }
        }
        let kind = self.action.kind;
        let name = match kind {
            MacroRepeat | MacroHeld | MacroToggle | MacroQueue => "MACRO",
            Shortcut | TurboKey => "Keyboard function",
            Mouse | TurboMouse => "Mouse function",
            _ => kind.label(),
        };
        heading(ui, tr(name));
        ui.spacing_mut().combo_width = 204.;
        if let Some(next) = self.assignment_actions(ui, false, WIRED, &self.action.clone(), false) {
            self.action = next;
            self.local_macro = None;
        }
        if !kind.is_macro() && !matches!(kind, Shortcut | TurboKey) {
            ComboBox::from_id_salt("action")
                .selected_text(tr(kind.label()))
                .show_ui(ui, |ui| {
                    for option in ActionKind::ALL {
                        if matches!(
                            option,
                            NativeDefault
                                | Controller
                                | Perfect180
                                | SavedSetting
                                | LocalKeymap
                                | MacroQueue
                        ) || !assignment::mouse_kind(key, option)
                        {
                            continue;
                        }
                        if ui
                            .selectable_label(kind == option, tr(option.label()))
                            .clicked()
                        {
                            self.choose_action(option);
                        }
                    }
                });
        }
        let mut queue = false;
        let mut local_mouse = None;
        let fly_bindings = self.dedicated_fly_bindings(key);
        let mut fly = None;
        ui.vertical(|ui| {
            let a = &mut self.action;
            match a.kind {
                Mouse | TurboMouse | WheelMode | DoubleClick => {
                    local_mouse = assignment::mouse_output(
                        ui,
                        a,
                        types,
                        assignment::mouse_kind(key, Shortcut),
                    );
                }
                Shortcut | TurboKey => keyboard::assignment(ui, a, |_| true),
                MacroRepeat | MacroHeld | MacroToggle | MacroQueue => {
                    macro_menu(
                        ui,
                        &self.snap,
                        &self.library.macros,
                        &mut a.value,
                        &mut self.local_macro,
                    );
                    if self.local_macro.is_some() {
                        caption(ui, tr("Local macro · checked on Save"));
                    }
                    if !self.snap.ids.contains(&a.value)
                        && self.snap.display_name(a.value).is_some()
                    {
                        caption(
                            ui,
                            tr("Previous slot. Choose the current onboard copy to reassign."),
                        );
                    }
                    let old = a.clone();
                    playback_options_for(
                        ui,
                        a,
                        !assignment::wheel_step(key),
                        self.local_macro.is_some() && assignment::mouse_kind(key, Shortcut),
                    );
                    if a.kind == MacroQueue && old.kind != MacroQueue {
                        *a = old;
                        queue = true;
                    }
                }
                Dpi => {
                    choice(ui, "dpi", DPI, &mut a.value);
                    for (label, binding) in &fly_bindings {
                        if ui
                            .link(format!("{} · {label}", tr("On-the-fly Sensitivity")))
                            .clicked()
                        {
                            fly = Some(binding.clone());
                        }
                    }
                }
                Profile => choice(ui, "slot", SLOTS, &mut a.value),
                Media => choice(ui, "media", MEDIA, &mut a.value),
                DpiClutch => {
                    ui.add(numeric_drag(&mut a.value, 100..=max_dpi, |field| {
                        field.suffix(" DPI")
                    }));
                }
                DpiStage | ProfileSlot => {
                    ui.add(numeric_drag(&mut a.value, 1..=5, |field| field));
                }
                ScrollStage => choice(ui, "scroll-stage", &input::SCROLL[2..], &mut a.value),
                Perfect180 | Controller | NativeDefault | Disabled | SavedSetting | HyperShift
                | LocalKeymap => {}
            }
        });
        if let Some(binding) = fly {
            self.reset_assignment_link();
            self.action = binding;
            self.local_macro = None;
        }
        if let Some(request) = local_mouse
            && let Some(binding) = self.propose(request.action(WIRED))
        {
            self.action = binding;
            self.local_macro = None;
        }
        if queue {
            self.select_desktop_macro(
                self.local_macro.clone(),
                crate::bindings::playback::Playback::Queue,
            );
        }
        if self.action.kind == TurboKey || self.action.kind == Shortcut && types.contains(&TurboKey)
        {
            assignment::toggle_turbo(ui, &mut self.action, Shortcut, TurboKey);
        }
        assignment::repeat_controls(ui, &mut self.action, false, assignment::wheel_step(key));
        if self.action.kind.is_macro()
            && ui
                .link(RichText::new(tr("Configure Macros")).underline().color(INK))
                .clicked()
        {
            self.configure_macro(
                self.local_macro
                    .clone()
                    .or_else(|| self.snap.display_name(self.action.value).cloned()),
            );
        }
    }

    fn assignment_buttons(&mut self, ui: &mut Ui, footer: &mut Ui, key: u16) {
        footer.horizontal(|ui| {
            if ui.add_sized([99., 26.], Button::new(tr("CANCEL"))).clicked() {
                self.desk.assignment = false;
            }
            let is_macro = self.action.kind.is_macro();
            let local = is_macro && self.action.value == 0 && self.local_macro.is_some();
            let target = self.button_target(key);
            let valid = target != assignment::MouseTarget::Stale
                && !self.shortcuts.unfinished()
                    && !(assignment::wheel_step(key) && self.action.kind.is_turbo())
                && self.action.kind != ActionKind::MacroQueue
                && key != 1
                && (local || (self.action.encode().is_ok() && (!is_macro || self.snap.names.contains_key(&self.action.value))));
            let (label, hint) = match target {
                assignment::MouseTarget::Local(name) => ("SAVE", trf!("Save to “{0}” on this computer only.", name)),
                assignment::MouseTarget::Stale => ("SAVE", tr("Reopen this assignment or return to the original slot.").into()),
                assignment::MouseTarget::Current => match self.assignment_profile() {
                    Some(name) if self.mouse_preview() && !self.live_mouse() || !self.online => {
                        ("SAVE", trf!("Save this button locally to “{0}”.", name))
                    }
                    Some(name) => (
                        "SAVE",
                        trf!("Save this button to “{0}” and update the connected mouse.", name),
                    ),
                    None if self.online => (
                        "SAVE",
                        tr("Update this button on the mouse. Save a named profile to keep a local copy.").to_owned(),
                    ),
                    None => ("STAGE", tr("Save a named profile to keep this assignment locally.").to_owned()),
                },
            };
            let save = Button::new(RichText::new(tr(label)).color(if valid { BLACK } else { SOFT }))
                .min_size(vec2(99., 26.))
                .fill(if valid { GREEN } else { TILE });
            self.desk
                .changes
                .note(&self.action, self.local_macro.as_deref(), self.shortcuts.proposed(), valid);
            if self.desk.changes.requested(
                ui.add_enabled(valid, save).on_hover_text(hint).clicked(),
                valid,
                !self.shift && self.action.kind == ActionKind::HyperShift,
            ) {
                self.save_assignment(key, Some(self.action.clone()));
            }
        });
        match self.button_target(key) {
            assignment::MouseTarget::Local(name) => caption(
                ui,
                trf!(
                    "The active slot changed. Save updates only the local “{0}” profile.",
                    name
                ),
            ),
            assignment::MouseTarget::Stale => caption(
                ui,
                tr(
                    "The original slot or assignment changed. Return to that slot or cancel and reopen the button.",
                ),
            ),
            assignment::MouseTarget::Current => {}
        }
        if self.button_target(key) == assignment::MouseTarget::Current
            && self.p.maps.contains_key(&key)
            && ui
                .link(
                    RichText::new(tr("Use current mouse setting"))
                        .color(SOFT)
                        .underline(),
                )
                .on_hover_text(tr("Remove the profile override for this button."))
                .clicked()
        {
            self.save_assignment(key, None);
        }
        if self.selected == naga_v3_pro::RING_FINGER {
            caption(
                ui,
                tr("Unlock the switch beside right-click to use the ring finger button."),
            );
        }
        if matches!(
            self.action.kind,
            ActionKind::Profile | ActionKind::ProfileSlot
        ) {
            caption(
                ui,
                tr(
                    "Switches onboard slots. Save profiles to at least two slots using the memory chip above.",
                ),
            );
        }
        if self.online
            && self.button_target(key) == assignment::MouseTarget::Current
            && let Some(report) = self.snap.bindings.get(&key)
        {
            let actual = action_text(report, |id| onboard_macro_name(&self.snap, id));
            caption(ui, trf!("Last read from mouse · {0}", actual));
        }
    }
}

fn playback_editor(
    ui: &mut Ui,
    method: &mut crate::bindings::playback::Playback,
    held: bool,
    toggle: bool,
    queue: bool,
) {
    use crate::bindings::playback::Playback::*;
    ui.label(tr("Playback Option"));
    let choice = match *method {
        Multiple(_) => Multiple(2),
        x => x,
    };
    let selected = if ui.available_width() < 236. {
        match choice {
            Held => tr("Play while pressed"),
            Toggle => tr("Toggle continuous"),
            _ => tr(choice.label()),
        }
    } else {
        tr(choice.label())
    };
    ComboBox::from_id_salt("playback")
        .width(ui.available_width().clamp(116., 318.))
        .truncate()
        .selected_text(selected)
        .show_ui(ui, |ui| {
            for option in [Once, Multiple(2), Toggle, Held, Queue] {
                if matches!(option, Held) && !held
                    || matches!(option, Toggle) && !toggle
                    || matches!(option, Queue) && !queue
                {
                    continue;
                }
                if ui
                    .selectable_label(option == choice, tr(option.label()))
                    .clicked()
                    && option != choice
                {
                    *method = option;
                }
            }
        })
        .response
        .on_hover_text(tr(method.label()));
    if let Multiple(n) = method {
        ui.add(numeric_drag(n, 2..=255, |field| {
            field.suffix(format!(" {}", tr("times")))
        }));
    }
}

fn playback_options_for(ui: &mut Ui, a: &mut Binding, can_hold: bool, queue: bool) {
    use crate::bindings::playback::Playback;
    let mut mode = Playback::from_binding(a);
    let old = mode;
    playback_editor(ui, &mut mode, can_hold, can_hold, queue);
    if old != mode {
        mode.apply(a);
    }
}

fn macro_menu(
    ui: &mut Ui,
    snap: &Snapshot,
    library: &[Sequence],
    id: &mut u16,
    local: &mut Option<String>,
) {
    let name = local.clone().unwrap_or_else(|| {
        if *id == 0 {
            tr("Choose a macro").into()
        } else {
            onboard_macro_name(snap, *id)
        }
    });
    ComboBox::from_id_salt("macro")
        .width(206.)
        .truncate()
        .selected_text(name)
        .show_ui(ui, |ui| {
            overline(ui, tr("LOCAL MACROS"));
            let mut names: Vec<_> = library.iter().collect();
            names.sort_by_key(|s| s.name.to_lowercase());
            if names.is_empty() {
                caption(ui, tr("Use Macro to create or import a macro."));
            }
            for seq in names {
                let valid = seq.encode_in(library);
                let res = ui.add_enabled(
                    valid.is_ok(),
                    Button::selectable(local.as_ref() == Some(&seq.name), &seq.name),
                );
                if res.clicked() {
                    *id = 0;
                    *local = Some(seq.name.clone());
                    ui.close();
                }
                if let Err(e) = valid {
                    res.on_disabled_hover_text(notice(e.to_string()));
                }
            }
            if !snap.ids.is_empty() {
                ui.separator();
                overline(ui, tr("ON MOUSE"));
                for &n in &snap.ids {
                    if ui
                        .selectable_value(id, n, onboard_macro_name(snap, n))
                        .clicked()
                    {
                        *local = None;
                    }
                }
            }
        });
}
impl App {
    fn tick(&mut self, ctx: &Context) {
        self.guard_scene_buttons(ctx);
        self.guard_pad_input(ctx);
        self.guard_controller_pulse(ctx);
        if self.closing {
            return;
        }
        self.replies();
        self.try_start_in_tray(ctx);
        self.poll_wifi(ctx);
        if let Some(error) = self.wifi.light_error() {
            self.info(error);
        }
        self.poll_surround(ctx);
        self.audio_route
            .poll(ctx, self.page == Screen::AudioSettings);
        self.poll_app_audio(ctx);
        self.poll_broadcast(ctx);
        self.poll_tray(ctx);
        self.poll_meter(ctx);
        if self.closing || self.exit_after_io {
            // Keep draining accepted work above, without starting another
            // refresh, profile activation or shortcut as we leave.
            self.shortcuts.suspend();
            return;
        }
        if ctx.input(|i| i.viewport().minimized == Some(true)) {
            if self.page == Screen::Product {
                self.product.stop_previews();
            }
            self.studio.stop_ambient_preview();
        }
        self.guard_mat(ctx);
        self.guard_controller(ctx);
        self.guard_switch_calibration(ctx);
        self.poll_shortcuts(ctx);
        self.run_devices(ctx, !self.confirming_exit());
        self.poll_update(ctx);
    }
}

impl eframe::App for App {
    fn logic(&mut self, ctx: &Context, _: &mut eframe::Frame) {
        self.tick(ctx);
    }

    fn ui(&mut self, root: &mut Ui, _: &mut eframe::Frame) {
        #[cfg(windows)]
        if let Some(tray) = &self.tray {
            tray.begin_keys();
        }
        self.draw_window(root);
        self.studio.finish_preview_frame();
        #[cfg(windows)]
        if let Some(tray) = &self.tray {
            tray.finish_keys(
                !self.closing
                    && self.recorder.is_some()
                    && self.editor.game_take.is_none()
                    && self.editor.armed.as_ref().map_or_else(
                        || self.editor.record_at.is_none(),
                        |take| take.started.is_some(),
                    ),
            );
        }
    }
}

impl App {
    fn draw_window(&mut self, root: &mut Ui) {
        if self.closing || self.finishing_exit {
            return;
        }
        if self.editor.store_record && !root.input(|i| i.pointer.any_down()) {
            self.editor.store_record = false;
            self.store_record_settings();
        }
        self.confirm_restart(root.ctx());
        focus::begin(
            root.ctx(),
            self.key_navigation(),
            self.recorder.is_some() || self.editor.game_take.is_some(),
        );

        self.handle_file_drops(root.ctx());
        if self.draw_recording(root) {
            return;
        }

        fit_window(root);
        let ctx = root.ctx().clone();
        let r = root.max_rect();
        root.painter().rect_filled(r, 0, BG);
        window::resize_edges(&ctx, r);
        self.reopen_last_tab();
        // The Studio has no row of sub-tabs and uses that space itself.
        let top = r.top() + if self.page.in_studio() { 84. } else { 126. };
        let mut header = child(root, r.with_max_y(top), "header");
        if self.page_blocked() {
            header.disable();
        }
        self.header(&mut header);
        // The selector may load a profile above. Only capture the controls
        // below it, after all device replies and profile restores are done.
        let edits = automatic::Frame::begin(self, &ctx);
        let dock = self.page == Screen::DockLighting;
        if dock {
            std::mem::swap(&mut self.p, &mut self.desk.dock);
        }
        let mut body = child(root, r.with_min_y(top), ("page", self.page));
        if self.page_blocked() {
            body.disable();
        }
        self.draw_page(&mut body);

        // The game picker uses the visible profile. Restore the mouse before
        // showing import or device options and before committing the frame.
        let importing = self.import_modal();
        if !importing && self.desk.games_open {
            self.game_dialog(&ctx);
        }
        if dock {
            std::mem::swap(&mut self.p, &mut self.desk.dock);
        }
        if importing {
            self.import_screen(&ctx);
            return;
        }
        self.options(&ctx);
        if let Some(frame) = edits {
            frame.finish(self);
        }
        if self.desk.assignment && self.page == Screen::Customize {
            self.assignment_panel(&ctx);
        }

        self.assignment_decision(&ctx);
        self.profile_name_dialog(&ctx);
        self.confirm_profile_removal(&ctx);
        self.confirm_profile_reset(&ctx);
        self.profile_status(&ctx);
        self.studio_dialog(&ctx);
        self.animation_exit_dialog(&ctx);
        self.flush_edits(&ctx);
        self.onboard_dialog(&ctx);
        self.info_dialog(&ctx);
        self.status_notices(&ctx);
        self.oled_progress(&ctx);
        self.tutorial(&ctx);
        self.macro_dialog(&ctx);
        self.macro_updates_dialog(&ctx);
        self.wireless_dialogs(&ctx);
        self.confirmation_dialog(&ctx);
        if self.pending.is_some() {
            ctx.request_repaint_after(Duration::from_millis(100))
        }
        self.report.show(&ctx);
        self.update_dialog(&ctx);
        focus::paint(&ctx);
    }

    fn handle_file_drops(&mut self, ctx: &Context) {
        if self.updates.modal()
            || self.import_modal()
            || self.report.showing()
            || self.recorder.is_some()
            || self.editor.loading
            || self.confirmation.is_some()
            || self.onboard.is_some()
            || self.profile_removal.is_some()
            || self.profile_menu.busy()
            || self.profile_name.is_some()
        {
            return;
        }
        let files: Vec<_> = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .map(|f| f.path().to_owned())
                .collect()
        });
        if files.is_empty() {
            return;
        }
        if files.iter().any(|p| crate::studio::exchange::accepts(p)) {
            self.drop_lighting(&files);
        } else if self.editor.import_open
            && files.iter().all(|p| crate::synapse::sources::accepts(p))
        {
            self.import_paths(&files);
        } else if files.iter().any(|p| crate::profile_file::accepts(p)) {
            self.drop_profiles(&files);
        } else if self.drop_launch_target(&files) {
            // The active file field consumed the drop.
        } else if matches!(self.page, Screen::Games | Screen::LinkedDevices) {
            self.drop_games(ctx, files);
        } else {
            self.go(Screen::Macro);
            self.import_paths(&files);
        }
    }

    /// Recording replaces the entire workspace for this frame, including when it stops.
    fn draw_recording(&mut self, root: &mut Ui) -> bool {
        if self.editor.armed.is_some() {
            self.on_the_fly(root);
            return true;
        }
        if self.editor.game_take.is_some() {
            self.game_recording(root);
            return true;
        }
        let Some(recorder) = &mut self.recorder else {
            return false;
        };
        let (remaining, recording) =
            self.editor
                .record_frame(root.ctx(), recorder, &mut self.seq.steps);
        CentralPanel::default().show(root, |ui| {
            ui.vertical_centered(|ui| {
                ui.add_space(168.);
                ui.label(
                    RichText::new(if remaining > 0. {
                        trf!("Recording in {0}…", remaining.ceil())
                    } else {
                        tr("Recording").to_owned()
                    })
                    .size(32.)
                    .color(GREEN),
                );
                ui.heading(trf!("{0} steps", self.seq.steps.len()));
                ui.label(tr(
                    "Press Esc to stop. Switching windows also stops recording.",
                ));
                if let Some(s) = self.seq.steps.last() {
                    ui.monospace(s.label());
                }
            });
        });
        if !recording {
            self.finish_recording();
            root.ctx().request_repaint()
        }
        true
    }

    fn page_blocked(&self) -> bool {
        self.import_modal()
            || self.updates.modal()
            || self.onboard.is_some()
            || self.report.showing()
    }

    fn draw_page(&mut self, body: &mut Ui) {
        if self.page == Screen::Macro {
            body.add_enabled_ui(!self.editor.loading, |ui| self.macros(ui));
        } else if self.page.in_studio() {
            body.add_space(12.);
            self.gamer_room(body);
        } else {
            scroll_page_mode(
                body,
                (
                    self.page,
                    (self.page == Screen::Product).then(|| self.product.scroll_key()),
                ),
                matches!(
                    self.page,
                    Screen::Dashboard | Screen::Games | Screen::LinkedDevices
                ),
                |ui| match self.page {
                    Screen::Dashboard => self.overview(ui),
                    Screen::Devices => self.hardware_page(ui),
                    Screen::Product => self.product_page(ui),
                    Screen::Customize => self.buttons(ui),
                    Screen::Performance => self.sensor(ui),
                    Screen::Pairing => self.pairing(ui),
                    Screen::Games => self.games(ui),
                    Screen::LinkedDevices => self.settings(ui),
                    Screen::Settings => self.preferences(ui),
                    Screen::General => self.device_preferences(ui),
                    Screen::AboutSettings => self.about_preferences(ui),
                    Screen::LightingSettings => self.lighting_preferences(ui),
                    Screen::AudioSettings => self.audio_preferences(ui),
                    Screen::Profiles => self.profile_preferences(ui),
                    Screen::Integrations => self.integration_preferences(ui),
                    Screen::Shortcuts => self.shortcuts(ui),
                    Screen::Lighting | Screen::DockLighting => self.lights(ui),
                    Screen::Power => self.power(ui),
                    Screen::Calibration => self.calibration(ui),
                    Screen::Scrolling => {
                        ui.add_space(CARD_GAP);
                        let width = (ui.available_width() - 32.).clamp(1., 520.);
                        centered_card_grid(ui, width, |ui| self.scroll_panel(ui));
                    }
                    _ => {
                        ui.add_space(12.);
                        ui.horizontal_top(|ui| {
                            let width = 660.;
                            ui.add_space(((ui.available_width() - width) * 0.5).max(10.));
                            ui.vertical(|ui| {
                                ui.set_width(width);
                                self.settings(ui);
                            });
                        });
                    }
                },
            );
        }
    }

    fn status_notices(&mut self, ctx: &Context) {
        let time = ctx.input(|i| i.time);
        if self.msg != self.desk.last_status {
            self.desk.last_status.clone_from(&self.msg);
            self.desk.until = if self.desk.message.as_deref() == Some(self.msg.as_str()) {
                time // The same message is already open in a dialog.
            } else {
                time + 4.
            };
        }
        if !matches!(self.page, Screen::Devices | Screen::Product)
            && (self.pending.is_some() || (!self.desk.hide_notices && time < self.desk.until))
        {
            egui_toast(ctx, &self.msg);
            ctx.request_repaint_after(Duration::from_millis(250));
        }
        self.save_notice(ctx);
    }

    fn oled_progress(&self, ctx: &Context) {
        if let Some(upload) = &self.hardware.oled_progress {
            Modal::new(Id::new("oled-progress")).show(ctx, |ui| {
                ui.set_width(300.);
                heading(ui, tr("Updating the display"));
                ui.add_space(12.);
                let part = upload.fraction();
                ui.add(ProgressBar::new(part).show_percentage());
                ui.label(if part >= 1. {
                    tr("Verifying the display…")
                } else {
                    tr("Keep the device connected until verification finishes.")
                });
            });
            ctx.request_repaint_after(Duration::from_millis(100));
        }
    }
}

fn egui_toast(ctx: &Context, msg: &str) {
    Area::new(Id::new("toast"))
        .anchor(Align2::RIGHT_BOTTOM, vec2(-16., -16.))
        .interactable(false)
        .show(ctx, |ui| {
            Frame::new()
                .fill(PANEL)
                .stroke(Stroke::new(1., EDGE))
                .corner_radius(4)
                .inner_margin(10)
                .show(ui, |ui| {
                    ui.set_max_width(500.);
                    ui.label(notice(msg));
                });
        });
}

#[cfg(test)]
mod frame_tests {
    use super::test_input::{button, frame, label};
    use super::*;

    #[test]
    fn dock_lighting_restores_both_profiles_even_when_an_import_takes_over() {
        let ctx = Context::default();
        configure(&ctx);
        let (mut app, script) = App::scripted(&ctx);
        app.page = Screen::DockLighting;
        app.desk.dock.target = Target::Dock;
        app.desk.dock.name = "Desk".into();
        let mouse = app.p.clone();
        let dock = app.desk.dock.clone();

        for error in [None, Some("Fixture failed to load".to_string()), None] {
            app.load_error = error;
            frame(&ctx, 1280., vec![], |ui| app.draw_window(ui));
            assert_eq!(app.p, mouse);
            assert_eq!(app.desk.dock, dock);
            assert!(!app.edits_pending() && script.next_request().is_none());
        }
    }

    #[test]
    fn the_studio_uses_the_space_of_the_missing_sub_tabs() {
        let ctx = Context::default();
        configure(&ctx);
        let mut app = App::workspace(&ctx);
        app.go(Screen::GamerRoom);
        let out = frame(&ctx, 1280., vec![], |ui| app.draw_window(ui));
        let view = label(&out, "Ambient");
        assert!((84. ..126.).contains(&view.y), "{view:?}");
    }

    #[test]
    fn pending_hardware_work_blocks_confirmation_but_keeps_cancel_available() {
        use crate::catalog::{Change, Control, Value};
        let ctx = Context::default();
        configure(&ctx);
        let (mut app, script) = App::scripted(&ctx);
        let pid = 0x0d06;
        app.confirmation = Some(Job::Change(Change {
            pid,
            control: Control::StreamBrightness,
            previous: Value::StreamLevel(None),
            next: Value::StreamLevel(Some(7)),
        }));
        let pending = app.worker.submit_on(Job::Inspect(pid), None).unwrap();
        app.pending = Some(pending);
        let draw = |app: &mut App, events| frame(&ctx, 1280., events, |ui| app.draw_window(ui));
        draw(&mut app, vec![]);
        for (action, remains) in [(tr("Confirm"), true), (tr("Cancel"), false)] {
            let point = label(&draw(&mut app, vec![]), action);
            let events = vec![
                Event::PointerMoved(point),
                button(point, PointerButton::Primary, true),
                button(point, PointerButton::Primary, false),
            ];
            draw(&mut app, events);
            assert_eq!(app.confirmation.is_some(), remains);
            assert_eq!(app.pending, Some(pending));
        }
        assert!(
            matches!(script.next_request(), Some((id, Job::Inspect(p), _)) if id == pending && p == pid)
        );
        assert!(script.next_request().is_none());
    }
}
