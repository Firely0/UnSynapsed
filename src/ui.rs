use crate::{
    bindings::*,
    device::{Area as Section, Snapshot},
    model::*,
    recorder::Recorder,
    worker::{Job, Reply, RequestId, Worker},
};
use eframe::egui::*;
use std::time::Duration;
mod art;
mod assignment;
mod automatic;
mod boards;
mod characters;
mod cooler;
mod customize;
mod desktop;
mod device_pages;
mod dpi_specs;
mod file_browser;
mod focus;
mod game_keys;
mod games;
mod guides;
pub(crate) mod hardware;
mod imports;
mod keyboard;
mod levels;
mod macros;
mod matcher;
mod mixer;
mod navigation;
mod notifications;
mod onboard;
mod photos;
mod plates;
mod polling_edit;
mod ports;
mod preset;
pub(crate) mod product_page;
#[cfg(target_os = "linux")]
mod raptors;
mod reconnect;
use navigation::Screen;
mod profiles;
mod regions;
mod resume;
mod sensitivity;
mod shortcuts;
mod studio;
mod style;
mod switching;
mod sync;
mod units;
pub(crate) use units::Window;
mod firmware;
mod updates;
mod welcome;
mod window;
mod wireless;
pub use art::icon;
use style::*;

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
        .selected_text(options.iter().find(|o| o.0 == *v).map_or("Select", |o| o.1))
        .show_ui(ui, |ui| {
            for &(x, t) in options {
                ui.selectable_value(v, x, t);
            }
        });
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
    exit_after_io: bool,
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
    surround: Option<crate::catalog::levels::surround::Session>,
    #[cfg(target_os = "linux")]
    app_audio: std::collections::BTreeMap<
        crate::catalog::levels::Flow,
        crate::catalog::levels::surround::Session,
    >,
    playback: std::collections::BTreeMap<u16, crate::catalog::onboard::local::Session>,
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
    wifi: wireless::WifiDialog,
    artwork: art::Artwork,
    desk: desktop::Desktop,
    hardware: hardware::Browser,
    reconnect: reconnect::State,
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
    emote_running: bool,
    freyja: crate::catalog::freyja::Playback,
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
    ) -> Self {
        let ctx = &cc.egui_ctx;
        configure(ctx);
        let mut a = Self::workspace(ctx);
        if restart {
            a.startup = window::Startup::AwaitFrame;
        }
        a.tray = crate::tray::Tray::new(cc);
        a.detect_devices();
        a.set_library(Library::load(route(a.pid).model));
        a.desk.dock = a.live_profile(Target::Dock);
        a.restore_profiles();
        a.first_macro();
        a.start_desktop();
        if !restart && !rollback && a.tray.is_some() && a.start_in_tray() {
            a.startup = window::Startup::ToTray(None);
        }
        a.updates.install = Some(install);
        if rollback {
            a.info("The update could not start. UnSynapsed restored the previous version.");
        }
        a
    }
    fn workspace(ctx: &Context) -> Self {
        Self::with_art(ctx, art::Artwork::load(ctx))
    }
    fn with_art(ctx: &Context, artwork: art::Artwork) -> Self {
        // Polling games and shortcuts shares one repaint callback per app.
        let repaint = ctx.clone();
        let wake = crate::wake::Wake::new(move || repaint.request_repaint());
        Self {
            devices: Default::default(),
            mixer: Default::default(),
            surround: None,
            #[cfg(target_os = "linux")]
            app_audio: Default::default(),
            playback: Default::default(),
            playback_errors: Default::default(),
            tray: None,
            notices: Default::default(),
            exit_after_io: false,
            close_after_edits: false,
            closing: false,
            startup: window::Startup::Normal,
            updates: Default::default(),
            firmware: Default::default(),
            worker: Worker::start(wake.clone()),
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
            wifi: Default::default(),
            artwork,
            desk: desktop::Desktop::default(),
            hardware: hardware::Browser::default(),
            reconnect: Default::default(),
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
            emote_running: false,
            freyja: Default::default(),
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
    }
    fn resolve_confirmation(&mut self, yes: bool) {
        let Some(mut job) = self.confirmation.take() else {
            return;
        };
        if !yes {
            if matches!(&job, Job::Button(..)) {
                self.resume.revision = None;
            }
            if let Job::Change(change) = job {
                self.cancel_live_change(change);
            }
            return;
        }
        if let Job::StoreButton(plan) = &mut job {
            plan.approve(&self.library);
        }
        if let Job::QuickLighting(plan) = &mut job {
            plan.approve_storage();
        }
        if !matches!(job, Job::Tracking(..)) || self.save_profile_tracking() {
            self.send(job);
        }
    }
    // Background links don't own a UI completion, but must pin the same
    // physical arrival as an interactive edit.
    fn submit(&mut self, job: Job) -> anyhow::Result<RequestId> {
        let arrival = job.profile_pid().and_then(|pid| self.hardware.arrival(pid));
        self.worker.submit_on(job, arrival)
    }
    fn send(&mut self, job: Job) {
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
        if self.hardware.lighting_disabled && job.writes_lighting() {
            if matches!(
                job,
                Job::ReviewOnboard(_) | Job::StoreOnboard(_) | Job::Memory(_) | Job::Apply(..)
            ) {
                self.info("This profile includes lighting. Enable Manage device lighting in Settings → UnSynapsed to write it, or change individual settings instead.");
            } else {
                self.msg = "Manage device lighting is off in Settings → UnSynapsed.".into();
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
        if let Job::Button(t, Some(edit)) = &job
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
                | Job::Cooling(_)
                | Job::Fans(_)
                | Job::Screen(_)
                | Job::LightingRule(_)
                | Job::Change(_)
                | Job::Controller(..)
                | Job::Oled(_)
                | Job::Emote(_)
                | Job::Switchblade(..)
                | Job::Freyja(_)
                | Job::SampleSurface(_)
                | Job::ReviewStaticColor(_)
                | Job::QuickLighting(_)
                | Job::Boss(_)
                | Job::Button(..)
                | Job::StoreButton(_)
                | Job::LiveButtons(_)
                | Job::Polling(_)
                | Job::ReviseRate(..)
                | Job::StopRate(..)
                | Job::Wheel(..)
        );
        if self.pending.is_some() {
            let message = "Another device operation is in progress. Try again after it finishes.";
            if browser {
                self.hardware.message = message.into()
            } else {
                self.msg = message.into()
            }
            return;
        }
        let sampling = matches!(job, Job::Controller(..));
        let opened = matches!(job, Job::Open(_));
        let keys = matches!(job, Job::ReadKeys(..));
        let preparing = matches!(job, Job::PrepareDelete(_));
        let reviewing = matches!(job, Job::ReviewOnboard(_) | Job::ExportOnboard(..));
        let storing = matches!(job, Job::StoreOnboard(_));
        let scan = matches!(job, Job::Upload(..))
            || matches!(&job, Job::Apply(_, _, local) if !local.is_empty());
        let importing = matches!(job, Job::Import(_));
        let inspect = if let Job::Inspect(pid) = &job {
            Some(*pid)
        } else {
            None
        };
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
                    Job::SelectMap(target, ..) => *target == pid,
                    Job::CalibrateKeys(req) => req.pid == pid && !req.reads_only(),
                    Job::Actuation(req) => req.pid == pid && temporary,
                    Job::PowerLight(request) => temporary && request.pid == pid,
                    Job::Cooling(r) => temporary && r.pid == pid,
                    Job::Fans(r) => temporary && r.pid == pid,
                    Job::SampleSurface(r) => r.pid == pid,
                    Job::Change(change) => temporary && change.pid == pid,
                    Job::Boss(_) => temporary && pid == crate::product::boss::MODEL,
                    Job::Button(target, _) => temporary && target.pid == pid,
                    Job::StoreButton(plan) => plan.target().pid == pid,
                    Job::Inspect(id) => temporary && *id == pid,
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
        if let Job::Button(target, Some(_)) = &job {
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
        if sampling {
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
        self.pending_turn = None;
        self.pending = None;
        self.hardware.oled_progress = None;
        self.scan = None;
        self.online = false;
        self.editor.loading = false;
        let reason = "Device worker stopped. Reopen UnSynapsed to reconnect.";
        self.firmware.stopped(reason);
        self.pair.checked(Err(reason.into()));
        self.pair.finished(Err(reason.into()));
        self.msg = reason.into();
        self.hardware.message = reason.into();
    }
    fn ready(&self) -> bool {
        self.online && self.pending.is_none()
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
            let ask = section == Section::All || !local.is_empty();
            let job = Job::Apply(section, Box::new(self.p.clone()), local);
            if ask {
                self.confirmation = Some(job);
            } else {
                self.send(job);
            }
        }
    }
    fn connect_editor(&mut self, pid: u16, snapshot: Snapshot, library: anyhow::Result<Library>) {
        self.switching.local.remove(&WIRED);
        self.switching.local.remove(&DOCK);
        self.clear_onboard();
        self.writes = Default::default();
        let model = route(pid).model;
        // The dashboard becomes interactive before the connection finishes.
        // A late read or transport change must not undo the user's view.
        let same_model = route(self.pid).model.key == model.key;
        if same_model {
            self.pin_mouse_draft();
        }
        if !same_model || self.plate > model.plates.len() {
            self.plate = model.plates.len();
        }
        if !same_model || !model.has_key(self.selected) {
            self.selected = 2;
            self.shift = false;
        }
        self.pid = pid;
        self.online = true;
        self.snap = snapshot;
        self.set_library(library);
        self.show_device_settings();
        self.select_after_read();
        self.zone = model.zones.first().map_or(4, |v| v.0);
    }

    fn disconnect_mouse(&mut self) {
        self.remembered = Default::default();
        self.disconnect_linked_inputs(self.pid);
        self.studio.switching(WIRED, self.pid);
        self.resume.disconnect(self.pid);
        self.switching.local.remove(&WIRED);
        self.notices.disconnected(self.pid);
        self.clear_onboard();
        self.switching.disconnect(self.pid);
        self.online = false;
        self.snap.battery = None;
        self.snap.charging = false;
        self.snap.rules.clear();
        self.writes = Default::default();
        if matches!(
            self.confirmation.as_ref(),
            Some(
                Job::Assign(..)
                    | Job::Activate(..)
                    | Job::Tracking(..)
                    | Job::Apply(..)
                    | Job::Upload(..)
                    | Job::Delete(..)
                    | Job::StoreOnboard(..)
            )
        ) {
            self.confirmation = None;
        }
        self.msg = "Disconnected. Reconnect and refresh to read the mouse.".into();
    }
    fn disconnect_catalog(&mut self, pid: u16) {
        self.disconnect_linked_inputs(pid);
        self.resume.disconnect(pid);
        self.mixer.clear(pid);
        #[cfg(target_os = "linux")]
        for session in self.app_audio.values().filter(|s| s.route.pid == pid) {
            session.stop();
        }
        self.notices.disconnected(pid);
        self.studio.disconnected(pid);
        self.disconnect_stand(pid);
        if let Some(session) = &self.surround
            && session.route.pid == pid
        {
            session.stop();
        }
        self.stop_playback(pid);
        self.playback_errors.remove(&pid);
        self.product.disconnected(pid);
        self.switching.disconnect(pid);
        if self.wheel_monitor == Some(pid) {
            self.wheel_monitor = None;
            self.product.wheel_stopped();
        }
        self.cancel_rate_edit(pid);
        self.hardware.polling.remove(&pid);
        let confirmed = match self.confirmation.as_ref() {
            Some(Job::Change(c)) => Some(c.pid),
            Some(Job::PowerLight(r)) => Some(r.pid),
            Some(Job::Cooling(r)) => Some(r.pid),
            Some(Job::Fans(r)) => Some(r.pid),
            Some(Job::Screen(r)) => Some(r.before.pid),
            Some(Job::Oled(r)) => Some(r.pid),
            Some(Job::SampleRate(r, _)) => Some(r.pid),
            Some(Job::Button(t, ..)) => Some(t.pid),
            Some(Job::StoreButton(plan)) => Some(plan.target().pid),
            Some(Job::LiveButtons(r)) => Some(r.plan.pid),
            Some(Job::Polling(r)) => Some(r.pid),
            Some(Job::Memory(r)) => Some(r.pid()),
            Some(Job::Wheel(id, ..)) => Some(*id),
            Some(Job::QuickLighting(v)) => Some(v.pid),
            _ => None,
        };
        if confirmed == Some(pid) {
            self.confirmation = None;
            self.info("The device connection changed. Review the setting again.");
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
            let resuming = event.finish(&mut self.resume.activating);
            let tray_request = event.finish(&mut self.switching.tray_request);
            let dock_write = completed
                .then(|| self.switching.dock_write.take())
                .flatten();
            if completed {
                self.confirm_mouse_edit(&event.reply);
                self.confirm_restore_edits(&event.reply);
                self.confirm_revision(&event.reply);
            }
            if let Some(id) = event.completed {
                self.resume_inspected(id, &event.reply);
                self.shortcuts.finish_device_step(id, &event.reply);
            }
            let turn = if completed {
                self.pending_turn.take()
            } else {
                None
            };
            event.finish(&mut self.scan);
            self.finish_rate_edit(completed, &event.reply);
            match event.reply {
                #[cfg(windows)]
                Reply::InputSupport(pid, report) => {
                    if completed
                        && self.hardware.selected == Some(pid)
                        && self.hardware.connected.contains(&pid)
                    {
                        self.info(report);
                    }
                }
                #[cfg(windows)]
                Reply::LightingOwner(pid, result) => match result {
                    Ok(mode) => {
                        self.hardware.owners.insert(pid, mode);
                        self.msg = if mode == crate::catalog::dynamic_lighting::Owner::Windows {
                            "Device released to Windows. Enable Dynamic Lighting in Windows Settings.".into()
                        } else {
                            "UnSynapsed can control this device’s lighting again.".into()
                        };
                    }
                    Err(error) => self.msg = error,
                },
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
                Reply::LightingRules(status) => self.hardware.lighting_rules = status,
                Reply::PowerRules(status) => self.hardware.power_rules = status,
                Reply::Cooling(status) => self.hardware.fan_rules = status,
                Reply::Fans(status) => self.hardware.fan_sessions = status,
                Reply::ScreenStatus(pid, value) => {
                    if self.hardware.selected == Some(pid) {
                        self.hardware.screen = Some(value);
                        if self.hardware.message == "Waiting for the device…" {
                            self.hardware.message.clear();
                        }
                    } else if let Err(message) = value {
                        self.msg = message;
                    }
                }
                Reply::PowerChanged(pid, changes) => {
                    if self.hardware.selected == Some(pid) {
                        for (c, next) in changes {
                            if let Some((_, read, edit)) =
                                self.hardware.readings.iter_mut().find(|(k, _, _)| *k == c)
                            {
                                *read = Ok(next);
                                *edit = Some(next);
                            }
                        }
                    }
                }
                Reply::LightingRule(pid, result) => {
                    let msg = match result {
                        Ok(true) => "Lighting rules active while UnSynapsed is running.".into(),
                        Ok(false) => "Lighting rules stopped.".into(),
                        Err(e) => format!("Couldn’t update lighting rules. {e}"),
                    };
                    if self.hardware.selected == Some(pid) {
                        self.hardware.message = msg;
                    } else {
                        self.msg = msg;
                    }
                }
                Reply::Scene(result) => self.scene_result(result),
                Reply::SceneTokens(tokens) => self.studio.tokens(&tokens),
                Reply::Switched(result) => self.switched(result),
                Reply::ObservedDpi(change) => self.notify_dpi(change.pid, change.slot, change.dpi),
                Reply::CalibrateKeys(pid, result) => self.switch_calibration_reply(pid, result),
                Reply::Actuation(pid, result) => self.product.switches.received(pid, result),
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
                    Err(e) => self.info(e),
                },
                Reply::ActivationUpload(request) => {
                    if resuming {
                        self.msg =
                            "Select the local profile to review its missing onboard macros.".into();
                    } else if completed
                        && self.current_activation(&request)
                        && self.confirmation.is_none()
                    {
                        self.confirmation = Some(Job::Activate(request, true));
                    } else {
                        self.info("The profile changed. Select it again to review macro uploads.");
                    }
                }
                Reply::Activated(request, s, keys) => {
                    if completed {
                        self.activated_mouse(*request, *s, keys);
                    }
                }
                Reply::Sensitivity(result) => match result {
                    Ok(change) => {
                        self.notify_dpi(change.pid, change.slot, change.dpi);
                        if self.online && self.pid == change.pid && self.snap.slot == change.slot {
                            self.snap.dpi = change.dpi;
                        } else if self.hardware.selected == Some(change.pid) {
                            self.hardware.queue_read(change.pid);
                        }
                    }
                    Err(e) => self.msg = e,
                },
                Reply::SlotChanged(snapshot) => {
                    let changed = self.current_mouse_slot().is_some()
                        && self.current_mouse_slot() != snapshot.active_key();
                    self.slot_changed(*snapshot);
                    if changed {
                        self.remember_physical(self.pid);
                    }
                    self.follow_mouse_rules();
                }
                Reply::CatalogUpload(t, edit) => {
                    if completed
                        && self.confirmation.is_none()
                        && self.current_button_upload(t, &edit)
                    {
                        self.confirmation = Some(Job::Button(t, Some(*edit)));
                        self.hardware.message =
                            "Saved locally. The device needs a new macro.".into();
                    } else {
                        self.info("Saved locally. The device or profile changed. Review this button again.");
                    }
                }
                Reply::AssignmentUpload(request) => {
                    if completed
                        && self.ready()
                        && self.confirmation.is_none()
                        && self.current_assignment(&request)
                    {
                        self.confirmation = Some(Job::Assign(request, true));
                    } else {
                        self.info("The profile or connection changed. Save the assignment again to write it.");
                    }
                }
                Reply::Dock(result) => self.pair.checked(result),
                Reply::Found(id, choices) => {
                    if self.pending == Some(id) {
                        self.pair.found = Some((id, choices));
                    }
                }
                Reply::Unpaired(result) => {
                    // The receiver can stay connected after its child is gone.
                    // An ambiguous unpair also requires a fresh read.
                    if let Some(pid) = self.pair.removing() {
                        if self.online
                            && (crate::routes::paired_route(self.pair.receiver, pid)
                                .is_some_and(|r| r.id == self.pid)
                                || (self.pid == pid
                                    && self.hardware.radios.get(&pid) == Some(&self.pair.receiver)))
                        {
                            self.disconnect_mouse();
                        }
                        if self.hardware.radios.get(&pid) == Some(&self.pair.receiver) {
                            self.disconnect_catalog(pid);
                        }
                    }
                    self.pair.unpaired(result);
                    if self.online {
                        self.discover();
                    } else {
                        self.detect_devices();
                    }
                }
                Reply::Paired(result) => {
                    let matched = result
                        .as_ref()
                        .ok()
                        .and_then(|mouse| crate::routes::paired_route(self.pair.receiver, *mouse));
                    self.pair.finished(result);
                    self.discover();
                    if let Some(r) = matched {
                        self.send(Job::Open(r.id));
                    }
                }
                Reply::Tracking(now) => {
                    self.msg = format!("Current tracking · {}", now.label());
                    if self.p.tracking == self.snap.profile.tracking && self.p.name == "On mouse" {
                        self.p.tracking = now.clone();
                        self.p.has_tracking = true;
                    }
                    self.snap.profile.has_tracking = true;
                    self.snap.profile.tracking = now.clone();
                    self.snap.tracking = Some(now);
                }
                Reply::LightingStopped(rules, msg) => {
                    self.snap.rules = rules;
                    self.msg = msg;
                }
                Reply::RateStopped(msg) => {
                    self.snap.profile.smart = false;
                    self.snap.profile.eco = false;
                    self.snap.cap_threshold = None;
                    self.snap.hz = None;
                    self.info(&msg);
                    self.msg = msg;
                }
                Reply::Polling(pid, rules, status) => {
                    self.update_polling_rows(pid, &rules, &status);
                    if rules.is_empty() {
                        self.hardware.polling.remove(&pid);
                    } else {
                        self.hardware.polling.insert(pid, rules);
                    }
                    if self.hardware.selected == Some(pid) && (completed || !status.is_empty()) {
                        self.hardware.message = status;
                    }
                }
                Reply::HeadsetPresence(unit, result) => self.reconnect.presence(unit, result),
                Reply::SettingsRestored(unit, result) => self.settings_restored(unit, result),
                Reply::Products(result, explicit) => {
                    if let Ok(scan) = &result {
                        self.reconnect.inventory(scan);
                        for pid in self.hardware.lost_connections(scan) {
                            self.disconnect_catalog(pid);
                            if self.online && route(self.pid).pid == pid {
                                self.disconnect_mouse();
                            }
                        }
                        if self.online
                            && !scan.usb.contains(&route(self.pid).pid)
                            && !scan.radios.contains_key(&self.pid)
                        {
                            self.disconnect_mouse();
                        }
                    }
                    let detect = explicit && std::mem::take(&mut self.connect_after_scan);
                    if let Ok(scan) = &result {
                        self.queue_catalog_resume(scan);
                    }
                    let reconnect = self.hardware.selected.filter(|pid| {
                        self.page == Screen::Product
                            && (!self.hardware.connected.contains(pid)
                                || result.as_ref().is_ok_and(|r| {
                                    r.radios.get(pid) != self.hardware.radios.get(pid)
                                        || r.shared_dock != self.hardware.shared_dock
                                            && (*pid == crate::model::DOCK
                                                || r.radios.get(pid) == Some(&crate::model::DOCK))
                                }))
                    });
                    self.hardware.refresh(result, detect);
                    if self.online {
                        self.hardware.arriving = None;
                    }
                    self.retain_firmware_target();
                    if let Some(pid) = reconnect {
                        self.hardware.queue_read(pid);
                    }
                    self.switching
                        .observed
                        .retain(|pid, _| self.hardware.connected.contains(pid));
                    if detect && self.pending.is_none() {
                        if let Some(r) = self.hardware.editor_route() {
                            self.hardware.arriving = None;
                            self.send(Job::Open(r.id));
                        } else {
                            self.msg = if !self.hardware.message.is_empty() {
                                self.hardware.message.clone()
                            } else if self.hardware.connected.is_empty()
                                && self.hardware.units.is_empty()
                            {
                                "No devices detected. Browse Devices & Modules to work offline."
                                    .into()
                            } else {
                                "Device list refreshed.".into()
                            };
                            self.desk.last_status.clone_from(&self.msg);
                        }
                    }
                }
                Reply::Boss(outcome) => {
                    let selected = self.hardware.selected == Some(crate::product::boss::MODEL);
                    if selected {
                        self.product.invalidate_boss();
                    }
                    match outcome {
                        Ok(_) if selected => {
                            self.hardware.message = "Boss Key confirmed on the mouse.".into()
                        }
                        Ok(_) => {}
                        Err(e) => {
                            if selected {
                                self.hardware.message =
                                    "Saved locally. Check the mouse assignments.".into();
                            }
                            self.info(format!("Boss Key was saved locally. {e}"));
                        }
                    }
                }
                Reply::Button(target, result, write, review) => {
                    if let Some(turn) = turn
                        && write
                        && let Ok(bytes) = &result
                    {
                        self.confirm_turn(turn, target, *bytes);
                    }
                    if completed && self.hardware.selected == Some(target.pid) {
                        self.receive_catalog_button(target, result, write, review);
                    }
                }
                Reply::ButtonStored(target, result) => {
                    let message = match result {
                        Ok(slot) => format!("Button verified in onboard slot {slot}."),
                        Err(e) => {
                            if self.hardware.selected == Some(target.pid) {
                                self.product.forget_button(target);
                            }
                            self.info(format!("Check the stored assignment before retrying. {e}"));
                            "Review the button in Onboard profiles.".into()
                        }
                    };
                    if self.hardware.selected == Some(target.pid) {
                        self.hardware.message = message;
                    } else {
                        self.msg = message;
                    }
                }
                Reply::SpeakerPreset(pid, result) => self.preset_received(pid, result),
                Reply::Speakers(write, result) => self.speakers_received(write, result),
                Reply::Mic(result) => match result {
                    Ok(message) => self.msg = message,
                    Err(e) => self.info(e),
                },
                Reply::SampleRate(pid, profile, result) => self.received_rate(pid, profile, result),
                Reply::Pod(result) => {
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
                Reply::Freyja(result) => {
                    self.hardware.message = result.map(String::from).unwrap_or_else(|e| e);
                }
                Reply::Switchblade(unit, result) => {
                    let message = match result {
                        Ok(1) => "Sent one image. This display has no read-back.".into(),
                        Ok(count) => format!("Sent {count} images. This display has no read-back."),
                        Err(error) => error,
                    };
                    if self.hardware.selected == Some(unit.pid)
                        && self.hardware.arrivals.get(&unit.pid) == Some(&unit)
                    {
                        self.hardware.message = message;
                    } else {
                        self.info(message);
                    }
                }
                Reply::Emote(result) => {
                    self.hardware.message = match result {
                        Ok(playing) => {
                            self.emote_running = playing;
                            if playing {
                                "Playing on the microphone while UnSynapsed is running.".into()
                            } else {
                                "Display updated. The microphone has no read-back.".into()
                            }
                        }
                        Err(e) => {
                            self.emote_running = false;
                            e
                        }
                    };
                }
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
                Reply::Controls(pid, result) => {
                    self.verify_keyboard_blocks(pid, result.as_ref().ok());
                    if crate::catalog::strips::spec(pid).is_some() {
                        self.studio.refresh_ports(pid);
                    }
                    self.hardware.received(pid, result);
                }
                Reply::MapStatus(pid, id, held) => {
                    self.msg = if held {
                        format!("Keymap {id} · Release the shortcut to switch back.")
                    } else {
                        format!("Back to keymap {id}.")
                    };
                    self.notify_map(pid, id);
                }
                Reply::Memory(pid, result) => {
                    if !self.finish_cycle(pid, &result)
                        && let Some(result) = self.macro_review_reply(pid, result)
                    {
                        self.catalog_memory_received(pid, result);
                    }
                }
                Reply::CatalogSlot(pid, slot, key) => {
                    let changed = self
                        .switching
                        .observed
                        .get(&pid)
                        .is_some_and(|old| *old != slot);
                    if self.switching.observed.get(&pid) != Some(&slot)
                        || self.switching.identities.get(&pid) != key.as_ref()
                    {
                        self.stop_playback(pid);
                    }
                    self.catalog_slot(pid, slot, key);
                    if changed {
                        self.remember_physical(pid);
                        self.polling_profile_selected(pid);
                    }
                }
                Reply::UsbMode(pid, mode) => {
                    self.hardware.received(pid, Ok(vec![]));
                    if self.hardware.selected == Some(pid) {
                        self.hardware.message = format!(
                            "{} mode requested. Refresh controls when your controller reconnects.",
                            mode.label()
                        );
                    }
                }
                Reply::StreamLevel(pid, n, result) => {
                    let ok = result.is_ok();
                    self.hardware.received(pid, result);
                    if ok && self.hardware.selected == Some(pid) {
                        self.hardware.message = format!(
                            "Controller acknowledged brightness {n}/10. Check the display to confirm."
                        );
                    }
                }
                Reply::StaticColorReview(pid, result) => {
                    if self.hardware.selected == Some(pid) && self.product.opened(pid) {
                        match result {
                            Ok(plan)
                                if self.confirmation.is_none()
                                    && plan.storage().is_some()
                                    && self.static_color_request(pid).as_ref()
                                        == plan.storage() =>
                            {
                                self.confirmation = Some(Job::QuickLighting(plan));
                            }
                            Ok(_) => {
                                self.hardware.message =
                                    "Review expired. Check the active profile and color.".into()
                            }
                            Err(e) => self.hardware.message = e,
                        }
                    }
                }
                Reply::QuickLighting(pid, slot, result) => {
                    let ok = result.is_ok();
                    self.hardware.received(pid, result);
                    if ok && self.hardware.selected == Some(pid) {
                        self.hardware.message = if let Some(slot) = slot {
                            format!("Static color verified in onboard slot {slot}.")
                        } else if pid == crate::catalog::system::static_frame::PID {
                            "Lighting command acknowledged. Check the keyboard for the result."
                                .into()
                        } else {
                            "Live lighting verified. Onboard profile settings unchanged.".into()
                        };
                    }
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
                Reply::Connected(pid, mut s) => {
                    let arrived = !self.online || self.pid != pid;
                    self.hardware.arriving = None;
                    if route(pid).paired().is_some() {
                        self.hardware.paired_routes.insert(pid);
                    }
                    let model = route(pid).model;
                    s.previous_names =
                        Library::remember_labels(model, &s.names).unwrap_or_default();
                    self.connect_editor(pid, *s, Library::load(model));
                    if arrived && self.load_error.is_none() {
                        self.queue_mouse_resume();
                        self.queue_settings(Target::Mouse);
                        self.queue_settings(Target::Dock);
                    }
                    self.notice.clear();
                    self.msg = if self.snap.unavailable.is_empty() {
                        // A routine refresh updates the status line without raising a toast.
                        let status = String::from("Settings read from device.");
                        self.desk.last_status.clone_from(&status);
                        self.desk.until = 0.;
                        status
                    } else {
                        format!("Could not read {}", self.snap.missing_text())
                    };
                }
                Reply::Updated(mut s, msg, uploaded, keys) => {
                    if !self.desk.assignment
                        && let Some((key, id)) = uploaded
                        && key == u16::from(self.selected) + 256 * u16::from(self.shift)
                        && self.action.kind.is_macro()
                        && s.ids.contains(&id)
                    {
                        self.action.value = id;
                    }
                    s.previous_names = Library::remember_labels(route(self.pid).model, &s.names)
                        .unwrap_or_default();
                    self.refresh_settings(*s, keys);
                    if let Some(profile) = dock_write {
                        self.dock_activated(*profile);
                    }
                    self.msg = if self.snap.unavailable.is_empty() {
                        msg
                    } else {
                        format!("{} • Could not read {}", msg, self.snap.missing_text())
                    };
                }
                Reply::DeleteReady(ticket) => {
                    if !completed || !self.ready() || self.confirmation.is_some() {
                        self.msg = "Deletion cancelled. Select the onboard macro again.".into();
                    } else if !self.snap.ids.contains(&ticket.id)
                        || self
                            .snap
                            .names
                            .get(&ticket.id)
                            .is_some_and(|old| old != &ticket.name)
                    {
                        self.msg =
                            "The onboard macro changed. Refresh the mouse before deleting.".into();
                    } else {
                        self.msg = "Review the onboard macro before deleting it.".into();
                        self.confirmation = Some(Job::Delete(ticket));
                    }
                }
                Reply::Imported(id, seq) => {
                    self.editor.loading = false;
                    let local = self
                        .library
                        .macros
                        .iter()
                        .find(|m| {
                            m.name == seq.name
                                && m.resolved(&self.library.macros)
                                    .is_ok_and(|s| s.matches_onboard(&seq))
                        })
                        .cloned();
                    let saved = local.is_some();
                    self.open_sequence(local.unwrap_or(seq), saved);
                    self.editor.onboard = Some(id);
                    self.msg = if saved {
                        "Matches the local copy.".into()
                    } else {
                        "Loaded from the mouse. Use Save to keep a local copy.".into()
                    };
                }
                Reply::WriteFailed(msg) => {
                    self.writes = Default::default();
                    // A failed Apply or upload can need attention even when
                    // transient status messages are turned off.
                    self.info(&msg);
                    self.hardware.message.clone_from(&msg);
                    self.msg = msg;
                }
                Reply::Error(msg) => {
                    if completed {
                        self.onboard_review_failed(&msg);
                        self.editor.loading = false;
                        self.hardware.message.clone_from(&msg);
                    }
                    self.msg = msg;
                }
                Reply::Tick(power, charging, hz, status) => {
                    self.snap.battery = power;
                    self.snap.charging = charging;
                    self.snap.hz = hz;
                    self.notice = status
                }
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
                .map_or("Button", |v| v.1)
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
            app.action_options(ui, model.max_dpi);
            app.assignment_buttons(ui, footer, key);
        }) && !self.defer_assignment(assignment::Leave::Close)
        {
            self.desk.assignment = false;
            self.reset_assignment_link();
        }
    }

    fn action_options(&mut self, ui: &mut Ui, max_dpi: u16) {
        use ActionKind::*;
        let key = u16::from(self.selected) + 256 * u16::from(self.shift);
        if let Some(original) = crate::product::defaults::mouse(key) {
            let text = original
                .encode()
                .map(|r| describe(&r, |_| String::new()))
                .unwrap_or_default();
            if small(ui, format!("Default · {text}"))
                .on_hover_text("Restore this switch’s onboard action on Save")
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
        heading(ui, name);
        ui.spacing_mut().combo_width = 204.;
        if let Some(next) = self.assignment_actions(ui, false, WIRED, &self.action.clone()) {
            self.action = next;
            self.local_macro = None;
        }
        if !kind.is_macro() && !matches!(kind, Shortcut | TurboKey) {
            ComboBox::from_id_salt("action")
                .selected_text(kind.label())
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
                            .selectable_label(kind == option, option.label())
                            .clicked()
                        {
                            self.choose_action(option);
                        }
                    }
                });
        }
        let mut queue = false;
        let mut button6 = false;
        ui.vertical(|ui| {
            let a = &mut self.action;
            match a.kind {
                Mouse | TurboMouse | WheelMode | DoubleClick => {
                    button6 = assignment::mouse_output(
                        ui,
                        a,
                        assignment::MOUSE,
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
                        caption(ui, "Local macro · checked on Save");
                    }
                    if !self.snap.ids.contains(&a.value)
                        && self.snap.display_name(a.value).is_some()
                    {
                        caption(
                            ui,
                            "Previous slot. Choose the current onboard copy to reassign.",
                        );
                    }
                    let old = a.clone();
                    playback_options_for(
                        ui,
                        a,
                        !matches!(key as u8, 9 | 10),
                        self.local_macro.is_some() && assignment::mouse_kind(key, Shortcut),
                    );
                    if a.kind == MacroQueue && old.kind != MacroQueue {
                        *a = old;
                        queue = true;
                    }
                }
                Dpi => choice(ui, "dpi", DPI, &mut a.value),
                Profile => choice(ui, "slot", SLOTS, &mut a.value),
                Media => choice(ui, "media", MEDIA, &mut a.value),
                DpiClutch => {
                    ui.add(
                        DragValue::new(&mut a.value)
                            .range(100..=max_dpi)
                            .suffix(" DPI"),
                    );
                }
                DpiStage | ProfileSlot => {
                    ui.add(DragValue::new(&mut a.value).range(1..=5));
                }
                ScrollStage => choice(ui, "scroll-stage", &input::SCROLL[2..], &mut a.value),
                Perfect180 | Controller | NativeDefault | Disabled | SavedSetting | HyperShift
                | LocalKeymap => {}
            }
            if a.kind.is_turbo() {
                ui.add(
                    DragValue::new(&mut a.count)
                        .range(1..=50)
                        .clamp_existing_to_range(false)
                        .suffix(" / sec"),
                );
            }
        });
        if button6
            && let Some(binding) =
                self.propose(shortcuts::Destination::MouseButton6 { model: WIRED })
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
        if matches!(self.action.kind, Shortcut | TurboKey) {
            assignment::toggle_turbo(ui, &mut self.action, Shortcut, TurboKey);
        }
        if self.action.kind.is_macro()
            && ui
                .link(RichText::new("Configure Macros").underline().color(INK))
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
            if ui.add_sized([99., 26.], Button::new("CANCEL")).clicked() {
                self.desk.assignment = false;
            }
            let is_macro = self.action.kind.is_macro();
            let local = is_macro && self.action.value == 0 && self.local_macro.is_some();
            let target = self.button_target(key);
            let valid = target != assignment::MouseTarget::Stale
                && !self.shortcuts.unfinished()
                && self.action.kind != ActionKind::MacroQueue
                && key != 1
                && (local || (self.action.encode().is_ok() && (!is_macro || self.snap.names.contains_key(&self.action.value))));
            let (label, hint) = match target {
                assignment::MouseTarget::Local(name) => ("SAVE", format!("Save to “{name}” on this computer only.")),
                assignment::MouseTarget::Stale => ("SAVE", "Reopen this assignment or return to the original slot.".into()),
                assignment::MouseTarget::Current => match self.assignment_profile() {
                    Some(name) if self.mouse_preview() && !self.live_mouse() || !self.online => {
                        ("SAVE", format!("Save this button locally to “{name}”."))
                    }
                    Some(name) => (
                        "SAVE",
                        format!("Save this button to “{name}” and update the connected mouse."),
                    ),
                    None if self.online => (
                        "SAVE",
                        "Update this button on the mouse. Save a named profile to keep a local copy.".to_owned(),
                    ),
                    None => ("STAGE", "Save a named profile to keep this assignment locally.".to_owned()),
                },
            };
            let save = Button::new(RichText::new(label).color(if valid { BLACK } else { SOFT }))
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
                format!("The active slot changed. Save updates only the local “{name}” profile."),
            ),
            assignment::MouseTarget::Stale => caption(
                ui,
                "The original slot or assignment changed. Return to that slot or cancel and reopen the button.",
            ),
            assignment::MouseTarget::Current => {}
        }
        if self.button_target(key) == assignment::MouseTarget::Current
            && self.p.maps.contains_key(&key)
            && ui
                .link(
                    RichText::new("Use current mouse setting")
                        .color(SOFT)
                        .underline(),
                )
                .on_hover_text("Remove the profile override for this button.")
                .clicked()
        {
            self.save_assignment(key, None);
        }
        if self.selected == naga_v3_pro::RING_FINGER {
            caption(
                ui,
                "Unlock the switch beside right-click to use the ring finger button.",
            );
        }
        if matches!(
            self.action.kind,
            ActionKind::Profile | ActionKind::ProfileSlot
        ) {
            caption(
                ui,
                "Switches onboard slots. Save profiles to at least two slots using the memory chip above.",
            );
        }
        if self.online
            && self.button_target(key) == assignment::MouseTarget::Current
            && let Some(report) = self.snap.bindings.get(&key)
        {
            let actual = describe(report, |id| self.snap.macro_label(id));
            caption(ui, format!("Last read from mouse · {actual}"));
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
    ui.label("Playback Option");
    let choice = match *method {
        Multiple(_) => Multiple(2),
        x => x,
    };
    let selected = if ui.available_width() < 236. {
        match choice {
            Held => "Play while pressed",
            Toggle => "Toggle continuous",
            _ => choice.label(),
        }
    } else {
        choice.label()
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
                    .selectable_label(option == choice, option.label())
                    .clicked()
                    && option != choice
                {
                    *method = option;
                }
            }
        })
        .response
        .on_hover_text(method.label());
    if let Multiple(n) = method {
        ui.add(DragValue::new(n).range(2..=255).suffix(" times"));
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
            "Choose a macro".into()
        } else {
            snap.macro_label(*id)
        }
    });
    ComboBox::from_id_salt("macro")
        .width(206.)
        .truncate()
        .selected_text(name)
        .show_ui(ui, |ui| {
            overline(ui, "LOCAL MACROS");
            let mut names: Vec<_> = library.iter().collect();
            names.sort_by_key(|s| s.name.to_lowercase());
            if names.is_empty() {
                caption(ui, "Use Macro to create or import a macro.");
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
                    res.on_disabled_hover_text(e.to_string());
                }
            }
            if !snap.ids.is_empty() {
                ui.separator();
                overline(ui, "ON MOUSE");
                for &n in &snap.ids {
                    if ui.selectable_value(id, n, snap.macro_label(n)).clicked() {
                        *local = None;
                    }
                }
            }
        });
}
impl App {
    fn tick(&mut self, ctx: &Context) {
        self.replies();
        self.try_start_in_tray(ctx);
        self.wifi.poll(ctx);
        if let Some(error) = self.wifi.light_error() {
            self.info(error);
        }
        self.poll_surround(ctx);
        #[cfg(target_os = "linux")]
        self.poll_app_audio(ctx);
        self.poll_broadcast(ctx);
        self.guard_window_close(ctx);
        self.poll_tray(ctx);
        if self.page == Screen::Product && ctx.input(|i| i.viewport().minimized == Some(true)) {
            self.product.stop_video();
        }
        self.guard_mat(ctx);
        self.guard_controller(ctx);
        self.guard_switch_calibration(ctx);
        self.poll_notices(ctx);
        self.poll_shortcuts(ctx);
        self.run_devices(ctx);
        self.poll_update(ctx);
    }
}

impl eframe::App for App {
    fn logic(&mut self, ctx: &Context, _: &mut eframe::Frame) {
        self.tick(ctx);
    }

    fn ui(&mut self, root: &mut Ui, _: &mut eframe::Frame) {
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

        if !self.updates.modal()
            && !self.import_modal()
            && self.recorder.is_none()
            && !self.editor.loading
            && self.confirmation.is_none()
            && self.onboard.is_none()
            && self.profile_removal.is_none()
            && !self.profile_menu.busy()
            && self.profile_name.is_none()
        {
            let files: Vec<_> = root.ctx().input(|i| {
                i.raw
                    .dropped_files
                    .iter()
                    .map(|f| f.path().to_owned())
                    .collect()
            });
            if files.iter().any(|p| crate::studio::exchange::accepts(p)) {
                self.drop_lighting(&files);
            } else if files.iter().any(|p| crate::profile_file::accepts(p)) {
                self.drop_profiles(&files);
            } else if !files.is_empty() && self.drop_launch_target(&files) {
                // The active file field consumed the drop.
            } else if !files.is_empty()
                && matches!(self.page, Screen::Games | Screen::LinkedDevices)
            {
                self.drop_games(root.ctx(), files);
            } else if !files.is_empty() {
                self.go(Screen::Macro);
                self.import_paths(&files);
            }
        }
        if self.editor.armed.is_some() {
            self.on_the_fly(root);
            return;
        }
        if self.editor.game_take.is_some() {
            self.game_recording(root);
            return;
        }
        if let Some(recorder) = &mut self.recorder {
            let remaining = self.editor.record_at - root.input(|i| i.time);
            let stop = remaining > 0. && root.input(|i| self.editor.record.triggered(i));
            let recording = if stop {
                recorder.stop(&mut self.seq.steps)
            } else if remaining > 0. {
                root.ctx().request_repaint_after(Duration::from_millis(50));
                root.input(|i| i.focused && !i.key_pressed(Key::Escape))
            } else {
                recorder.capture(root.ctx(), &mut self.seq.steps, self.editor.take_movement)
            };
            CentralPanel::default().show(root, |ui| {
                ui.vertical_centered(|ui| {
                    ui.add_space(168.);
                    ui.label(
                        RichText::new(if remaining > 0. {
                            format!("Recording in {}…", remaining.ceil())
                        } else {
                            "Recording".to_owned()
                        })
                        .size(32.)
                        .color(GREEN),
                    );
                    ui.heading(format!("{} steps", self.seq.steps.len()));
                    ui.label("Press Esc to stop. Switching windows also stops recording.");
                    if let Some(s) = self.seq.steps.last() {
                        ui.monospace(s.label());
                    }
                });
            });
            if !recording {
                self.recorder = None;
                self.finish_recording();
                root.ctx().request_repaint()
            }
            return;
        }

        fit_window(root);
        let ctx = root.ctx().clone();
        let r = root.max_rect();
        root.painter().rect_filled(r, 0, BG);
        let mut header = child(root, r.with_max_y(r.top() + 126.), "header");
        if self.import_modal() || self.updates.modal() || self.onboard.is_some() {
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
        let mut body = child(root, r.with_min_y(r.top() + 126.), ("page", self.page));
        if self.import_modal() || self.updates.modal() || self.onboard.is_some() {
            body.disable();
        }
        if self.page == Screen::Macro {
            body.add_enabled_ui(!self.editor.loading, |ui| self.macros(ui));
        } else {
            scroll_page(
                &mut body,
                (
                    self.page,
                    (self.page == Screen::Product).then(|| self.product.scroll_key()),
                ),
                |ui| match self.page {
                    Screen::Dashboard => self.overview(ui),
                    Screen::Devices => self.hardware_page(ui),
                    Screen::Product => self.product_page(ui),
                    Screen::Customize => self.buttons(ui),
                    Screen::Performance => self.sensor(ui),
                    Screen::Pairing => self.pairing(ui),
                    Screen::Games => self.games(ui),
                    Screen::Settings => self.preferences(ui),
                    Screen::Lighting | Screen::DockLighting => self.lights(ui),
                    Screen::Power => self.power(ui),
                    Screen::Calibration => self.calibration(ui),
                    _ => {
                        ui.add_space(12.);
                        ui.horizontal_top(|ui| {
                            let width = if self.page == Screen::GamerRoom {
                                ui.available_width() - 40.
                            } else {
                                660.
                            };
                            ui.add_space(((ui.available_width() - width) * 0.5).max(10.));
                            ui.vertical(|ui| {
                                ui.set_width(width);
                                match self.page {
                                    Screen::Scrolling => {
                                        let (r, _) = ui
                                            .allocate_exact_size(vec2(660., 646.), Sense::hover());
                                        self.scroll_panel(ui, r.min + vec2(30., 0.));
                                    }
                                    Screen::Profiles => self.profiles(ui),
                                    _ => self.settings(ui),
                                }
                            });
                        });
                    }
                },
            );
        }
        if self.import_modal() {
            if dock {
                std::mem::swap(&mut self.p, &mut self.desk.dock);
            }
            self.import_screen(&ctx);
            return;
        }
        if self.desk.games_open {
            self.game_dialog(&ctx);
        }
        if dock {
            std::mem::swap(&mut self.p, &mut self.desk.dock);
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
        self.studio_dialog(&ctx);
        self.flush_edits(&ctx);
        self.onboard_dialog(&ctx);
        if let Some(message) = self.desk.message.clone() {
            let m = Modal::new(Id::new("info")).show(&ctx, |ui| {
                ui.set_width(420.);
                heading(ui, crate::APP_NAME);
                ui.label(message);
                command(ui, "Close").clicked()
            });
            if m.inner || m.should_close() {
                self.desk.message = None;
            }
        }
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
            egui_toast(&ctx, &self.msg);
            ctx.request_repaint_after(Duration::from_millis(250));
        }
        if !ctx.input(|i| i.viewport().maximized.unwrap_or(false)) {
            let b = Rect::from_min_size(r.max - Vec2::splat(15.), Vec2::splat(15.));
            let handle = root
                .interact(b, Id::new("resize"), Sense::drag())
                .on_hover_cursor(CursorIcon::ResizeNwSe);
            if handle.drag_started() {
                ctx.send_viewport_cmd(ViewportCommand::BeginResize(ResizeDirection::SouthEast));
            }
        }
        if let Some(upload) = &self.hardware.oled_progress {
            Modal::new(Id::new("oled-progress")).show(root.ctx(), |ui| {
                ui.set_width(300.);
                heading(ui, "Updating the display");
                ui.add_space(12.);
                let part = upload.fraction();
                ui.add(ProgressBar::new(part).show_percentage());
                ui.label(if part >= 1. {
                    "Verifying the display…"
                } else {
                    "Keep the device connected until verification finishes."
                });
            });
            root.ctx().request_repaint_after(Duration::from_millis(100));
        }
        self.tutorial(root.ctx());
        self.macro_dialog(root.ctx());
        self.macro_updates_dialog(root.ctx());
        self.wireless_dialogs(root.ctx());
        if let Some(job) = &self.confirmation {
            let message = match job {
                Job::Activate(ticket, true) => format!(
                    "“{}” needs macros that aren't on the mouse. Upload missing macros to onboard memory and activate the live buttons and DPI?\n\nCheck for exact matches and keep existing copies. New uploads use onboard storage.\n\n{}",
                    ticket.profile.name,
                    ticket
                        .macros
                        .iter()
                        .map(|m| format!("• {}", m.name))
                        .collect::<Vec<_>>()
                        .join("\n")
                ),
                Job::Wheel(pid, Some(edit)) => format!(
                    "Apply the {} wheel settings to 1532:{pid:04X}?\n\n{} → {} · {} enabled stages\nAcceleration {} · Browser detection {}\n\n{}These experimental settings may persist. If a transfer fails, earlier writes may remain.{}",
                    crate::catalog::PRODUCTS[pid].name,
                    edit.before.wheel.name(),
                    edit.wanted.name(),
                    edit.wanted.enabled.iter().filter(|&&on| on).count(),
                    if edit.accel { "on" } else { "off" },
                    if edit.browser { "on" } else { "off" },
                    if edit.replaces_custom() {
                        "This will replace the current Custom curves on the mouse. "
                    } else {
                        ""
                    },
                    if edit.browser {
                        " Browser detection checks foreground application names locally while UnSynapsed is running."
                    } else {
                        ""
                    }
                ),
                Job::Tracking(_, old, next) => format!(
                    "Change {} tracking from {} to {}? This experimental sensor setting may persist. The mouse will be read again to verify it.",
                    route(self.pid).model.name,
                    old.label(),
                    next.label()
                ),
                Job::StoreButton(plan) => self.stored_button_message(plan),
                Job::Button(t, Some(edit)) if edit.upload.is_some() => {
                    let retained = edit.upload.as_ref().unwrap().earlier();
                    let name = edit
                        .sequence
                        .as_ref()
                        .map_or("this macro", |s| s.name.as_str());
                    let previous = if retained.is_empty() {
                        "Existing macros will be kept.".into()
                    } else {
                        format!(
                            "Keep earlier macro IDs {} for other assignments.",
                            retained
                                .iter()
                                .map(u16::to_string)
                                .collect::<Vec<_>>()
                                .join(", ")
                        )
                    };
                    format!(
                        "Upload “{name}” to a free slot and assign it to {} button {} on {}?\n\nProfile · {}\n{previous}\n\nCancel keeps this edit local.",
                        if t.shift { "Hypershift" } else { "Standard" },
                        t.id,
                        crate::catalog::PRODUCTS[&t.pid].name,
                        edit.profile
                    )
                }
                Job::Button(t, Some(edit)) => format!(
                    "Change {} button {} on {} (1532:{:04X}) from “{}” to “{}”? This replaces the current assignment and may persist.",
                    if t.shift { "Hypershift" } else { "Standard" },
                    t.id,
                    crate::catalog::PRODUCTS[&t.pid].name,
                    t.pid,
                    describe(&edit.old, |n| format!("Onboard slot {n}")),
                    edit.sequence
                        .as_ref()
                        .map(|s| s.name.clone())
                        .unwrap_or_else(|| edit.binding.encode().map_or_else(
                            |_| "Invalid".into(),
                            |v| describe(&v, |_| "Macro".into())
                        ))
                ),
                Job::Polling(rule) => format!(
                    "Switch {} from {} Hz to {} Hz in full-screen apps? This PC remembers the rule for this profile and checks the device on reconnect. Stop switching to restore the desktop rate. Disconnecting during a switch may leave the last rate active.",
                    crate::catalog::PRODUCTS[&rule.pid].name,
                    rule.desktop,
                    rule.fullscreen
                ),
                Job::QuickLighting(plan) => plan.confirmation(),
                Job::Cooling(r) => r.confirmation(),
                Job::Fans(r) => r.confirmation(),
                Job::Screen(r) => r.confirmation(),
                Job::Oled(r) => r.confirmation(),
                Job::SampleRate(r, _) => {
                    use crate::catalog::levels::rates::label;
                    r.edit.as_deref().map_or_else(String::new,|e|format!("Set {} from {} to {}? Active audio apps may briefly lose sound while this device restarts. The new rate is also saved in this profile.",e.before.name,label(e.before.hz),label(e.next)))
                }
                Job::PowerLight(r) => format!(
                    "Use the saved lighting for “{}” on {}? The current power source will apply now. Changes to power and idle state will adjust lighting while UnSynapsed runs. Keyboard and lid settings can persist after exit.",
                    r.profile,
                    crate::catalog::PRODUCTS[&r.pid].name
                ),
                Job::Change(crate::catalog::Change {
                    next: crate::catalog::Value::UsbMode(m),
                    ..
                }) => m.confirmation(),
                Job::Change(c) if matches!(c.control, crate::catalog::Control::Laptop(_)) => {
                    let crate::catalog::Control::Laptop(field) = c.control else {
                        unreachable!()
                    };
                    format!(
                        "Change {} on {} from {} to {}? {}",
                        field.label(),
                        crate::catalog::PRODUCTS[&c.pid].name,
                        c.previous.display(),
                        c.next.display(),
                        field.warning()
                    )
                }
                Job::Change(crate::catalog::Change {
                    control: crate::catalog::Control::Cooler(part),
                    previous: crate::catalog::Value::Cooler(v),
                    next: crate::catalog::Value::Cooler(n),
                    ..
                }) => {
                    let detail = if *part == crate::catalog::hanbo::Part::Fan
                        && n.mode == crate::catalog::hanbo::Mode::Advanced
                    {
                        "The radiator uses your CPU temperature while UnSynapsed runs. Closing the app restores the prior preset if the setting still matches."
                    } else {
                        "Check the cooler and temperature readings after changing the setting."
                    };
                    format!(
                        "Change {} mode from {} to {}?\n\n{detail}",
                        part.label(),
                        v.title(*part),
                        n.title(*part)
                    )
                }
                Job::Change(c) if c.control == crate::catalog::Control::PerformanceMode => format!(
                    "Change {} from {} to {}? This affects cooling across all profiles. A fixed fan speed can increase temperatures under load. Use Auto for automatic cooling.",
                    crate::catalog::PRODUCTS[&c.pid].name,
                    c.previous.display(),
                    c.next.display()
                ),
                Job::Change(c) if matches!(c.control, crate::catalog::Control::Display(_)) => {
                    let warning = if matches!(
                        c.control,
                        crate::catalog::Control::Display(crate::catalog::display::Field::Input)
                    ) {
                        "Switching inputs can disconnect this screen. Use the monitor buttons to switch back."
                    } else {
                        "The picture may go blank briefly while the signal changes."
                    };
                    format!(
                        "Change {} on {} to {}? {warning}",
                        c.control.label(),
                        crate::catalog::PRODUCTS[&c.pid].name,
                        c.next.display()
                    )
                }
                Job::Change(crate::catalog::Change {
                    pid,
                    previous: crate::catalog::Value::Ports(was),
                    next: crate::catalog::Value::Ports(now),
                    ..
                }) => {
                    let changes = (0..6)
                        .filter(|&i| was.configured[i] != now.configured[i])
                        .map(|i| {
                            format!(
                                "Port {}   {} → {} LEDs",
                                i + 1,
                                was.length(i),
                                now.length(i)
                            )
                        })
                        .collect::<Vec<_>>()
                        .join("\n");
                    format!(
                        "Store the new counts on {}?\n\n{changes}\n\nOnly set counts for LEDs actually connected. Any live effect on this device will stop.",
                        crate::catalog::PRODUCTS[pid].name
                    )
                }
                Job::Change(c) if c.control == crate::catalog::Control::StreamBrightness => {
                    format!(
                        "Set the screen brightness on {} to {}? You’ll need to check the display. The current level cannot be read or restored automatically.",
                        crate::catalog::PRODUCTS[&c.pid].name,
                        c.next.display()
                    )
                }
                Job::Change(c) if matches!(c.next,crate::catalog::Value::Dynamic(v) if v.enabled&&v.mode==3) =>
                {
                    format!(
                        "Write the custom sensitivity curve to {}? UnSynapsed will back up all 250 values and check them after writing.",
                        crate::catalog::PRODUCTS[&c.pid].name
                    )
                }
                Job::Change(c) => format!(
                    "Change {} on {} ({}) from {} to {}? This experimental control can persist after you disconnect the device.",
                    c.control.label(),
                    crate::catalog::PRODUCTS[&c.pid].name,
                    crate::catalog::PRODUCTS[&c.pid].connection_id(),
                    c.previous.display(),
                    c.next.display()
                ),
                Job::Upload(m, _) => format!(
                    "Save “{}” into a new macro slot on the mouse? Existing macros are retained.",
                    m.name
                ),
                Job::Delete(ticket) => {
                    let warning = match ticket.references {
                        Some(0) => "No button assignments found.".to_owned(),
                        Some(n) => format!("Found {n} references across active and saved mappings. Any buttons using this macro will stop working."),
                        None => "The mouse could not confirm every assignment. Buttons using this macro will stop working.".to_owned(),
                    };
                    format!(
                        "Delete “{}” from onboard slot {}?\n\n{warning}\n\nThis cannot be undone. Your local library will stay intact.",
                        ticket.name, ticket.id,
                    )
                }
                Job::Assign(request, true) => format!(
                    "“{}” needs a new onboard macro slot. Upload it and assign it to {} · {}? Existing macros will be retained. Cancel leaves the mouse unchanged.",
                    request.name.as_deref().unwrap_or("This macro"),
                    if request.key >= 256 {
                        "Hypershift"
                    } else {
                        "Standard"
                    },
                    macros::button_label(route(self.pid).model, request.key)
                ),
                Job::Apply(section, p, local) => {
                    let name = self.profile_label(Target::Mouse);
                    let mut message = if p.target == Target::Dock {
                        format!("Write all lighting settings from “{}” to the dock?", p.name)
                    } else if *section == Section::Lights {
                        "Replace the lighting for all listed mouse zones? This can overwrite effects created by another application.".to_owned()
                    } else if *section == Section::Keys {
                        format!("Apply the button assignments shown for “{name}” to the mouse?")
                    } else if p.name == "On mouse" && name != p.name {
                        format!(
                            "Apply the current editor settings and the button assignments shown for “{name}” to the mouse?"
                        )
                    } else {
                        format!("Apply all settings from “{}” to the mouse?", p.name)
                    };
                    if *section == Section::All && p.has_tracking {
                        message.push_str(&format!(
                            "\nIncludes persistent sensor calibration ({})",
                            p.tracking.label()
                        ));
                    }
                    if !local.is_empty() {
                        message.push_str("\n\nUse exact onboard matches and write missing macros into new slots. Existing macros will be retained.");
                        for m in local {
                            message.push_str(&format!("\n• {}", m.name));
                        }
                    }
                    message.push_str("\n\nSome settings persist. If a later step fails, previous writes may remain.");
                    message
                }
                _ => String::new(),
            };
            let mut result = None;
            let mut use_one_line = match job {
                Job::Wheel(_, Some(change)) if cfg!(target_os = "windows") && change.browser => {
                    Some(change.high_resolution)
                }
                _ => None,
            };
            let id = Id::new("confirm");
            Modal::new(id)
                .area(Modal::default_area(id).anchor(Align2::CENTER_CENTER, Vec2::ZERO))
                .backdrop_color(Color32::from_black_alpha(126))
                .show(root.ctx(), |ui| {
                    ui.set_width(390.);
                    ui.set_max_width(390.);
                    heading(ui, if matches!(job, Job::Polling(_)) {
                        "Confirm Smart Polling"
                    } else {
                        "Confirm hardware change"
                    });
                    ScrollArea::vertical().max_height(310.).show(ui, |ui| {
                        if let Job::Polling(rule) = job {
                            caption(ui, crate::catalog::PRODUCTS[&rule.pid].name);
                            ui.add_space(10.);
                            ui.columns(3, |cols| {
                                cols[0].vertical_centered(|ui| {
                                    caption(ui, "Desktop");
                                    ui.label(RichText::new(format!("{} Hz", rule.desktop)).size(22.));
                                });
                                cols[1].vertical_centered(|ui| {
                                    ui.add_space(18.);
                                    ui.label(RichText::new("→").size(22.).color(GREEN));
                                });
                                cols[2].vertical_centered(|ui| {
                                    caption(ui, "Full-screen");
                                    ui.label(RichText::new(format!("{} Hz", rule.fullscreen)).size(22.).color(GREEN));
                                });
                            });
                            ui.add_space(8.);
                            ui.label("Automatically switch polling rates while UnSynapsed is running.");
                            if crate::catalog::PRODUCTS[&rule.pid].software_switching() {
                                caption(ui, "Software-based Smart Polling is provided by UnSynapsed. Compatibility varies by device and connection.");
                            }
                            caption(ui, "This rule follows the current profile. Stop it on this profile before disconnecting or changing physical slots to restore the desktop rate.");
                            caption(ui, "A change may persist after disconnection, a physical slot change or an error.");
                        } else {
                            ui.label(message);
                        }
                        if let Some(enabled) = &mut use_one_line {
                            ui.separator();
                            ui.checkbox(enabled, "Enable high-resolution scrolling for this session");
                            caption(ui, "Temporarily sets Windows wheel scrolling to one line for ALL mice while a listed application is active. UnSynapsed restores the previous value on switching away or exiting, or on the next launch after a crash, unless changed elsewhere.");
                        }
                    });
                    ui.add_space(10.);
                    ui.separator();
                    ui.add_space(6.);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if primary(ui, "Confirm", if let Job::StoreButton(plan) = job {
                            self.current_button_store(plan)
                        } else if matches!(job, Job::SampleRate(..) | Job::Screen(_) | Job::Cooling(_) | Job::Fans(_) | Job::PowerLight(_) | Job::Change(_) | Job::QuickLighting(_) | Job::Button(..) | Job::LiveButtons(_) | Job::Polling(_) | Job::StopRate(..) | Job::Wheel(..)) {
                            self.pending.is_none()
                        } else {
                            self.ready()
                        }) {
                            result = Some(true);
                        }
                        if ui.add(Button::new("Cancel").min_size(vec2(100., 32.))).clicked() {
                            result = Some(false);
                        }
                    });
                });
            if let (Some(value), Some(Job::Wheel(_, Some(change)))) =
                (use_one_line, &mut self.confirmation)
            {
                change.high_resolution = value;
            }
            if let Some(yes) = result {
                self.resolve_confirmation(yes);
            }
        }
        if self.pending.is_some() {
            root.ctx().request_repaint_after(Duration::from_millis(100))
        }
        self.update_dialog(root.ctx());
        focus::paint(root.ctx());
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
                    ui.label(msg);
                });
        });
}
