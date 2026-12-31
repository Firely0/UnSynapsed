//! Keep at most one completed foreground request in this editor. Scope
//! evidence is used only for equality checks, never for formatting.
use super::*;
use crate::catalog::levels::Flow;
use crate::catalog::{Control, Readings, Value, onboard};
use crate::worker::{Delivery, profiles::Active};

#[derive(PartialEq, Eq)]
pub(super) struct Scope {
    unit: Unit,
    source: games::Source,
    shared: bool,
    slot: Option<u8>,
    identity: Option<Slot>,
    profile: Option<String>,
    plate: Option<u8>,
}

impl Scope {
    fn same_attachment(&self, other: &Self) -> bool {
        self.unit == other.unit
            && self.source == other.source
            && self.shared == other.shared
            && self.plate == other.plate
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(in crate::ui) enum Audio {
    Channels(Flow),
    Default(Flow),
    Source,
    Rate,
}

impl Audio {
    fn label(self) -> &'static str {
        match self {
            Self::Channels(Flow::Capture) => "system microphone",
            Self::Channels(Flow::Playback) => "system audio",
            Self::Default(Flow::Capture) => "default input device",
            Self::Default(Flow::Playback) => "default output device",
            Self::Source => "microphone source",
            Self::Rate => "audio sample rate",
        }
    }
}

pub(super) struct Request {
    pub(super) device: Device,
    scope: Scope,
    action: &'static str,
    inspecting: bool,
    onboard_macro: bool,
    // Audio widgets load related channels as they become visible. A healthy
    // secondary lookup must not erase a failure on a different control.
    audio: Option<Audio>,
    supplemental: bool,
    control: Option<Control>,
    switching_to: Option<Slot>,
}

pub(in crate::ui) struct Completed {
    pub(super) request: Request,
    result: Outcome,
    status: Option<u8>,
    activation: Option<crate::catalog::buttons::live::Step>,
    equalizer: Option<(crate::catalog::bands::order::Step, bool)>,
    read: Option<(usize, usize)>,
    verification: Option<&'static str>,
    // Local UI only. This identifier is never written into the shared text.
    pub(in crate::ui) save_revision: Option<u64>,
    failed_controls: Vec<Control>,
    single_display: bool,
    charge_read_only: bool,
    unavailable: Option<usize>,
    // Opening or switching can establish a new active slot. Only retain that
    // operation if this exact result also made it into the current editor.
    selected: Option<(u8, Option<Slot>)>,
}

enum Outcome {
    Completed,
    CompletedWithWarning,
    Failed,
    Partial,
    Unavailable,
    Acknowledged,
    Reread,
    Unconfirmed,
    Different,
    Switched,
    SwitchedWithWarning,
    Requested,
}

impl Outcome {
    fn label(&self) -> &'static str {
        match self {
            Self::Completed => "completed",
            Self::CompletedWithWarning => "completed, warning",
            Self::Failed => "failed",
            Self::Partial => "partial read",
            Self::Unavailable => "controls unavailable",
            Self::Acknowledged => "acknowledged, value unconfirmed",
            Self::Reread => "unconfirmed, controls reread",
            Self::Unconfirmed => "unconfirmed",
            Self::Different => "device reported a different value",
            Self::Switched => "slot confirmed",
            Self::SwitchedWithWarning => "slot confirmed, warning",
            Self::Requested => "requested",
        }
    }
}

impl App {
    // A charging mouse can leave the awake editor list while its receiver
    // still reports the exact same physical slots. Keep only this historical
    // reading through that transition. Reports for active operations retain
    // the stricter awake-device checks below.
    fn dock_sleep_scope(
        &self,
        check: &unsynapsed_engine::lighting::SleepCheck,
        previous_plate: Option<u8>,
    ) -> Option<Scope> {
        let key = self.snap.active_key()?;
        // A scan during resume may have the same USB arrival but no
        // directory yet. Only retain the worker's historical reading in
        // that gap. Display still requires a fresh, awake child below.
        let slots = self
            .hardware
            .receiver_slots
            .get(&DOCK)
            .or(check.pairing.as_ref())?;
        if self.pid != DOCK || !check.matches(&key, slots) {
            return None;
        }
        Some(Scope {
            unit: self.report_unit(Device::Catalog(DOCK))?,
            source: games::Source::capture(self, DOCK, DOCK),
            shared: self.hardware.shared_dock,
            slot: Some(key.id),
            identity: Some(key),
            profile: self.library.selected.get(&Target::Mouse).cloned(),
            plate: self.hardware.plates.get(&DOCK).copied().or(previous_plate),
        })
    }

    pub(in crate::ui) fn remember_dock_sleep(
        &mut self,
        sample: Option<(Unit, unsynapsed_engine::lighting::SleepCheck)>,
    ) {
        self.report.before_sleep = sample.and_then(|(unit, check)| {
            let scope = self.dock_sleep_scope(&check, None)?;
            (scope.unit == unit).then_some((scope, check))
        });
    }

    pub(super) fn dock_sleep_report(&self) -> Option<unsynapsed_engine::lighting::SleepCheck> {
        let (scope, check) = self.report.before_sleep.as_ref()?;
        let device = Device::Mouse(DOCK);
        (self.report_unit(device)? == scope.unit
            && self.report_slot(device)? == check.slot
            && self.hardware.receiver_slots.get(&DOCK)?.status(DONGLE)
                == crate::pairing::Status::Awake
            && self.dock_sleep_scope(check, scope.plate)? == *scope)
            .then_some(*check)
    }

    pub(in crate::ui) fn failed_report_control(&self, pid: u16) -> Option<Control> {
        let last = self.report.last.as_ref()?;
        let control = last.request.control?;
        (last.request.device == Device::Catalog(pid)
            && matches!(
                last.result,
                Outcome::Failed | Outcome::Reread | Outcome::Unconfirmed | Outcome::Different
            )
            && last.request.current(self))
        .then_some(control)
    }
    pub(in crate::ui) fn failed_edit_label(&self, pid: u16, control: Control) -> String {
        if let Some(last) = self.current_report(Device::Catalog(pid))
            && last.request.control == Some(control)
            && matches!(last.result, Outcome::Reread)
        {
            let label = trf!("Unconfirmed {0} edit", tr(control.label()));
            if matches!(last.equalizer, Some((_, true))) {
                return trf!("{0}. Previous EQ table verified.", label);
            }
            return label;
        }
        tr("Change could not be verified. Read the device again").to_owned()
    }

    pub(in crate::ui) fn audio_report_button(&mut self, ui: &mut Ui, pid: u16, panel: Audio) {
        if self
            .current_report(Device::Catalog(pid))
            .is_some_and(|last| {
                last.request.audio == Some(panel) && matches!(last.result, Outcome::Failed)
            })
        {
            self.device_report_button(ui, Some(pid));
        }
    }

    pub(in crate::ui) fn switch_report_prompt(&self) -> bool {
        self.desk.message.as_deref() == Some(&self.msg)
            && self.report.last.as_ref().is_some_and(|last| {
                last.request.switching_to.is_some()
                    && matches!(last.result, Outcome::Failed | Outcome::SwitchedWithWarning)
                    && last.request.current(self)
            })
    }

    pub(in crate::ui) fn failed_onboard_macro_report(&self) -> bool {
        self.desk.message.as_deref() == Some(&self.msg)
            && self
                .current_report(Device::Mouse(self.pid))
                .is_some_and(Completed::failed_onboard_macro)
    }

    fn report_scope(&self, device: Device) -> Option<Scope> {
        let unit = self.report_unit(device)?;
        let pid = device.pid();
        // A dock edit through the dedicated link is pinned to the mouse's
        // current bank. Use it for expiry only, never for the dock report.
        let slot = if device == Device::Catalog(DOCK)
            && self.online
            && self.pid == DOCK
            && self.hardware.paired_routes.contains(&DOCK)
        {
            Some(self.snap.slot)
        } else {
            self.report_slot(device)
        };
        let (identity, profile) = match device {
            Device::Mouse(_) => (
                slot.and_then(|_| self.snap.active_key()),
                self.library.selected.get(&Target::Mouse).cloned(),
            ),
            Device::Catalog(DOCK) => (
                slot.and_then(|_| self.snap.active_key()),
                self.library.selected.get(&Target::Dock).cloned(),
            ),
            Device::Catalog(_) => (
                self.switching.identities.get(&pid).cloned(),
                // The first successful edit can materialize the implicit
                // Default profile. That does not change the editor.
                Some(
                    self.library
                        .products
                        .get(&PRODUCTS.get(&pid)?.model)
                        .map(|set| set.selected.clone())
                        .unwrap_or_else(|| crate::product::Profiles::default().selected),
                ),
            ),
        };
        let model = match device {
            Device::Mouse(_) => WIRED,
            Device::Catalog(DOCK) if slot.is_some() => WIRED,
            Device::Catalog(_) => PRODUCTS.get(&pid)?.model,
        };
        Some(Scope {
            unit,
            source: games::Source::capture(self, model, pid),
            shared: unit.pid == DOCK && self.hardware.shared_dock,
            slot,
            identity,
            profile,
            plate: self.hardware.plates.get(&pid).copied(),
        })
    }

    pub(in crate::ui) fn prepare_report(&mut self, job: &Job) {
        self.report.pending = Request::new(self, job);
        if self
            .report
            .pending
            .as_ref()
            .is_some_and(|r| !r.supplemental)
        {
            self.report.last = None;
        }
    }

    // A control inspection emits the observed slot before its readings.
    // Follow it only during that read, on the same physical endpoint. A
    // write or previously completed report can never follow a slot change.
    pub(in crate::ui) fn observed_report_slot(&mut self, pid: u16) {
        let device = Device::Catalog(pid);
        if self
            .report
            .pending
            .as_ref()
            .is_some_and(|r| r.inspecting && r.device == device)
            && let Some(now) = self.report_scope(device)
            && let Some(request) = self.report.pending.as_mut()
            && now.same_attachment(&request.scope)
        {
            request.scope = now;
        }
    }

    // A result cannot become current again just because a slot number or
    // a cached arrival reappears. An already-open preview remains frozen.
    pub(in crate::ui) fn recheck_device_context(&mut self) {
        self.report.before_sleep =
            self.report
                .before_sleep
                .take()
                .and_then(|(mut saved, check)| {
                    let current = self.dock_sleep_scope(&check, saved.plate)?;
                    // A sleeping sensor can omit the plate. Keep the last known
                    // plate only for this historical receipt, never for live work.
                    saved.plate = saved.plate.or(current.plate);
                    (saved == current).then_some((saved, check))
                });
        self.recheck_saves();
        self.recheck_catalog_inventory();
        self.recheck_profile_readings();
        self.recheck_macro_review();
        if self
            .report
            .pending
            .as_ref()
            .is_some_and(|r| !r.current(self))
        {
            self.report.pending = None;
        }
        if self
            .report
            .last
            .as_ref()
            .is_some_and(|r| !r.request.current(self))
        {
            self.report.last = None;
        }
    }

    // Only called when Delivery::finish matched this editor's pending ID.
    pub(in crate::ui) fn report_reply(&mut self, event: &Delivery) -> Option<Completed> {
        let request = self.report.pending.take()?;
        if !request.current(self) {
            return None;
        }
        Completed::from_reply(request, event)
    }

    pub(in crate::ui) fn record_report(&mut self, mut completed: Completed) {
        let request = &mut completed.request;
        if let Some((slot, identity)) = completed.selected.take() {
            let Some(scope) = self.report_scope(request.device) else {
                return;
            };
            if !scope.same_attachment(&request.scope)
                || scope.slot != Some(slot)
                || scope.identity != identity
            {
                return;
            }
            request.scope = scope;
        }
        if request.supplemental
            && matches!(completed.result, Outcome::Completed)
            && let Some(previous) = self.current_report(request.device)
            && previous.request.audio != request.audio
        {
            return;
        }
        if request.current(self) && self.report.pending.is_none() {
            self.report.last = Some(completed);
        }
    }
}

impl Request {
    fn new(app: &App, job: &Job) -> Option<Self> {
        use Device::{Catalog, Mouse};
        let mut control = None;
        let mut switching_to = None;
        let mut audio = None;
        let mut supplemental = false;
        let mut panel = |pid, kind: Audio, read| {
            audio = Some(kind);
            supplemental = read;
            (Catalog(pid), kind.label())
        };
        let (device, action) = match job {
            Job::Open(id) if ROUTES.iter().any(|r| r.id == *id) => (Mouse(*id), "open device"),
            Job::Inspect(pid) => (Catalog(*pid), "read controls"),
            Job::InspectDock(pid) => (Catalog(*pid), "read receiver"),
            Job::Pair(pid, _) => (Catalog(*pid), "pair device"),
            Job::Unpair(pid, _) => (Catalog(*pid), "unpair device"),
            Job::Import(_) => (Mouse(app.pid), "read onboard macro"),
            Job::Upload(..) => (Mouse(app.pid), "store onboard macro"),
            Job::PrepareDelete(_) => (Mouse(app.pid), "review onboard macro removal"),
            Job::Delete(_) => (Mouse(app.pid), "remove onboard macro"),
            Job::ReadSlots(pid) | Job::ReadMacroStorage(pid) => (
                if matches!(*pid, WIRED | DONGLE | DOCK) {
                    Mouse(*pid)
                } else {
                    Catalog(*pid)
                },
                if matches!(job, Job::ReadMacroStorage(_)) {
                    "read onboard macro storage"
                } else {
                    "onboard profiles"
                },
            ),
            Job::ExportOnboard(pid, _) => (Mouse(*pid), "export onboard profile"),
            Job::Sensitivity(r) => (
                if r.sensor.model == WIRED {
                    Mouse(r.sensor.pid)
                } else {
                    Catalog(r.sensor.pid)
                },
                "change sensitivity",
            ),
            Job::Emote(_) => (Catalog(crate::catalog::emote::PID), "update display"),
            Job::Boss(_) => (Catalog(crate::product::boss::MODEL), "change Boss Key"),
            Job::Pod(..) => (
                Catalog(crate::catalog::onboard::pod::PID),
                "change Control Pod mode",
            ),
            Job::DefaultAudio(r) => panel(r.pid, Audio::Default(r.flow), r.select.is_none()),
            Job::MicSource(r) => panel(r.pid, Audio::Source, r.select.is_none()),
            Job::SpeakerPreset(a) => (Catalog(a.target.pid), "speaker preset"),
            Job::CameraDefaults(unit) => (Catalog(unit.pid), "camera defaults"),
            Job::CameraView { action, .. } => (Catalog(action.unit().pid), "camera view"),
            Job::SampleRate(r, _) => panel(r.pid, Audio::Rate, r.edit.is_none()),
            Job::SystemAudio(r) => panel(r.pid, Audio::Channels(r.flow), r.edit.is_none()),
            Job::DockLight(_, edit) => (
                Catalog(DOCK),
                if edit.is_some() {
                    "change dock lighting"
                } else {
                    "read dock lighting"
                },
            ),
            Job::Change(change) | Job::ManualRate(change, _) => {
                control = Some(change.control);
                let action = match change.next {
                    crate::catalog::Value::StoreEq(cmd)
                        if change.control == Control::PlaybackEq =>
                    {
                        cmd.label()
                    }
                    _ => "change control",
                };
                (Catalog(change.pid), action)
            }
            Job::Switch(s) => {
                switching_to = Some(s.target.clone());
                (
                    if s.mouse {
                        Mouse(s.pid)
                    } else {
                        Catalog(s.pid)
                    },
                    "switch profile",
                )
            }
            Job::ReadTracking => (Mouse(app.pid), "read tracking"),
            Job::Tracking(pid, ..) => (Mouse(*pid), "change tracking"),
            Job::ReadKeys(pid, _) => (Mouse(*pid), "read assignments"),
            Job::Assign(request, _) => (Mouse(request.pid), "change assignment"),
            Job::Activate(request, _) => (Mouse(request.pid), "activate profile"),
            Job::Edit(_, _, area, profile, _) | Job::Apply(area, profile, _) => {
                let device = match profile.target {
                    Target::Dock
                        if app.online
                            && app.pid == DOCK
                            && app.hardware.paired_routes.contains(&DOCK) =>
                    {
                        Catalog(DOCK)
                    }
                    Target::Mouse => Mouse(app.pid),
                    Target::Dock | Target::V2 => return None,
                };
                let action = match area {
                    Section::Lights => "change lighting",
                    Section::Power => "change power settings",
                    Section::Sensor => "change sensitivity or polling",
                    Section::Wheel => "change scrolling",
                    Section::Keys => "change assignments",
                    Section::All => "apply profile",
                };
                (device, action)
            }
            Job::ReviewOnboard(_) => (Mouse(app.pid), "review onboard profile"),
            Job::StoreOnboard(_) => (Mouse(app.pid), "store onboard profile"),
            Job::Memory(onboard::Request::Activate(inv, id)) => {
                switching_to = inv.key(*id).ok();
                (Catalog(inv.pid), "switch profile")
            }
            Job::Memory(request) => (Catalog(request.pid()), "onboard profiles"),
            Job::Wheel(pid, edit) => (
                Catalog(*pid),
                if edit.is_some() {
                    "change scrolling"
                } else {
                    "read scrolling"
                },
            ),
            Job::Button(t, edit, _) => (
                Catalog(t.pid),
                if edit.is_some() {
                    "change assignment"
                } else {
                    "read assignment"
                },
            ),
            Job::StoreButton(plan) => (Catalog(plan.target().pid), "store assignment"),
            Job::LiveButtons(request) => (Catalog(request.plan.pid), "activate assignments"),
            Job::ActivateButtons(request) => (Catalog(request.plan().pid), "activate assignments"),
            Job::Fans(r) => (Catalog(r.pid), "fan control"),
            Job::PadShortcut { .. } => (Catalog(crate::catalog::vent::PAD), "fan control"),
            Job::Cooling(r) => {
                use crate::catalog::system::cooling::session::Policy;
                let action = if matches!(r.plan, Some((Policy::HyperBoost { .. }, _))) {
                    "start HyperBoost"
                } else {
                    "cooling policy"
                };
                (Catalog(r.pid), action)
            }
            Job::PowerLight(r) => (Catalog(r.pid), "power and lighting"),
            Job::Indicators(crate::catalog::system::indicators::Command::Start {
                device, ..
            }) => (Catalog(device.pid), "laptop shortcuts"),
            Job::Polling(rule, _) | Job::ReviseRate(_, rule) => {
                (Catalog(rule.pid), "smart polling")
            }
            Job::StopRate(pid, _) => (Catalog(*pid), "stop smart polling"),
            Job::CalibrateKeys(r) => (Catalog(r.pid), "calibrate keys"),
            Job::Actuation(r) => (Catalog(r.pid), "key actuation"),
            Job::ReturnXbox(r) => (Catalog(r.unit().pid), "controller mode"),
            Job::ControllerLed(r) => (
                Catalog(r.unit().pid),
                if r.writing() {
                    "change lighting"
                } else {
                    "read lighting"
                },
            ),
            Job::Controller(pid, _) => (Catalog(*pid), "controller calibration"),
            Job::SampleSurface(r) => (Catalog(r.pid), "surface calibration"),
            Job::Screen(r) => (Catalog(r.before.pid), "display settings"),
            Job::Oled(r) => (
                Catalog(r.pid),
                if r.edit.is_some() {
                    "change display"
                } else {
                    "read display"
                },
            ),
            Job::ControllerPulse(r) => (Catalog(r.unit().pid), "haptics"),
            Job::Freyja(r) => (Catalog(r.pid), "haptics"),
            Job::Switchblade(unit, _) => (Catalog(unit.pid), "update Switchblade"),
            Job::Panel(pid) => (Catalog(*pid), "read lighting"),
            Job::ReviewHeadsetLighting(unit, _) => (Catalog(unit.pid), "review lighting"),
            Job::TestHeadsetColors(review) => (Catalog(review.unit().pid), "change lighting"),
            Job::LightingRule(r) => (Catalog(r.pid), "lighting rule"),
            Job::SelectMap(pid, ..) => (Catalog(*pid), "select keymap"),
            #[cfg(windows)]
            Job::LightingOwner(pid, _) => (Catalog(*pid), "lighting owner"),
            Job::ReviewStaticColor(plan) => (Catalog(plan.pid), "review lighting"),
            Job::QuickLighting(plan) => {
                if let [edit] = plan.live_edits() {
                    control = Some(edit.control);
                }
                (Catalog(plan.pid), "change lighting")
            }
            Job::Backlight(plan) => (Catalog(plan.pid), "change backlight"),
            _ => return None,
        };
        if let Device::Mouse(id) = device
            && !matches!(job, Job::Open(_))
            && (!app.online || app.pid != id)
        {
            return None;
        }
        let scope = app.report_scope(device)?;
        match job {
            Job::Sensitivity(r)
                if r.expected.is_some_and(|id| Some(id) != scope.slot)
                    || r.expected_key.as_ref().is_some_and(|key| {
                        scope
                            .identity
                            .as_ref()
                            .is_none_or(|observed| !key.matches(observed))
                    }) =>
            {
                return None;
            }
            Job::DockLight(unit, _) | Job::Switchblade(unit, _) if *unit != scope.unit => {
                return None;
            }
            Job::ManualRate(_, Some(slot))
            | Job::Polling(_, Some(slot))
            | Job::SelectMap(_, slot, ..)
                if scope.slot != Some(slot.id)
                    || scope.identity.as_ref().is_some_and(|id| !slot.matches(id)) =>
            {
                return None;
            }
            Job::Edit(pid, target, ..) => {
                use crate::device::EditTarget;
                if !app.online
                    || *pid != app.pid
                    || target.slot() != app.snap.slot
                    || matches!(target, EditTarget::Overlay(key) | EditTarget::Stored(key)
                        if app.snap.active_key().as_ref() != Some(key))
                    || device == Catalog(DOCK) && *pid != DOCK
                {
                    return None;
                }
            }
            Job::Switch(s)
                if s.from.as_ref().is_some_and(|from| {
                    scope.slot != Some(from.id)
                        || scope.identity.as_ref().is_some_and(|id| !from.matches(id))
                }) =>
            {
                return None;
            }
            _ => {}
        }
        Some(Self {
            device,
            scope,
            action,
            inspecting: matches!(job, Job::Inspect(_)),
            onboard_macro: matches!(
                job,
                Job::Import(_) | Job::PrepareDelete(_) | Job::Upload(..) | Job::Delete(_)
            ),
            audio,
            supplemental,
            control,
            switching_to,
        })
    }

    pub(super) fn changes_slot(&self) -> bool {
        self.switching_to.is_some()
    }

    pub(super) fn current(&self, app: &App) -> bool {
        app.report_scope(self.device).as_ref() == Some(&self.scope)
    }
}

impl Completed {
    pub(in crate::ui) fn failed_onboard_macro(&self) -> bool {
        self.request.onboard_macro && matches!(self.result, Outcome::Failed)
    }

    fn from_reply(request: Request, event: &Delivery) -> Option<Self> {
        let pid = request.device.pid();
        let mut completed = Self {
            request,
            result: Outcome::Completed,
            status: event.status.and_then(|status| status.code_for(pid)),
            read: None,
            activation: None,
            equalizer: None,
            verification: None,
            save_revision: None,
            failed_controls: Vec::new(),
            single_display: false,
            charge_read_only: false,
            unavailable: None,
            selected: None,
        };
        match &event.reply {
            Reply::Error(_) | Reply::WriteFailed(_) | Reply::RateStopped(_) => {
                completed.result = Outcome::Failed
            }
            Reply::Controls(id, result)
            | Reply::QuickLighting(id, _, result)
            | Reply::StreamLevel(id, _, result)
            | Reply::UnverifiedLighting(id, _, result)
                if *id == pid =>
            {
                match result {
                    Err(_) => completed.result = Outcome::Failed,
                    Ok(rows) => {
                        completed.readings(rows);
                        if matches!(
                            event.reply,
                            Reply::UnverifiedLighting(..) | Reply::StreamLevel(..)
                        ) {
                            completed.result = Outcome::Acknowledged;
                        }
                    }
                }
            }
            Reply::RefreshedAfterError(id, rows, _) if *id == pid => {
                completed.readings(rows);
                completed.result = Outcome::Reread;
            }
            Reply::UnconfirmedRate(id, _) if *id == pid => completed.result = Outcome::Unconfirmed,
            Reply::Connected(id, snap) if completed.request.device == Device::Mouse(*id) => {
                completed.selected = Some((snap.slot, snap.active_key()));
                completed.snapshot(snap);
            }
            Reply::Updated(snap, ..) => {
                if matches!(completed.request.device, Device::Mouse(_)) {
                    if Some(snap.slot) != completed.request.scope.slot {
                        return None;
                    }
                    completed.snapshot(snap);
                }
            }
            Reply::Switched(Ok(switched)) => {
                let slot = &switched.selected;
                if !completed.request.switching_to.as_ref()?.matches(slot) {
                    return None;
                }
                let identity = match &switched.active {
                    Active::Mouse(snap)
                        if completed.request.device == Device::Mouse(pid)
                            && snap.slot == slot.id =>
                    {
                        snap.active_key()
                    }
                    Active::Catalog(inv) if inv.pid == pid && inv.active == slot.id => {
                        inv.key(inv.active).ok()
                    }
                    _ => return None,
                };
                if identity.as_ref() != Some(slot) {
                    return None;
                }
                completed.selected = Some((slot.id, identity));
                completed.result = if switched.warning.is_some() {
                    Outcome::SwitchedWithWarning
                } else {
                    Outcome::Switched
                };
            }
            Reply::Switched(Err(_)) => completed.result = Outcome::Failed,
            Reply::Memory(
                id,
                Ok(onboard::Response::Inventory(inv) | onboard::Response::Switched(inv)),
            ) if *id == pid && inv.pid == pid && !inv.driver => {
                completed.selected = Some((inv.active, inv.key(inv.active).ok()));
            }
            Reply::Memory(id, Ok(onboard::Response::Exported(inv, _, warnings)))
                if *id == pid && inv.pid == pid =>
            {
                completed.export(warnings);
            }
            Reply::Slots(id, result) if *id == pid => completed.check(result),
            Reply::MacroStorage(id, result) if *id == pid => completed.check(result),
            Reply::Memory(id, result) if *id == pid => completed.check(result),
            Reply::Dock(Ok(slots)) if slots.receiver == pid && !slots.known() => {
                completed.result = Outcome::Unavailable;
            }
            Reply::Dock(result) | Reply::Unpaired(result)
                if !result.as_ref().is_ok_and(|r| r.receiver != pid) =>
            {
                completed.check(result)
            }
            Reply::Paired(result) => completed.check(result),
            Reply::OnboardExport(_, _, warnings)
                if completed.request.device == Device::Mouse(pid) =>
            {
                completed.export(warnings);
            }
            Reply::Imported(..) | Reply::DeleteReady(_)
                if completed.request.device == Device::Mouse(pid) => {}
            Reply::Sensitivity(result)
                if !result.as_ref().is_ok_and(|r| {
                    r.pid != pid || (r.slot != 0 && Some(r.slot) != completed.request.scope.slot)
                }) =>
            {
                completed.check(result)
            }
            Reply::Emote(result) if pid == crate::catalog::emote::PID => completed.check(result),
            Reply::Boss(result) if pid == crate::product::boss::MODEL => completed.check(result),
            Reply::Pod(result) if pid == crate::catalog::onboard::pod::PID => {
                completed.result = if result.is_ok() {
                    Outcome::Requested
                } else {
                    Outcome::Failed
                };
            }
            Reply::DefaultAudio(r, result) if r.pid == pid => completed.check(result),
            Reply::MicSource(id, result) if *id == pid => completed.check(result),
            Reply::SpeakerPreset(id, result) if *id == pid => completed.check(result),
            Reply::CameraDefaults(unit, result) if unit.pid == pid => completed.check(result),
            Reply::CameraView(unit, result) if unit.pid == pid => completed.check(result),
            Reply::SampleRate(id, _, result) if *id == pid => completed.check(result),
            Reply::SystemAudio(id, _, result) if *id == pid => completed.check(result),
            Reply::MapStatus(id, _, _) if *id == pid => {}
            Reply::DockLight(unit, _, result) if *unit == completed.request.scope.unit => {
                completed.check(result)
            }
            Reply::Wheel(id, result, ..) if *id == pid => completed.check(result),
            Reply::Button(target, result, ..) if target.pid == pid => completed.check(result),
            Reply::ButtonStored(target, result) if target.pid == pid => completed.check(result),
            Reply::LiveButtons(result) if !result.as_ref().is_ok_and(|plan| plan.pid != pid) => {
                if let Err(failure) = result {
                    completed.result = Outcome::Failed;
                    completed.activation = failure.step;
                }
            }
            Reply::Polling(id, _, message) if *id == pid => {
                if !message.is_empty() {
                    completed.result = Outcome::Unconfirmed;
                }
            }
            Reply::Actuation(id, result) if *id == pid => completed.check(result),
            Reply::CalibrateKeys(id, result) if *id == pid => completed.check(result),
            Reply::Controller(id, result) if *id == pid => completed.check(result),
            Reply::Surface(id, result) if *id == pid => completed.check(result),
            Reply::ScreenStatus(id, result) if *id == pid => completed.check(result),
            Reply::Indicators(result) if !matches!(result,Ok(Some(s)) if s.device.pid!=pid) => {
                completed.check(result)
            }
            Reply::Oled(id, _, result) if *id == pid => completed.check(result),
            Reply::Freyja(result) => completed.check(result),
            Reply::Switchblade(unit, result) if *unit == completed.request.scope.unit => {
                completed.check(result)
            }
            Reply::Panel(id, result) if *id == pid => completed.check(result),
            Reply::HeadsetLighting(id, result) if *id == pid => completed.check(result),
            Reply::HeadsetTest(id, result) if *id == pid => completed.check(result),
            Reply::LightingRule(id, result) if *id == pid => completed.check(result),
            #[cfg(windows)]
            Reply::LightingOwner(id, result) if *id == pid => completed.check(result),
            Reply::StaticColorReview(id, result) if *id == pid => completed.check(result),
            Reply::Backlight(id, result) if *id == pid => completed.check(result),
            Reply::ControllerLed(unit, _, result) if unit.pid == pid => completed.check(result),
            Reply::ControllerPulse(tag, result) if tag.unit().pid == pid => {
                if result.is_ok() {
                    completed.result = Outcome::Requested;
                } else {
                    completed.check(result);
                }
            }
            Reply::XboxReturn(unit, result) if unit.pid == pid => {
                if result.is_ok() {
                    completed.result = Outcome::Requested;
                } else {
                    completed.check(result);
                }
            }
            Reply::UsbMode(id, _) if *id == pid => completed.result = Outcome::Requested,
            Reply::Tracking(_) | Reply::OnboardReview(_) | Reply::OnboardStored(_) => {}
            Reply::Activated(request, snap, _) if request.pid == pid => completed.snapshot(snap),
            _ => return None,
        }
        if let Some(crate::catalog::WriteEvidence::Equalizer { step, recovered }) = event.write
            && completed.request.control == Some(Control::PlaybackEq)
            && crate::catalog::bands::order::supports(pid)
            && matches!(completed.result, Outcome::Reread | Outcome::Failed)
        {
            completed.equalizer = Some((step, recovered));
        }
        if completed.switch_failed() {
            // An acknowledged SET could have released a lighting effect
            // before slot selection. It cannot confirm the profile switch.
            use crate::catalog::WriteEvidence;
            completed.verification = Some(match event.write {
                Some(WriteEvidence::NotSent) => "not sent",
                Some(WriteEvidence::Sent) => "device command acknowledged, slot unconfirmed",
                _ => "unknown",
            });
        }
        Some(completed)
    }

    pub(super) fn switch_failed(&self) -> bool {
        self.request.changes_slot() && matches!(self.result, Outcome::Failed)
    }

    pub(in crate::ui) fn record_save(&mut self, result: save_feedback::Disposition, app: &App) {
        use save_feedback::Disposition::*;
        self.verification = Some(match result {
            Discard | Ordinary => return,
            Matched => "matched readback",
            Stored => "matched onboard slot",
            AppRule => "app-controlled",
            Acknowledged => "acknowledged without readback",
            Unavailable => {
                if matches!(self.result, Outcome::Completed | Outcome::Partial) {
                    self.result = Outcome::Unconfirmed;
                }
                "sent, value unconfirmed"
            }
            NotSent => "not sent",
            NoWrite => "no device write needed",
            Uncertain => {
                if matches!(self.result, Outcome::Completed) {
                    self.result = Outcome::Unconfirmed;
                }
                "unknown"
            }
            Different => {
                if self.request.control.is_none()
                    && let Device::Catalog(pid) = self.request.device
                {
                    self.request.control = app.mismatched_control(pid);
                }
                self.result = Outcome::Different;
                "mismatched readback"
            }
        });
    }

    fn export(&mut self, warnings: &[String]) {
        // Export may omit settings or actions. Keep the warning strings private.
        if !warnings.is_empty() {
            self.result = Outcome::CompletedWithWarning;
        }
    }

    fn check<T>(&mut self, result: &Result<T, String>) {
        if result.is_err() {
            self.result = Outcome::Failed;
        }
    }

    fn readings(&mut self, rows: &Readings) {
        use crate::catalog::system::{Field, panel};
        let pid = self.request.device.product();
        if let Some(p) = PRODUCTS.get(&pid) {
            for (c, value) in rows {
                if !p.controls.contains(c) {
                    continue;
                }
                match (c, value) {
                    (
                        Control::Laptop(panel::Field::Resolution),
                        Ok(Value::Laptop(panel::Setting::SingleResolution)),
                    ) => self.single_display = true,
                    (Control::System(Field::Charge), Ok(Value::Optimizer(limit)))
                        if limit.missing_override(pid) =>
                    {
                        self.charge_read_only = true
                    }
                    _ => {}
                }
            }
        }
        let read = rows.iter().filter(|(_, result)| result.is_ok()).count();
        self.read = Some((read, rows.len()));
        // Multiple independent failures can be hidden behind one partial
        // read. Keep the typed controls only, never the device error text.
        self.failed_controls = rows
            .iter()
            .filter_map(|(c, value)| value.is_err().then_some(*c))
            .take(4)
            .collect();
        if read < rows.len() || self.charge_read_only {
            self.result = if read == 0 {
                Outcome::Unavailable
            } else {
                Outcome::Partial
            };
        }
    }

    pub(super) fn has_save_feedback(&self, revision: u64) -> bool {
        self.save_revision == Some(revision)
            && (self.verification.is_some() || matches!(self.result, Outcome::Switched))
    }

    fn snapshot(&mut self, snap: &Snapshot) {
        self.unavailable = Some(snap.unavailable.len());
        if !snap.unavailable.is_empty() {
            self.result = Outcome::Partial;
        }
    }

    pub(super) fn append(&self, lines: &mut Vec<String>) {
        lines.push(format!("Operation = {}", self.request.action));
        for (label, control) in [
            ("Control", self.request.control),
            (
                "First unavailable control",
                self.failed_controls
                    .first()
                    .copied()
                    .filter(|c| Some(*c) != self.request.control),
            ),
        ] {
            if let Some(control) = control
                && let Some(catalog) = PRODUCTS.get(&self.request.device.product())
                && let Some(name) = catalog.diagnostic_label(control)
            {
                lines.push(format!("{label} = {name}"));
            }
        }
        if let Some(catalog) = PRODUCTS.get(&self.request.device.product()) {
            let mut others = Vec::new();
            for &c in self.failed_controls.iter().skip(1) {
                if Some(c) != self.request.control
                    && let Some(name) = catalog.diagnostic_label(c)
                    && !others.contains(&name)
                    && Some(name)
                        != self
                            .failed_controls
                            .first()
                            .and_then(|&first| catalog.diagnostic_label(first))
                {
                    others.push(name);
                }
            }
            if !others.is_empty() {
                lines.push(format!("Also unavailable = {}", others.join(", ")));
            }
        }
        if self.single_display {
            lines.push("Native display = single mode".into());
        }
        if self.charge_read_only {
            lines.push("Charge limit = read only, one-time override unavailable".into());
        }
        lines.push(format!("Result = {}", self.result.label()));
        if let Some(verification) = self.verification {
            lines.push(format!("Write = {verification}"));
        }
        if let Some(step) = self.activation {
            lines.push(format!("Activation step = {step}"));
        }
        if let Some((step, recovered)) = self.equalizer {
            use crate::catalog::bands::order::Step;
            let operation = match step {
                Step::Begin => "begin update",
                Step::Curve => "write curve",
                Step::Order => "write preset",
                Step::Commit => "finish update",
                Step::Footsteps => "update footstep bands",
                Step::Verify => "verify presets",
                Step::Processing => "enable processing",
            };
            lines.push(format!("EQ step = {operation}"));
            lines.push(
                if recovered {
                    "Previous EQ table = verified"
                } else {
                    "Previous EQ table = unconfirmed"
                }
                .into(),
            );
        }
        lines.push(format!("Device status = {}", number(self.status)));
        if let Some((read, total)) = self.read {
            lines.push(format!("Controls read = {read}/{total}"));
        }
        if let Some(count) = self.unavailable {
            lines.push(format!("Unavailable settings = {count}"));
        }
    }
}
