//! Serialize all HID operations off the UI thread. Reading a device never arms automation.
use crate::catalog::{
    backlight, ble::headset_lighting, buttons::live as side_buttons, onboard::actuation, scenes,
    sensitivity,
};
use crate::studio::{Group, Output};
mod feedback;
use feedback::Review;
pub const POLLING_STOPPED: &str = "Automatic polling stopped. Check the original profile's rate.";
mod blade;
mod discovery;
mod game_lights;
use crate::catalog::system::indicators;
use crate::catalog::vent::{PAD, shortcut as pad};
mod lighting_groups;
mod lighting_power;
pub use lighting_power::PAUSED as LIGHTING_PAUSED;
mod lighting_release;
pub use lighting_release::LightingRelease;
#[cfg(any(target_os = "windows", target_os = "macos"))]
use unsynapsed_engine::power_events;
mod receiver;
use crate::catalog::polling::{Rule, Status};
mod catalog_state;
use crate::{
    bindings::*,
    catalog::WriteEvidence,
    device::{
        Area, DeleteTicket, EditTarget, Fields, LocalState, MacroResolution, OnboardRequest,
        OnboardReview, Polling, PollingReading, Snapshot, feedback::Applied,
    },
    foreground, input_mode,
    lighting::PowerEvent,
    link::{DeviceStatus, Link},
    live_effects::{FRAME, next_frame, panel_quiet},
    model::*,
    wake::Wake,
};
use anyhow::{Context, Result};
use std::{
    collections::BTreeMap,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::*,
    },
    thread,
    time::{Duration, Instant},
};
pub mod keymaps;
mod map_lights;
pub mod profiles;
#[cfg(any(test, feature = "test-support"))]
pub mod script;
use profiles::RatePolicy;
pub enum Job {
    #[cfg(target_os = "linux")]
    SelectRaptor(crate::catalog::display::Target),
    #[cfg(windows)]
    LightingOwner(u16, crate::catalog::dynamic_lighting::Owner),
    #[cfg(windows)]
    InputSupport(u16),
    Sensitivity(sensitivity::Request),
    LiveButtons(side_buttons::Request),
    ActivateButtons(Box<side_buttons::Activation>),
    CalibrateKeys(Box<actuation::magnetic::Request>),
    Actuation(actuation::Request),
    GlobalBrightness(crate::brightness::Request),
    Backlight(backlight::Request),
    LightingRule(scenes::adaptive::Request),
    PowerLight(Box<crate::catalog::system::follow::Request>),
    Indicators(indicators::Command),
    Cooling(Box<crate::catalog::system::cooling::session::Request>),
    Fans(Box<crate::catalog::vent::session::Request>),
    PadShortcut {
        action: pad::Request,
        generation: u64,
        at: Instant,
    },
    Screen(Box<crate::catalog::system::screen::Request>),
    SelectMap(u16, Slot, crate::bindings::keymaps::Action, u8),
    Panel(u16),
    // Scenes can span multiple physical devices, including receiver children.
    Scene(Group, BTreeMap<u16, crate::catalog::units::Unit>),
    ReviewHeadsetLighting(crate::catalog::units::Unit, u64),
    TestHeadsetColors(headset_lighting::Review),
    PlayHeadset {
        sample: headset_lighting::Sample,
        token: u64,
        timeline: Box<crate::studio::Timeline>,
    },
    // A startup grant covers one output and cannot replace another owner.
    // Catalog panels carry their own slot. Dedicated routes use the last field.
    StartupScene(
        Group,
        BTreeMap<u16, crate::catalog::units::Unit>,
        Option<Slot>,
    ),
    StopScene(u64, Option<Output>),
    Switch(profiles::Switch),
    InputMode(input_mode::Command),
    Turns(Vec<(crate::catalog::units::Unit, crate::catalog::turn::Rule)>),
    AudioGames(bool),
    WirelessPresence(crate::catalog::units::Unit),
    RestoreSettings(Box<crate::catalog::restore::Request>),
    GamePresets(crate::catalog::game_audio::Request),
    InspectDock(u16),
    DockLight(
        crate::catalog::units::Unit,
        Option<(crate::device::DockLight, Light)>,
    ),
    Pair(u16, crate::pairing::Kind),
    Unpair(u16, u16),
    ConfirmPair(RequestId, u16, u16),
    StopPairing,
    StopBrowser,
    ReadTracking,
    Tracking(u16, Tracking, Tracking),
    ManualRate(crate::catalog::Change, Option<Slot>),
    Polling(Rule, Option<Slot>),
    ReviseRate(Status, Rule),
    StopRate(u16, u8),
    Discover,
    Firmware(crate::catalog::firmware::Target),
    ScanBluetooth,
    RecheckBluetooth(crate::catalog::units::Unit),
    Pod(crate::catalog::ble::pod::Destination, std::time::Instant),
    Inspect(u16),
    DefaultAudio(crate::catalog::levels::outputs::pages::Request),
    MicSource(crate::catalog::levels::outputs::routing::MicRequest),
    SystemAudio(crate::catalog::levels::Request),
    SampleRate(crate::catalog::levels::rates::Request, Option<String>),
    Mic(crate::catalog::levels::MicAction),
    SpeakerPreset(crate::catalog::speakers::presets::Action),
    ReturnXbox(crate::catalog::gamepad::xbox::Request),
    ControllerLed(crate::catalog::gamepad::lighting::Request),
    CameraDefaults(crate::catalog::units::Unit),
    CameraView {
        action: crate::catalog::camera::shortcut::Request,
        generation: u64,
    },
    Speakers(Option<crate::catalog::levels::outputs::Action>),
    Memory(crate::catalog::onboard::Request),
    Boss(crate::product::boss::Change),
    Button(
        crate::catalog::buttons::Target,
        Option<crate::catalog::buttons::Edit>,
        Option<crate::catalog::buttons::WheelReview>,
    ),
    StoreButton(Box<crate::catalog::buttons::SlotEdit>),
    Oled(Box<crate::catalog::oled::Request>),
    StopOled(u16),
    Emote(Option<crate::catalog::emote::Animation>),
    Switchblade(
        crate::catalog::units::Unit,
        Box<crate::catalog::switchblade::Screens>,
    ),
    ControllerPulse(crate::catalog::gamepad::pulse::Request),
    Freyja(crate::catalog::freyja::Request),
    Controller(u16, crate::catalog::gamepad::calibration::Action),
    SampleSurface(crate::catalog::calibration::surfaces::Request),
    Change(crate::catalog::Change),
    ReviewStaticColor(crate::catalog::quick_lighting::StaticColor),
    QuickLighting(crate::catalog::quick_lighting::Plan),
    Wheel(u16, Option<Box<crate::wheel::Change>>),
    Open(u16),
    ReadSlots(u16),
    ReadMacroStorage(u16),
    ExportOnboard(u16, u8),
    ReviewOnboard(Box<OnboardRequest>),
    StoreOnboard(Box<OnboardReview>),
    ReadKeys(u16, BTreeMap<u16, String>),
    Assign(Box<Assignment>, bool),
    RestoreKeys(u16, Slot, Box<Profile>, Vec<Sequence>),
    Activate(Box<profiles::Local>, bool),
    Edit(u16, EditTarget, Area, Box<Profile>, Fields),
    Apply(Area, Box<Profile>, Vec<Sequence>),
    Upload(Sequence, Option<u16>),
    Import(u16),
    PrepareDelete(u16),
    Delete(Box<DeleteTicket>),
    Quit,
}

// A button save cannot carry other draft settings or unrelated assignments.
pub struct Assignment {
    pub target: EditTarget,
    pub pid: u16,
    pub key: u16,
    pub binding: Binding,
    pub name: Option<String>,
    pub local: Option<Sequence>,
}

impl Assignment {
    fn apply(&self, link: &mut Link, allow_upload: bool) -> Result<Option<(Binding, Applied)>> {
        anyhow::ensure!(
            self.pid == link.pid,
            "Mouse connection changed. Refresh the mouse"
        );
        let is_macro = self.binding.kind.is_macro();
        anyhow::ensure!(
            self.name.is_some() == is_macro
                && self.local.is_some() == (is_macro && self.binding.value == 0),
            "Incomplete button assignment"
        );
        let mut profile = Profile::default();
        profile.maps.insert(self.key, self.binding.clone());
        if let Some(name) = &self.name {
            profile.macro_names.insert(self.key, name.clone());
        }
        let mut check = link.prepare_apply(Area::Keys, &profile)?;
        check.pin(link, &self.target)?;
        if let Some(seq) = &self.local
            && let MacroResolution::UploadRequired = link.resolve_for_apply(
                &check,
                &mut profile,
                std::slice::from_ref(seq),
                allow_upload,
            )?
        {
            return Ok(None);
        }
        let applied = link.apply_reviewed(check, &profile)?;
        Ok(Some((profile.maps[&self.key].clone(), applied)))
    }
}
#[derive(Default, Clone, Debug, PartialEq, Eq)]
pub struct Inventory {
    pub bluetooth_unavailable: bool,
    pub headset_warning: Option<String>,
    #[cfg(target_os = "linux")]
    pub raptors: crate::catalog::display::Ports,
    #[cfg(windows)]
    pub owners: crate::catalog::dynamic_lighting::Owners,
    pub units: Vec<crate::catalog::units::Unit>,
    pub arrivals: BTreeMap<u16, crate::catalog::units::Unit>,
    pub usb: Vec<u16>,
    pub radios: crate::pairing::radio::Routes,
    pub shared_dock: bool,
    pub receiver_slots: BTreeMap<u16, crate::pairing::Inventory>,
    pub paired_routes: std::collections::BTreeSet<u16>,
    /// The active editor could not be probed. Avoid an automatic key
    /// read until a fresh inventory, even if a side plate disappeared.
    pub deferred_mouse: Option<u16>,
    pub plates: std::collections::BTreeMap<u16, u8>,
    pub battery: std::collections::BTreeMap<u16, crate::catalog::Battery>,
    pub receiver_quality: BTreeMap<u16, u8>,
}
impl Inventory {
    pub fn dock_slots(&self) -> Option<crate::pairing::Inventory> {
        self.receiver_slots.get(&DOCK).copied()
    }
    pub fn standalone_dock(&self) -> bool {
        self.usb.contains(&DOCK)
            && !self.paired_routes.contains(&DOCK)
            && self.dock_slots().is_some_and(|s| s.standalone_dock())
    }

    pub fn read() -> Result<Self> {
        Session::default().inventory()
    }
}
pub enum KeyRead {
    Unchanged,
    Scanned(BTreeMap<u16, Sequence>),
    Assigned {
        key: u16,
        binding: Binding,
        local: Option<Sequence>,
    },
    // Local macros have now been matched by name AND events, or uploaded.
    // Return the resolved IDs without changing the saved local references.
    Applied {
        resolved: BTreeMap<u16, Binding>,
        local: Vec<Sequence>,
    },
}
// Read only slots actually bound to the expected local macro. A missing or
// unreadable slot is unverified. Never use upload or resolution to check it.
fn bound_macros(
    snapshot: &Snapshot,
    wanted: BTreeMap<u16, String>,
    mut read: impl FnMut(u16) -> Result<Sequence>,
) -> BTreeMap<u16, Sequence> {
    let mut slots = std::collections::BTreeSet::new();
    for (key, name) in wanted {
        if let Some(binding) = snapshot.bindings.get(&key).and_then(Binding::from_report)
            && binding.kind.is_macro()
            && snapshot.names.get(&binding.value) == Some(&name)
            && snapshot.ids.contains(&binding.value)
        {
            slots.insert(binding.value);
        }
    }
    slots
        .into_iter()
        .filter_map(|id| {
            let seq = read(id).ok()?;
            (snapshot.names.get(&id) == Some(&seq.name)).then_some((id, seq))
        })
        .collect()
}

pub enum Reply {
    #[cfg(target_os = "linux")]
    Raptor(Result<crate::catalog::display::Target, String>),
    WirelessPresence(crate::catalog::units::Unit, Result<bool, String>),
    // A later lighting or game restore can fail after polling succeeded.
    // Return only the rule activated by this request, even when two
    // profiles on the same slot use identical rates.
    SettingsRestored(
        crate::catalog::units::Unit,
        Result<usize, String>,
        Option<Status>,
    ),
    GamePresets(Vec<crate::catalog::game_audio::Report>),
    Sensitivity(Result<sensitivity::Change, String>),
    LiveButtons(Result<side_buttons::Plan, LiveButtonFailure>),
    LiveButtonUpload(Box<side_buttons::Activation>),
    ActivationUpload(Box<profiles::Local>),
    Activated(Box<profiles::Local>, Box<Snapshot>, KeyRead),
    CalibrateKeys(u16, Result<actuation::magnetic::Reply, String>),
    Actuation(u16, Result<Box<actuation::Snapshot>, String>),
    SnapTapGateStopped(u16),
    GlobalBrightness(crate::brightness::Report),
    Backlight(u16, Result<u8, String>),
    Scene(Result<(), String>),
    HeadsetLighting(u16, Result<headset_lighting::Review, String>),
    HeadsetTest(u16, Result<headset_lighting::Sample, String>),
    ObservedDpi(sensitivity::Change),
    #[cfg(windows)]
    LightingOwner(u16, Result<crate::catalog::dynamic_lighting::Owner, String>),
    #[cfg(windows)]
    InputSupport(
        u16,
        Result<crate::catalog::onboard::local::WindowsSupport, String>,
    ),
    Panel(u16, Result<scenes::Panel, String>),
    SceneTokens(BTreeMap<Output, u64>),
    SceneTimings(Vec<scenes::FrameTiming>),
    LightingRules {
        adaptive: scenes::adaptive::Status,
        reset: std::collections::BTreeSet<(u16, crate::catalog::units::Unit)>,
        classic: BTreeMap<crate::catalog::units::Unit, scenes::classic::Ready>,
    },
    #[cfg(any(target_os = "windows", target_os = "macos"))]
    DesktopPowerCapabilities(unsynapsed_base::power_events::Capabilities),
    #[cfg(any(windows, target_os = "macos"))]
    InputPower {
        blocked: bool,
        generation: u64,
    },
    PowerRules(crate::catalog::system::follow::Active),
    Indicators(Result<Option<indicators::Status>, String>),
    Cooling(crate::catalog::system::cooling::session::Active),
    Fans(crate::catalog::vent::session::Active),
    PadShortcut(u64, Result<pad::Ready, String>),
    DisplayConnections(crate::catalog::display::Connections),
    ScreenStatus(
        u16,
        Result<Box<crate::catalog::system::screen::View>, String>,
    ),
    PowerChanged(u16, Vec<(crate::catalog::Control, crate::catalog::Value)>),
    LightingRule(u16, Result<bool, String>),
    Slots(u16, Result<Vec<Slot>, String>),
    MacroStorage(u16, Result<Box<crate::device::MacroStorage>, String>),
    Switched(Result<profiles::Switched, String>),
    Dock(Result<crate::pairing::Inventory, String>),
    ReleasedRadio(crate::catalog::units::Unit, u16),
    DockLight(
        crate::catalog::units::Unit,
        bool,
        Result<crate::device::DockLight, String>,
    ),
    Found(RequestId, Vec<u16>),
    Unpaired(Result<crate::pairing::Inventory, String>),
    Paired(Result<u16, String>),
    Tracking(Tracking),
    LightingStopped(std::collections::BTreeMap<Target, LightOptions>, String),
    DockSleep(Option<(crate::catalog::units::Unit, crate::lighting::SleepCheck)>),
    RateStopped(String),
    Polling(u16, Vec<Status>, String),
    Acknowledged,
    Products(Result<Inventory, String>, bool),
    Firmware(
        crate::catalog::firmware::Target,
        Result<crate::catalog::firmware::Installed, String>,
    ),
    Boss(Result<usize, String>),
    Button(
        crate::catalog::buttons::Target,
        Result<[u8; 7], String>,
        bool,
        Option<Box<crate::catalog::buttons::SlotEdit>>,
    ),
    ButtonStored(crate::catalog::buttons::Target, Result<u8, String>),
    Controls(u16, Result<crate::catalog::Readings, String>),
    UnconfirmedRate(u16, String),
    RefreshedAfterError(u16, crate::catalog::Readings, String),
    Mic(Result<String, String>),
    Pod(Result<&'static str, String>),
    SpeakerPreset(u16, Result<crate::catalog::Value, String>),
    CameraDefaults(
        crate::catalog::units::Unit,
        Result<Vec<crate::catalog::camera::defaults::Preview>, String>,
    ),
    CameraView(
        crate::catalog::units::Unit,
        Result<crate::catalog::camera::Framing, String>,
    ),
    Speakers(bool, Result<crate::catalog::levels::outputs::List, String>),
    SampleRate(u16, Option<String>, crate::catalog::levels::rates::Reply),
    DefaultAudio(
        crate::catalog::levels::outputs::pages::Request,
        Result<crate::catalog::levels::outputs::List, String>,
    ),
    MicSource(u16, crate::catalog::levels::outputs::routing::MicResult),
    SystemAudio(
        u16,
        crate::catalog::levels::Flow,
        crate::catalog::levels::Channels,
    ),
    Memory(u16, Result<crate::catalog::onboard::Response, String>),
    MapStatus(u16, u8, bool),
    CatalogSlot(u16, u8, Option<Slot>),
    ControllerLed(
        crate::catalog::units::Unit,
        bool,
        Result<crate::catalog::gamepad::lighting::View, String>,
    ),
    XboxReturn(
        crate::catalog::units::Unit,
        Result<crate::catalog::gamepad::xbox::Status, String>,
    ),
    UsbMode(u16, crate::catalog::gamepad::UsbMode),
    StreamLevel(u16, u8, Result<crate::catalog::Readings, String>),
    Oled(u16, bool, Result<crate::catalog::oled::View, String>),
    OledStatus(Vec<u16>),
    Emote(Result<std::sync::Weak<crate::chroma::GameLink>, String>),
    Switchblade(crate::catalog::units::Unit, Result<usize, String>),
    ControllerPulse(
        crate::catalog::gamepad::pulse::Tag,
        Result<crate::catalog::gamepad::pulse::Status, String>,
    ),
    Freyja(Result<&'static str, String>),
    Controller(
        u16,
        Result<crate::catalog::gamepad::calibration::State, String>,
    ),
    Surface(
        u16,
        Result<crate::catalog::calibration::surfaces::Mat, String>,
    ),
    StaticColorReview(u16, Result<crate::catalog::quick_lighting::Plan, String>),
    QuickLighting(u16, Option<u8>, Result<crate::catalog::Readings, String>),
    UnverifiedLighting(u16, Option<u8>, Result<crate::catalog::Readings, String>),
    Wheel(
        u16,
        Result<Box<crate::wheel::Snapshot>, String>,
        bool,
        Option<u16>,
    ),
    BrowserStopped(u16, String),
    Connected(u16, Box<Snapshot>),
    OnboardExport(u8, Box<Library>, Vec<String>),
    OnboardReview(Box<OnboardReview>),
    OnboardStored(Box<OnboardReview>),
    SlotChanged(Box<Snapshot>),
    Updated(Box<Snapshot>, String, Option<(u16, u16)>, KeyRead),
    CatalogUpload(
        crate::catalog::buttons::Target,
        Box<crate::catalog::buttons::Edit>,
    ),
    AssignmentUpload(Box<Assignment>),
    Imported(u16, Sequence),
    DeleteReady(Box<DeleteTicket>),
    WriteFailed(String),
    Error(String),
    Tick(
        Option<u8>,
        crate::catalog::Charge,
        Option<PollingReading>,
        String,
    ),
}
/// An operation owns its completion. Unsolicited updates never have an ID.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RequestId(u64);

struct Request {
    id: RequestId,
    job: Job,
    arrival: Option<crate::catalog::units::Unit>,
}

/// A stored dimming edit needs one physical USB arrival. Both the editor
/// and the worker resolve the logical mouse to the same receiver, if any.
pub fn smart_dimming_arrival(
    pid: u16,
    connected: &[u16],
    radios: &crate::pairing::radio::Routes,
    arrivals: &BTreeMap<u16, crate::catalog::units::Unit>,
) -> Option<crate::catalog::units::Unit> {
    let receiver = radios.get(&pid).copied();
    let master = receiver.unwrap_or(pid);
    let unit = *arrivals.get(&master)?;
    (unit.pid == master
        && !unit.bluetooth
        && unit != unit.persistent()
        && connected.iter().filter(|&&id| id == master).count() == 1
        && crate::catalog::smart_dimming::available(pid, receiver)
        && receiver.is_none_or(|id| crate::pairing::carries(id, pid)))
    .then_some(unit)
}

impl Job {
    // Polling can change a stored bank. Calibration and backlight keys
    // open another handle. None may fall back to PID-only access.
    fn catalog_usb_target(&self) -> Option<u16> {
        match self {
            Self::Backlight(r) => Some(r.pid),
            Self::Freyja(r) => Some(r.pid),
            Self::ManualRate(c, _) => Some(c.pid),
            Self::Change(c)
                if c.control.polling_control()
                    || matches!(c.control, crate::catalog::Control::Surface) =>
            {
                Some(c.pid)
            }
            Self::Polling(rule, _) | Self::ReviseRate(_, rule) => Some(rule.pid),
            Self::StopRate(pid, _) => Some(*pid),
            Self::SampleSurface(request) => Some(request.pid),
            Self::RestoreSettings(request)
                if request.rules.activate_polling
                    || request.rules.polling.is_some()
                    || request.rules.desktop_polling.is_some() =>
            {
                Some(request.unit.pid)
            }
            _ => None,
        }
    }

    // Opening a catalog editor, reviewing a change and committing it must
    // all use the same scope. Some reviews also retain the selected unit.
    fn editor_pid(&self) -> Option<u16> {
        match self {
            // Raptor's panel is a separate video endpoint. Its existing
            // workspace (or Linux stand selector) owns the USB correlation.
            Self::Inspect(pid) if !crate::catalog::display::supported(*pid) => Some(*pid),
            Self::Change(c) | Self::ManualRate(c, _) => Some(c.pid),
            Self::Button(t, ..) => Some(t.pid),
            Self::LiveButtons(s) => Some(s.plan.pid),
            Self::StoreButton(plan) => Some(plan.target().pid),
            Self::Memory(r) => Some(r.pid()),
            Self::SelectMap(pid, ..) | Self::Controller(pid, _) => Some(*pid),
            Self::Switch(s) if !s.mouse => Some(s.pid),
            Self::Boss(_) => Some(crate::product::boss::MODEL),
            Self::CalibrateKeys(r) => Some(r.pid),
            Self::Actuation(r) => Some(r.pid),
            Self::SampleSurface(r) => Some(r.pid),
            Self::ReviewStaticColor(r) => Some(r.pid),
            Self::ReviewHeadsetLighting(unit, _) => Some(unit.pid),
            Self::TestHeadsetColors(review) => Some(review.unit().pid),
            Self::PlayHeadset { sample, .. } => Some(sample.unit().pid),
            Self::QuickLighting(p) => Some(p.pid),
            Self::Cooling(r) => Some(r.pid),
            Self::PowerLight(r) => Some(r.pid),
            Self::MicSource(r) => Some(r.pid),
            Self::SpeakerPreset(a) => Some(a.target.pid),
            Self::ReturnXbox(action) => Some(action.unit().pid),
            Self::ControllerLed(action) => Some(action.unit().pid),
            Self::ControllerPulse(action) => Some(action.unit().pid),
            Self::CameraDefaults(unit) => Some(unit.pid),
            Self::CameraView { action, .. } => Some(action.unit().pid),
            Self::Pod(..) => Some(crate::catalog::onboard::pod::PID),
            _ => None,
        }
    }
    /// A receiver child is keyed by its logical PID, but any new transport
    /// must be opened on the same physical master the editor saw.
    pub fn hybrid_profile_change_pid(&self) -> Option<u16> {
        use crate::catalog::onboard::Request as R;
        match self {
            Self::Switch(s) => Some(s.pid),
            Self::Activate(s, _) => Some(s.pid),
            Self::Memory(R::Activate(inv, _)) => Some(inv.pid),
            Self::Memory(R::Store(plan)) => Some(plan.source.pid),
            _ => None,
        }
        .filter(|pid| crate::catalog::gaming::hybrid::test_connection(*pid))
    }

    fn hybrid_write_pid(&self) -> Option<u16> {
        if let Self::RestoreSettings(request) = self
            && request.touches_gaming_mode()
            && crate::catalog::gaming::hybrid::test_connection(request.unit.pid)
        {
            return Some(request.unit.pid);
        }
        if let Self::Change(change) = self
            && matches!(
                change.control,
                crate::catalog::Control::GameMode { .. } | crate::catalog::Control::BladeGame
            )
            && crate::catalog::gaming::hybrid::test_connection(change.pid)
        {
            Some(change.pid)
        } else {
            self.hybrid_profile_change_pid()
        }
    }

    // Firmware reads and controller calibration are bound to a USB arrival,
    // but cannot change the gaming profile or consume its transition barrier.
    pub fn profile_pid(&self) -> Option<u16> {
        match self {
            Self::ReadSlots(_)
            | Self::ReadMacroStorage(_)
            | Self::Firmware(_)
            | Self::Controller(..) => None,
            _ => self.arrival_pid(),
        }
    }
    /// A receiver child is keyed by its logical PID, but any new transport
    /// must be opened on the same physical master the editor saw.
    pub fn arrival_pid(&self) -> Option<u16> {
        match self {
            Self::Switch(s) => Some(s.pid),
            Self::Activate(s, _) => Some(s.pid),
            Self::ReadKeys(pid, _) | Self::ReadSlots(pid) | Self::ReadMacroStorage(pid) => {
                Some(*pid)
            }
            Self::Firmware(target) => Some(target.transport()),
            Self::ActivateButtons(s) => Some(s.plan().pid),
            Self::Sensitivity(r) => Some(r.sensor.pid),
            Self::Panel(pid) => Some(*pid),
            #[cfg(windows)]
            Self::InputSupport(pid) | Self::LightingOwner(pid, _) => Some(*pid),
            Self::Edit(pid, ..) | Self::Tracking(pid, ..) => Some(*pid),
            Self::Assign(s, _) => Some(s.pid),
            Self::RestoreKeys(pid, ..) => Some(*pid),
            Self::Indicators(indicators::Command::Start { device, .. }) => Some(device.pid),
            Self::SystemAudio(r) => Some(r.pid),
            Self::Emote(Some(_)) => Some(crate::catalog::emote::PID),
            Self::Freyja(r) => Some(r.pid),
            Self::Fans(r) => Some(r.pid),
            Self::PadShortcut { .. } => Some(PAD),
            Self::Backlight(r) => Some(r.pid),
            Self::LightingRule(r) => Some(r.pid),
            Self::Polling(r, _) | Self::ReviseRate(_, r) => Some(r.pid),
            Self::StopRate(pid, _) => Some(*pid),
            Self::RestoreSettings(r) => Some(r.unit.pid),
            Self::Open(id) => ROUTES.iter().find(|r| r.id == *id).map(|r| r.pid),
            Self::DockLight(..) => Some(DOCK),
            Self::InspectDock(pid) | Self::Pair(pid, _) | Self::Unpair(pid, _) => Some(*pid),
            _ => self.editor_pid(),
        }
    }
}
pub struct LiveButtonFailure {
    pub message: String,
    pub step: Option<side_buttons::Step>,
}
impl From<String> for LiveButtonFailure {
    fn from(message: String) -> Self {
        Self {
            message,
            step: None,
        }
    }
}

fn device_error(error: anyhow::Error, status: &mut Option<DeviceStatus>) -> String {
    *status = error.downcast_ref().copied();
    format!("{error:#}")
}

type Dispatch = (Result<Reply>, Option<DeviceStatus>, Option<WriteEvidence>);

pub struct Delivery {
    pub completed: Option<RequestId>,
    pub reply: Reply,
    /// Only a rejection that reached this request's error boundary. A
    /// recovered retry or an unrelated background probe never supplies it.
    pub status: Option<DeviceStatus>,
    /// Additional evidence on failure. No inference from an error string or
    /// from a later, unrelated read of the same numeric device ID.
    pub write: Option<WriteEvidence>,
}
impl Delivery {
    pub fn finish(&self, pending: &mut Option<RequestId>) -> bool {
        if self.completed.is_some() && self.completed == *pending {
            *pending = None;
            true
        } else {
            false
        }
    }
}

// Only explicitly armed, gated input sessions request these read-only
// samples. The exact connection arrival and active slot are part of the key.
type GamingKey = (u16, crate::catalog::units::Unit, Option<u8>);
type GamingWatch =
    std::sync::Arc<std::sync::Mutex<BTreeMap<GamingKey, (Instant, Option<(Instant, bool)>)>>>;

fn sample_gaming(state: &Session, watches: &GamingWatch) {
    let now = Instant::now();
    let keys = {
        let mut watch = watches.lock().unwrap_or_else(|e| e.into_inner());
        watch.retain(|_, (requested, _)| now.duration_since(*requested) < Duration::from_secs(2));
        watch.keys().copied().collect::<Vec<_>>()
    };
    for key @ (pid, unit, slot) in keys {
        let started = Instant::now();
        let sample = (state.arrival(pid) == Some(unit))
            .then(|| {
                on_unit(Some(unit), || {
                    crate::catalog::gaming::active_via(pid, &state.radios, slot)
                })
                .ok()
            })
            .flatten()
            .map(|active| (started, active));
        if let Some((_, previous)) = watches
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get_mut(&key)
        {
            *previous = sample;
        }
    }
}

type HybridAutomatic =
    std::sync::Arc<std::sync::Mutex<std::collections::BTreeSet<crate::catalog::units::Unit>>>;

fn hybrid_automatic_scope<'a>(
    arrivals: &'a BTreeMap<u16, crate::catalog::units::Unit>,
    radios: &'a crate::pairing::radio::Routes,
    modes: &'a input_mode::Modes,
) -> impl Fn(
    u16,
) -> (
    Option<crate::catalog::units::Unit>,
    Option<crate::catalog::units::Unit>,
) + 'a {
    move |pid| {
        let arrival = arrivals.get(radios.get(&pid).unwrap_or(&pid)).copied();
        let protected = match arrival {
            Some(unit) => Some(unit).filter(|unit| modes.hybrid_protected(*unit)),
            None => modes.hybrid_protected_pid(pid),
        };
        (arrival, protected)
    }
}

fn protected_hybrid<'a>(
    arrivals: &'a BTreeMap<u16, crate::catalog::units::Unit>,
    radios: &'a crate::pairing::radio::Routes,
    modes: &'a input_mode::Modes,
) -> impl Fn(u16) -> Option<crate::catalog::units::Unit> + 'a {
    let scope = hybrid_automatic_scope(arrivals, radios, modes);
    move |pid| scope(pid).1
}

fn publish_hybrid_pending(state: &catalog_state::Devices, shared: &HybridAutomatic) -> bool {
    let next = state.hybrid_pending();
    let mut pending = shared.lock().unwrap_or_else(|e| e.into_inner());
    if *pending == next {
        return false;
    }
    *pending = next;
    true
}

// A short Windows channel timeout can sleep for another whole timer tick.
// Use the ordinary interruptible wait for the long part, then sleep in
// small slices until the direct matrix deadline. No spinning or changes to
// the system timer. Even on deadline a queued command still wins.
#[cfg(any(windows, test))]
fn wait_for_matrix<T>(
    commands: &std::sync::mpsc::Receiver<T>,
    deadline: Instant,
) -> std::result::Result<T, RecvTimeoutError> {
    let wait = deadline.saturating_duration_since(Instant::now());
    let coarse = wait.saturating_sub(Duration::from_millis(16));
    let mut result = commands.recv_timeout(coarse);
    while matches!(result, Err(RecvTimeoutError::Timeout)) {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            break;
        }
        std::thread::sleep(left.min(Duration::from_millis(4)));
        result = commands.recv_timeout(Duration::ZERO);
    }
    result
}

#[cfg(windows)]
struct DeferredHybrid {
    request: Box<Request>,
    after: crate::game_input::hybrid::physical::AfterHybrid,
    deadline: Instant,
}
#[cfg(windows)]
impl DeferredHybrid {
    fn ready(&self, now: Instant, power: (bool, u64)) -> Option<bool> {
        if power != (false, self.after.power_generation) || now >= self.deadline {
            return Some(false);
        }
        self.after.ready()
    }

    fn receive(
        pending: &mut Option<Self>,
        commands: &std::sync::mpsc::Receiver<Message>,
        wait: Duration,
        power: (bool, u64),
    ) -> std::result::Result<Message, RecvTimeoutError> {
        let Some(ticket) = pending else {
            return commands.recv_timeout(wait);
        };
        match ticket.ready(Instant::now(), power) {
            None => return commands.recv_timeout(wait.min(Duration::from_millis(30))),
            Some(true) => {
                // A queued shutdown, wake or replacement can still revoke it.
                match commands.recv_timeout(Duration::ZERO) {
                    Err(RecvTimeoutError::Timeout) => {}
                    queued => return queued,
                }
            }
            Some(false) => {}
        }
        Ok(Message::AfterHybrid(pending.take().unwrap()))
    }

    fn cancel(self, finish: &impl Fn(RequestId, Reply)) {
        self.after.cancel();
        finish(
            self.request.id,
            aborted(
                self.request.job,
                "Device operation cancelled. Check Advanced Shortcut Control and try again.".into(),
            ),
        );
    }

    fn resume(
        self,
        now: Instant,
        power: (bool, u64),
        deferred: &mut Option<Self>,
        finish: &impl Fn(RequestId, Reply),
    ) -> Option<Request> {
        match self.ready(now, power) {
            Some(true) if deferred.is_none() && self.after.dispatch() => {
                return Some(*self.request);
            }
            None if deferred.is_none() => *deferred = Some(self),
            _ => self.cancel(finish),
        }
        None
    }
}

enum Message {
    Keypad(crate::catalog::onboard::local::map_light::Watch),
    Request(Box<Request>),
    Reactive(Box<crate::chroma::reactive::Ticket>),
    #[cfg(windows)]
    AfterHybrid(DeferredHybrid),
    Wake,
    EnableLighting(Arc<AtomicBool>),
    DeviceLighting(u64),
    ReleaseLighting(LightingRelease, Instant, Sender<Result<(), String>>),
    CancelLighting(Box<Request>),
}
impl From<Request> for Message {
    fn from(request: Request) -> Self {
        Self::Request(Box::new(request))
    }
}

// The queue has no non-consuming peek. Keep its oldest item for the
// normal dispatcher when a request arrives between battery queries.
fn waiting_for_worker(queued: &mut Option<Message>, messages: &Receiver<Message>) -> bool {
    if queued.is_some() {
        return true;
    }
    match messages.try_recv() {
        Ok(message) => {
            *queued = Some(message);
            true
        }
        Err(TryRecvError::Disconnected) => true,
        Err(TryRecvError::Empty) => false,
    }
}

pub struct Worker {
    pub chroma: std::sync::Arc<std::sync::OnceLock<crate::chroma::Feed>>,
    // Power events and lighting handoffs wake the worker without a UI job.
    tx: Sender<Message>,
    monitor_dpi: std::sync::Arc<std::sync::atomic::AtomicBool>,
    gaming_watch: GamingWatch,
    #[cfg_attr(not(windows), allow(dead_code))]
    hybrid_automatic: HybridAutomatic,
    lighting_disabled: Arc<AtomicBool>,
    device_lighting: scenes::DeviceLighting,
    release_pending: Arc<std::sync::Mutex<Option<LightingRelease>>>,
    pub rx: Receiver<Delivery>,
    last_id: u64,
    handle: Option<thread::JoinHandle<()>>,
}
impl Drop for Worker {
    fn drop(&mut self) {
        // Like input-mode commands, shutdown never owns a UI completion.
        // It must still reach the thread if the request counter is exhausted.
        let _ = self.tx.send(Message::from(Request {
            id: RequestId(0),
            job: Job::Quit,
            arrival: None,
        }));
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

const PAIR_POLL: Duration = Duration::from_millis(40);
const TICK: Duration = Duration::from_secs(1);
const PRESENCE_INTERVAL: Duration = Duration::from_secs(2);
const POWER_INTERVAL: Duration = Duration::from_secs(5);
const INVENTORY_INTERVAL: Duration = Duration::from_secs(20);

impl Worker {
    /// Only the desktop can deliver the separate foreground approval.
    /// A queued or discarded ticket cannot outlive that permission.
    pub fn allow_reactive(&self, ticket: crate::chroma::reactive::Ticket) -> bool {
        !self.lighting_disabled.load(Ordering::Acquire)
            && self.tx.send(Message::Reactive(Box::new(ticket))).is_ok()
    }

    pub fn gaming_active(
        &self,
        pid: u16,
        unit: crate::catalog::units::Unit,
        slot: Option<u8>,
    ) -> bool {
        self.gaming_sample(pid, unit, slot)
            .is_some_and(|(_, active)| active)
    }
    #[cfg(windows)]
    pub fn hybrid_automatic_pending(&self, unit: crate::catalog::units::Unit) -> bool {
        self.hybrid_automatic
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains(&unit)
    }
    /// Return the timestamp as well as the confirmed live indicator state,
    /// so a closing Hybrid session can reject pre-restoration samples.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub fn gaming_sample(
        &self,
        pid: u16,
        unit: crate::catalog::units::Unit,
        slot: Option<u8>,
    ) -> Option<(Instant, bool)> {
        let mut watch = self.gaming_watch.lock().unwrap_or_else(|e| e.into_inner());
        let entry = watch
            .entry((pid, unit, slot))
            .or_insert((Instant::now(), None));
        entry.0 = Instant::now();
        entry
            .1
            .filter(|(at, _)| at.elapsed() < Duration::from_secs(2))
    }
    pub fn manage_lighting(&mut self, enabled: bool) {
        if enabled {
            if self.lighting_disabled.load(Ordering::Acquire) {
                // Never clear an opt-out while earlier requests or players can
                // still use it. Re-enable only after the worker has released
                // them, even if the user toggles twice between device frames.
                self.lighting_disabled = Arc::default();
                let _ = self
                    .tx
                    .send(Message::EnableLighting(self.lighting_disabled.clone()));
            }
        } else {
            self.lighting_disabled.store(true, Ordering::Release);
            let _ = self.tx.send(Message::Wake);
        }
    }
    pub fn manage_device_lighting(&self, disabled: &std::collections::BTreeSet<String>) {
        if let Some(generation) = self.device_lighting.update(disabled) {
            // Revoke now, but grant only after earlier jobs have passed
            // through the queue and the previous players have been dropped.
            let _ = self.tx.send(Message::DeviceLighting(generation));
        }
    }
    /// Explicit local release is not an external-controller handoff. Keep the
    /// old lease alive only until the worker joins its senders and restores it.
    pub fn release_lighting(
        &self,
        action: LightingRelease,
        deadline: Instant,
    ) -> Receiver<Result<(), String>> {
        let (tx, rx) = channel();
        let mut pending = self
            .release_pending
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if pending.is_some() {
            let _ = tx.send(Err("Lighting operation already pending".into()));
        } else {
            *pending = Some(action.clone());
            if self
                .tx
                .send(Message::ReleaseLighting(action, deadline, tx))
                .is_err()
            {
                *pending = None;
            }
        }
        rx
    }

    /// Only for a user-confirmed forced exit. A stalled device must not hold
    /// the process open in Drop after the user has explicitly abandoned it.
    pub fn abandon_stalled_lighting(&mut self) {
        if self
            .release_pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_some()
        {
            self.lighting_disabled.store(true, Ordering::Release);
            self.handle.take();
        }
    }

    pub fn resume_lighting_after_release(&mut self) {
        // Cancellation can arrive before the worker reaches its release
        // barrier. A fresh permission must be queued behind that barrier.
        self.lighting_disabled = Arc::default();
        let _ = self
            .tx
            .send(Message::EnableLighting(self.lighting_disabled.clone()));
    }

    pub fn monitor_dpi(&self, enabled: bool) {
        self.monitor_dpi
            .store(enabled, std::sync::atomic::Ordering::Relaxed);
    }
    pub fn submit(&mut self, job: Job) -> Result<RequestId> {
        self.submit_on(job, None)
    }
    pub fn submit_on(
        &mut self,
        job: Job,
        arrival: Option<crate::catalog::units::Unit>,
    ) -> Result<RequestId> {
        let id = self.next_id()?;
        let cancelled = self
            .release_pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .is_some_and(|action| action.cancel_submission(&job, arrival));
        let request = Request { id, job, arrival };
        let message = if cancelled {
            // A normal typed rejection must still finish the UI request;
            // returning a submission error would mark the worker stopped.
            Message::CancelLighting(Box::new(request))
        } else {
            Message::from(request)
        };
        self.tx
            .send(message)
            .map_err(|_| anyhow::anyhow!("Device worker stopped"))?;
        Ok(id)
    }
    fn next_id(&mut self) -> Result<RequestId> {
        self.last_id = self.last_id.checked_add(1).context("No more request IDs")?;
        Ok(RequestId(self.last_id))
    }
    #[cfg(windows)]
    pub fn submit_after_hybrid(
        &mut self,
        job: Job,
        arrival: Option<crate::catalog::units::Unit>,
        after: crate::game_input::hybrid::physical::AfterHybrid,
    ) -> Result<RequestId> {
        // Reserve the normal completion ID immediately. Keep servicing the
        // worker queue, especially the Guard's stop command, while waiting.
        let id = self.next_id()?;
        if arrival != Some(after.unit)
            || job.hybrid_write_pid() != Some(after.unit.pid)
            || !after.claim()
        {
            after.cancel();
        }
        self.tx
            .send(Message::AfterHybrid(DeferredHybrid {
                request: Box::new(Request { id, job, arrival }),
                after,
                deadline: Instant::now() + Duration::from_secs(10),
            }))
            .map_err(|_| anyhow::anyhow!("Device worker stopped"))?;
        Ok(id)
    }
    /// Lets a listener thread change the device mode on this thread.
    pub fn input_mode(&self) -> input_mode::Host {
        let tx = self.tx.clone();
        input_mode::Host::new(move |cmd| {
            tx.send(Message::from(Request {
                id: RequestId(0),
                job: Job::InputMode(cmd),
                arrival: None,
            }))
            .is_ok()
        })
    }
    /// `wake` runs on the worker thread after each delivery.
    pub fn start(wake: Wake) -> Self {
        let (tx, request) = channel::<Message>();
        #[cfg(any(target_os = "linux", target_os = "windows", target_os = "macos"))]
        let power_tx = tx.clone();
        let (res, rx) = channel();
        let monitor_dpi = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let enabled = monitor_dpi.clone();
        let gaming_watch = GamingWatch::default();
        let watched_gaming = gaming_watch.clone();
        let hybrid_automatic = HybridAutomatic::default();
        let automatic_pending = hybrid_automatic.clone();
        let lighting_disabled = Arc::new(AtomicBool::new(false));
        let initial_lighting = lighting_disabled.clone();
        let device_lighting = scenes::DeviceLighting::default();
        let device_policy = device_lighting.clone();
        let release_policy = device_lighting.clone();
        let release_pending = Arc::new(std::sync::Mutex::new(None::<LightingRelease>));
        let pending_release = release_pending.clone();
        let chroma = std::sync::Arc::new(std::sync::OnceLock::<crate::chroma::Feed>::new());
        let events = chroma.clone();
        let handle = thread::spawn(crate::catalog::units::scoped(move || {
            let _device_policy = scenes::install_device_lighting(device_policy);
            let deliver = |completed, reply, status, write| {
                let _ = res.send(Delivery {
                    completed,
                    reply,
                    status,
                    write,
                });
                wake.now();
            };
            let send = |reply| deliver(None, reply, None, None);
            let finish = |id, reply| deliver(Some(id), reply, None, None);
            let rejected = |id, reply| deliver(Some(id), reply, None, Some(WriteEvidence::NotSent));
            let mut state = Session {
                lighting_revoked: initial_lighting,
                ..Default::default()
            };
            #[cfg(target_os = "linux")]
            state.adaptive.wake_on_power(Wake::new(move || {
                let _ = power_tx.send(Message::Wake);
            }));
            #[cfg(any(target_os = "windows", target_os = "macos"))]
            let desktop_power = power_events::Listener::start(Wake::new(move || {
                let _ = power_tx.send(Message::Wake);
            }));
            #[cfg(windows)]
            let shutdown = desktop_power.shutdown_worker();
            #[cfg(any(target_os = "windows", target_os = "macos"))]
            let mut last_desktop_caps = desktop_power.capabilities();
            #[cfg(any(target_os = "windows", target_os = "macos"))]
            send(Reply::DesktopPowerCapabilities(last_desktop_caps));
            let mut input_modes = input_mode::Modes::default();
            #[cfg(any(target_os = "windows", target_os = "macos"))]
            let mut last_desktop_power = (false, 0u64);
            #[cfg(not(any(windows, target_os = "macos")))]
            let last_desktop_power = (false, 0u64);
            #[cfg(any(target_os = "windows", target_os = "macos"))]
            let mut lighting_power = (false, 0u64);
            #[cfg(target_os = "windows")]
            if !unsynapsed_engine::TEST_SUPPORT
                && crate::catalog::units::selected().is_none()
                && let Err(e) = crate::wheel::lines::recover()
            {
                send(Reply::BrowserStopped(
                    0,
                    format!(
                        "Cannot recover the previous Windows scroll setting. Check Mouse settings. {e:#}"
                    ),
                ));
            }
            use crate::catalog::units::Unit;
            let mut pairing: Option<(RequestId, crate::pairing::Pairing, Unit)> = None;
            let mut reviewed: Option<(crate::pairing::Review, Unit)> = None;
            let mut tick = Instant::now() + TICK;
            let mut frame_floor = Instant::now();
            let mut last_tokens = BTreeMap::new();
            let mut last_rules = BTreeMap::new();
            let mut last_resets = std::collections::BTreeSet::new();
            let mut last_classic = BTreeMap::new();
            let mut last_power = BTreeMap::new();
            let mut last_cooling = BTreeMap::new();
            let mut last_fans = BTreeMap::new();
            let mut last_oled = Vec::new();
            let mut fan_tick = Instant::now();
            let mut colors_floor = Instant::now();
            let mut sdk_poll = Instant::now();
            let mut clutch: Option<sensitivity::Clutch> = None;
            let mut side_keys: Option<side_buttons::Active> = None;
            let release = |held: sensitivity::Clutch| {
                send(Reply::Sensitivity(
                    held.release()
                        .map_err(|e| format!("Sensitivity clutch stopped. {e:#}")),
                ));
            };
            let mut poll = Instant::now();
            let mut focus_check = Instant::now();
            #[cfg(windows)]
            let mut deferred: Option<DeferredHybrid> = None;
            let mut queued = None;
            loop {
                if scenes::device_lighting_pending().is_some() {
                    state.reconcile_device_lighting();
                }
                // This observer reads USB inventory only. Keep processing
                // other requests while the controller leaves its PC route.
                if let Some(watch) = &mut state.xbox_return
                    && let Some(result) = watch.tick()
                {
                    send(Reply::XboxReturn(watch.unit(), Ok(result)));
                    state.xbox_return = None;
                }
                if let Some(reply) = state.tick_controller_pulse(pairing.is_some()) {
                    send(reply);
                }
                let game_haptics = state.freyja.playing_game();
                if let Err(e) = state
                    .freyja
                    .tick(&state.usb, &state.arrivals, pairing.is_some())
                {
                    let reason = if game_haptics {
                        format!("Game haptics stopped. {e:#}")
                    } else {
                        format!("Audio pulses stopped. {e:#}")
                    };
                    send(Reply::Freyja(Err(reason)));
                }
                if reviewed.as_ref().is_some_and(|(r, _)| r.expired()) {
                    reviewed = None;
                }
                if Instant::now() >= fan_tick {
                    let fans = state.extra.tick_fans(&send);
                    if fans != last_fans {
                        last_fans.clone_from(&fans);
                        send(Reply::Fans(fans));
                    }
                    let cooling = state.extra.tick_cooling(&send);
                    if cooling != last_cooling {
                        last_cooling.clone_from(&cooling);
                        send(Reply::Cooling(cooling));
                    }
                    fan_tick = Instant::now() + Duration::from_millis(200);
                }
                let screens = state.shows.status();
                if screens != last_oled {
                    last_oled.clone_from(&screens);
                    send(Reply::OledStatus(screens));
                }
                let power = state.extra.power_status();
                if power != last_power {
                    last_power.clone_from(&power);
                    send(Reply::PowerRules(power));
                }
                let rules = state.adaptive.status();
                if rules != last_rules
                    || state.reset_lighting != last_resets
                    || state.games.classic != last_classic
                {
                    last_rules.clone_from(&rules);
                    last_resets.clone_from(&state.reset_lighting);
                    last_classic.clone_from(&state.games.classic);
                    send(Reply::LightingRules {
                        adaptive: rules,
                        reset: last_resets.clone(),
                        classic: last_classic.clone(),
                    });
                }
                let button_wake = if state.buttons.is_empty() {
                    None
                } else {
                    state
                        .managed_lighting(|s| s.sample_buttons(pairing.is_none(), &send))
                        .flatten()
                };
                let tokens = state.scene_tokens();
                if tokens != last_tokens {
                    last_tokens.clone_from(&tokens);
                    send(Reply::SceneTokens(tokens));
                }
                if state.held_map.as_ref().is_some_and(|m| !m.pressed()) {
                    state.end_keymap(&send);
                }
                if clutch.as_ref().is_some_and(|held| !held.pressed())
                    && let Some(held) = clutch.take()
                {
                    release(held);
                }
                // A player may change between ticks. Reconsider the capture
                // deadline without shortening the last transfer's quiet time.
                let (frame, colors) =
                    state
                        .live
                        .frame_deadlines(frame_floor, &state.panels, colors_floor);
                let deadline = if pairing.is_some() {
                    poll
                } else if !state.retrying_mouse() && state.live.animated() {
                    frame.min(tick)
                } else {
                    tick
                };
                let deadline = if pairing.is_none() && state.panels.animated() {
                    deadline.min(colors)
                } else {
                    deadline
                };
                if pairing.is_none() && state.extra.turns_pending() && Instant::now() >= focus_check
                {
                    state.extra.focus_turns(&state.radios, &send);
                    focus_check = Instant::now() + Duration::from_millis(180);
                }
                let wake_at = if pairing.is_none() && state.extra.turns_pending() {
                    deadline.min(focus_check)
                } else {
                    deadline
                };
                let wake_at = if clutch.is_some() || state.held_map.is_some() {
                    wake_at.min(Instant::now() + Duration::from_millis(10))
                } else if side_keys.is_some() {
                    wake_at.min(Instant::now() + Duration::from_millis(60))
                } else {
                    wake_at
                };
                let deadline = if pairing.is_none()
                    && let Some(d) = state.emote.deadline()
                {
                    deadline.min(d)
                } else {
                    deadline
                };
                let deadline = if pairing.is_none()
                    && let Some(next) = state.shows.deadline()
                {
                    deadline.min(next)
                } else {
                    deadline
                };
                let wake_at = button_wake
                    .map_or(wake_at, |time| time.min(wake_at))
                    .min(deadline);
                // Local input and meter wakes skip USB and lighting work.
                // They must not increase polling or frame rates on other devices.
                let blocked = state.lighting_revoked.clone();
                let wake_at = if pairing.is_none()
                    && !blocked.load(std::sync::atomic::Ordering::Acquire)
                    && let Some(next) = state.panels.sample_keys()
                {
                    wake_at.min(next)
                } else {
                    wake_at
                };
                let wake_at = state.freyja.deadline().map_or(wake_at, |t| wake_at.min(t));
                let wake_at = state
                    .controller_pulse
                    .deadline()
                    .map_or(wake_at, |t| wake_at.min(t));
                // Merely enabling the listener doesn't start any USB polling.
                let watching = pairing.is_none()
                    && !state.lighting_disabled
                    && events.get().is_some_and(|s| {
                        s.listening() || state.games.active() || state.games.reactive.is_some()
                    });
                let wake_at = if watching {
                    wake_at.min(sdk_poll)
                } else {
                    wake_at
                };
                let wake_at = state
                    .blade
                    .as_ref()
                    .map_or(wake_at, |watch| wake_at.min(watch.next));
                let wait = wake_at.saturating_duration_since(Instant::now());
                let received = if let Some(message) = queued.take() {
                    Ok(message)
                } else {
                    #[cfg(windows)]
                    if wake_at == colors
                        && !wait.is_zero()
                        && deferred.is_none()
                        && pairing.is_none()
                        && state.panels.fast_matrix()
                    {
                        wait_for_matrix(&request, wake_at)
                    } else {
                        DeferredHybrid::receive(&mut deferred, &request, wait, last_desktop_power)
                    }
                    #[cfg(not(windows))]
                    request.recv_timeout(wait)
                };
                // Recheck on both queued requests and timer wakes, before
                // another frame, profile operation or shutdown restoration.
                state.manage_lighting(!blocked.load(std::sync::atomic::Ordering::Acquire));
                if scenes::device_lighting_pending().is_some() {
                    state.reconcile_device_lighting();
                }
                #[cfg(target_os = "linux")]
                if let Some(Err(e)) = state.managed_lighting(|s| {
                    s.linux_power(pairing.is_some(), PowerCheck::Running, &send)
                }) {
                    send(Reply::Error(format!("{e:#}")));
                }
                #[cfg(target_os = "linux")]
                let power_blocked = state.adaptive.power_preparing();
                #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
                let power_blocked = false;
                #[cfg(any(target_os = "windows", target_os = "macos"))]
                let power_blocked = {
                    let power_events::Pending {
                        sleeping,
                        shutting_down,
                        generation,
                        capabilities: caps,
                        ..
                    } = desktop_power.drain();
                    let blocked = sleeping || shutting_down;
                    let power = (blocked, generation);
                    if power != last_desktop_power {
                        if !lighting_power::keeps_reading(last_desktop_power, power) {
                            send(Reply::DockSleep(None));
                        }
                        last_desktop_power = power;
                        state.live.invalidate();
                        state.extra.pause_snap_tap(blocked, &send);
                        // A pre-suspend read cannot authorize a post-resume lease.
                        let mut watch = watched_gaming.lock().unwrap_or_else(|e| e.into_inner());
                        for (_, sample) in watch.values_mut() {
                            *sample = None;
                        }
                        drop(watch);
                        #[cfg(windows)]
                        input_modes.set_hybrid_power_blocked(blocked, generation);
                        send(Reply::InputPower {
                            blocked,
                            generation,
                        });
                    }
                    if caps != last_desktop_caps {
                        last_desktop_caps = caps;
                        send(Reply::DesktopPowerCapabilities(caps));
                    }
                    #[cfg(windows)]
                    if shutting_down && !state.session_ended {
                        let claim = shutdown.take();
                        let result = state.end_session_lighting(
                            claim.as_ref().map_or_else(Instant::now, |c| c.deadline),
                            sleeping || pairing.is_some(),
                            &send,
                        );
                        drop(claim);
                        if let Err(e) = result {
                            send(Reply::Error(format!("{e:#}")));
                        }
                    }
                    if pairing.is_none() && !(cfg!(windows) && shutting_down) {
                        let transition = power != lighting_power;
                        let resumed = !blocked && transition;
                        lighting_power = power;
                        #[cfg(windows)]
                        if resumed {
                            state.revalidate_lighting_owners_on_wake();
                        }
                        // Losing a listener may restore a sleep-only rule.
                        // Keep that work out of pairing and behind the same
                        // ownership check as an ordinary resume.
                        if let Err(e) = state
                            .adaptive
                            .set_desktop_capabilities(caps, &mut state.panels)
                        {
                            send(Reply::Error(format!("{e:#}")));
                        }
                        if state.lighting.needs_sleep()
                            && (transition || !(caps.sleep || caps.shutdown))
                        {
                            let event = if !(caps.sleep || caps.shutdown) {
                                PowerEvent::Unavailable
                            } else if blocked {
                                PowerEvent::Sleep
                            } else {
                                PowerEvent::Wake
                            };
                            state.managed_lighting(|s| {
                                let dock = s.arrival(DOCK);
                                dedicated_lighting(
                                    &mut s.lighting,
                                    s.link.as_mut(),
                                    &mut s.live,
                                    &mut s.games,
                                    Some((event, dock)),
                                    &send,
                                );
                            });
                        }
                        if let Err(e) = state.adaptive.desktop_power_event(
                            &mut state.panels,
                            sleeping,
                            shutting_down,
                            resumed,
                        ) {
                            send(Reply::Error(format!("{e:#}")));
                        }
                    }
                    blocked
                };
                if power_blocked || pairing.is_some() {
                    state.games.reactive = None;
                }
                // A sleep/wake pair ends the manual headset session even
                // when both events arrived during the same worker request.
                if (pairing.is_none() || power_blocked)
                    && state.panels.has_headset()
                    && let Some(Err(e)) = state.managed_lighting(|s| {
                        s.panels.headset_power(power_blocked, last_desktop_power.1)
                    })
                {
                    send(Reply::Error(format!("{e:#}")));
                }
                #[cfg(any(windows, target_os = "macos"))]
                let blade_power = || {
                    let p = desktop_power.drain();
                    (p.sleeping || p.shutting_down, p.generation)
                };
                #[cfg(not(any(windows, target_os = "macos")))]
                let blade_power = || (power_blocked, 0);
                // Never poll ahead of a queued stop. A sleep/wake pair
                // invalidates the old arrival's approval even if the final
                // desktop state is already awake.
                if state.blade.is_some() {
                    if pairing.is_some() || power_blocked {
                        state.stop_indicators(&send);
                    } else if matches!(received, Err(RecvTimeoutError::Timeout) | Ok(Message::Wake))
                    {
                        state.poll_indicators(&blade_power, &send);
                    }
                }
                #[cfg(windows)]
                if (power_blocked
                    || matches!(&received, Err(RecvTimeoutError::Disconnected))
                    || matches!(&received, Ok(Message::Request(request)) if matches!(request.job, Job::Quit)))
                    && let Some(d) = deferred.take()
                {
                    d.cancel(&finish);
                }
                if !state.map_lights.is_empty()
                    && pairing.is_none()
                    && !power_blocked
                    && matches!(received, Ok(Message::Wake) | Err(RecvTimeoutError::Timeout))
                {
                    state.update_maps(false, &send);
                }
                let received = match received {
                    Ok(Message::Keypad(watch)) => {
                        state.track_map(watch);
                        if pairing.is_none() && !power_blocked {
                            state.update_maps(false, &send);
                        }
                        continue;
                    }
                    Ok(Message::Wake) => continue,
                    Ok(Message::Reactive(ticket)) => {
                        if watching && !power_blocked && !blocked.load(Ordering::Acquire) {
                            state.games.reactive =
                                Some(crate::chroma::reactive::Player::new(*ticket));
                            sdk_poll = Instant::now();
                        }
                        continue;
                    }
                    Ok(Message::CancelLighting(request)) => {
                        rejected(
                            request.id,
                            aborted(request.job, "Lighting operation cancelled".into()),
                        );
                        continue;
                    }
                    Ok(Message::ReleaseLighting(action, deadline, completion)) => {
                        let result = scenes::with_recovery_deadline(deadline, || {
                            state.release_local_lighting(
                                &action,
                                deadline,
                                pairing.is_some() || power_blocked,
                            )
                        });
                        // Revoke only AFTER the old senders have been joined.
                        // On an unsuccessful release fail closed as well.
                        match &action {
                            LightingRelease::All => {
                                state.lighting_revoked.store(true, Ordering::Release);
                                state.manage_lighting(false);
                            }
                            LightingRelease::Device(unit) => {
                                release_policy.revoke_after_release(*unit, deadline);
                                state.reconcile_device_lighting();
                            }
                            LightingRelease::Reset(pid, unit) => {
                                if result.is_err() {
                                    state.discard_failed_reset(*pid, *unit);
                                }
                            }
                        }
                        *pending_release.lock().unwrap_or_else(|e| e.into_inner()) = None;
                        let _ = completion.send(result.map_err(|e| format!("{e:#}")));
                        wake.now();
                        continue;
                    }
                    Ok(Message::DeviceLighting(generation)) => {
                        let blocked_resets = state
                            .reset_lighting
                            .iter()
                            .copied()
                            .filter(|&(_, unit)| !scenes::device_lighting_allowed(unit))
                            .collect::<Vec<_>>();
                        scenes::finish_device_lighting(generation);
                        for scope in blocked_resets {
                            if scenes::device_lighting_allowed(scope.1) {
                                state.reset_lighting.remove(&scope);
                            }
                        }
                        continue;
                    }
                    #[cfg(windows)]
                    Ok(Message::AfterHybrid(d)) => {
                        let Some(request) =
                            d.resume(Instant::now(), last_desktop_power, &mut deferred, &finish)
                        else {
                            continue;
                        };
                        Ok(request)
                    }
                    Ok(Message::EnableLighting(next)) => {
                        state.replace_lighting_permission(next);
                        continue;
                    }
                    Ok(Message::Request(request)) => Ok(*request),
                    Err(e) => Err(e),
                };
                // A stale request must not release the current device's held
                // buttons, DPI clutch or lighting before we reject it.
                let received = match received {
                    Ok(req)
                        if pending_release
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .as_ref()
                            .is_some_and(|action| action.cancel_request(&req, &state)) =>
                    {
                        rejected(
                            req.id,
                            aborted(req.job, "Lighting operation cancelled".into()),
                        );
                        continue;
                    }
                    Ok(mut req) => {
                        if let Job::RestoreSettings(r) = &mut req.job
                            && let Some(unit) = state.arrival(r.unit.pid)
                            && pending_release
                                .lock()
                                .unwrap_or_else(|e| e.into_inner())
                                .as_ref()
                                .is_some_and(|action| action.affects_endpoint(r.unit.pid, unit))
                        {
                            r.skip_lighting();
                        }
                        let power = if req.job.headset_unit().is_some() {
                            (power_blocked, last_desktop_power.1)
                        } else {
                            last_desktop_power
                        };
                        match state.preflight(req, power, &rejected) {
                            Some(req) => Ok(req),
                            None => continue,
                        }
                    }
                    Err(e) => Err(e),
                };
                // Do not release active input sessions for stale pairing reviews.
                // Both actions repeat this check when claiming the receiver.
                if let Ok(req) = &received
                    && let Some((receiver, removing)) = match req.job {
                        Job::Unpair(receiver, pid) => Some((receiver, Some(pid))),
                        Job::Pair(receiver, _) => Some((receiver, None)),
                        _ => None,
                    }
                {
                    let checked = reviewed
                        .as_mut()
                        .filter(|(_, unit)| Some(*unit) == req.arrival)
                        .context("Check the receiver again.")
                        .and_then(|(review, unit)| {
                            anyhow::ensure!(
                                !input_modes.hybrid_protected(*unit),
                                "Stop Advanced Shortcut Control before changing the receiver."
                            );
                            review.validate(receiver, removing)
                        });
                    if let Err(e) = checked {
                        reviewed = None;
                        let reason = format!("{e:#}");
                        finish(
                            req.id,
                            if removing.is_some() {
                                Reply::Unpaired(Err(reason))
                            } else {
                                Reply::Paired(Err(reason))
                            },
                        );
                        continue;
                    }
                }
                if let Some(keys) = side_keys.as_ref() {
                    let stopped = match &received {
                        Err(RecvTimeoutError::Disconnected) => true,
                        Ok(req) => req.job.ends_side_buttons(keys.pid()),
                        _ => false,
                    };
                    if (stopped || !keys.current())
                        && let Some(keys) = side_keys.take()
                    {
                        let result = if stopped {
                            keys.restore()
                        } else {
                            keys.release_focus()
                        };
                        if let Err(e) = result {
                            send(Reply::LiveButtons(Err(format!("{e:#}").into())));
                        }
                    }
                }
                // Release held keys on focus loss before any potentially slow
                // game lighting reads. The service has no access to input.
                if watching
                    && !state.lighting_disabled
                    && matches!(received, Err(RecvTimeoutError::Timeout))
                    && Instant::now() >= sdk_poll
                    && let Some(feed) = events.get()
                {
                    if let Some(Err(e)) = state.managed_lighting(|s| s.game_lights(feed, &blocked))
                    {
                        send(Reply::Error(format!("Could not resume lighting. {e:#}")));
                    }
                    sdk_poll = Instant::now()
                        + Duration::from_millis(if state.games.active() { 80 } else { 250 });
                }
                if matches!(received, Err(RecvTimeoutError::Timeout)) && Instant::now() < deadline {
                    continue;
                }
                if let Some(held) = clutch.take_if(|held| match &received {
                    Err(RecvTimeoutError::Disconnected) => true,
                    Ok(req) => req.job.ends_clutch(held.model()),
                    Err(RecvTimeoutError::Timeout) => false,
                }) {
                    release(held);
                }
                if matches!(
                    &received,
                    Err(RecvTimeoutError::Disconnected)
                        | Ok(Request {
                            job: Job::Quit | Job::Open(_) | Job::Pair(..) | Job::Unpair(..),
                            ..
                        })
                ) {
                    // Pairing can suspend the frame loop for an extended
                    // period. Release capture before any hardware cleanup.
                    state.live.interrupt_ambient(None, None);
                    if !matches!(
                        &received,
                        Ok(Request {
                            job: Job::Open(_),
                            ..
                        })
                    ) {
                        state.panels.interrupt_all_ambient();
                        if !power_blocked
                            && matches!(
                                &received,
                                Ok(Request {
                                    job: Job::Pair(..) | Job::Unpair(..),
                                    ..
                                })
                            )
                            && let Some(Err(e)) =
                                state.managed_lighting(|s| s.panels.stop_headset())
                        {
                            send(Reply::Error(format!("{e:#}")));
                        }
                    }
                    state.end_keymap(&send);
                    if !power_blocked
                        && matches!(
                            &received,
                            Err(RecvTimeoutError::Disconnected)
                                | Ok(Request { job: Job::Quit, .. })
                        )
                    {
                        state.update_maps(true, &send);
                    }
                    if matches!(
                        &received,
                        Err(RecvTimeoutError::Disconnected) | Ok(Request { job: Job::Quit, .. })
                    ) && let Some(Err(e)) = state.managed_lighting(Session::pause_games)
                    {
                        send(Reply::Error(format!("Could not resume lighting. {e:#}")));
                    }
                }
                let received = match received {
                    Ok(req) if state.changes_game_base(&req.job) => {
                        if let Some(Err(e)) = state.managed_lighting(|s| s.yield_game_pid(DOCK)) {
                            reviewed = None;
                            finish(req.id, aborted(req.job, format!("{e:#}")));
                            continue;
                        }
                        Ok(req)
                    }
                    other => other,
                };
                if let Ok(req) = &received {
                    state.live.invalidate();
                    if let Some(pid) = req.job.profile_pid() {
                        let mut watch = watched_gaming.lock().unwrap_or_else(|e| e.into_inner());
                        for ((id, _, _), (_, sample)) in watch.iter_mut() {
                            if *id == pid {
                                *sample = None;
                            }
                        }
                    }
                }
                match received {
                    Ok(Request {
                        id,
                        job:
                            Job::PadShortcut {
                                action,
                                generation,
                                at,
                            },
                        arrival,
                    }) if pairing.is_none() => {
                        let result = on_unit(arrival, || {
                            state.pad_shortcut(action, generation, at, blade_power)
                        });
                        finish(
                            id,
                            Reply::PadShortcut(generation, result.map_err(|e| format!("{e:#}"))),
                        );
                    }
                    Ok(Request {
                        id,
                        job: Job::Indicators(command),
                        arrival,
                    }) if pairing.is_none() || command == indicators::Command::Stop => {
                        let reply = on_unit(arrival, || state.indicators(command, &blade_power));
                        finish(id, reply);
                    }
                    Ok(Request {
                        job: Job::AudioGames(game),
                        ..
                    }) => {
                        state.extra.audio_games(
                            game,
                            &hybrid_automatic_scope(&state.arrivals, &state.radios, &input_modes),
                            &send,
                        );
                        state
                            .extra
                            .tick_snap_tap(&state.arrivals, &state.radios, &send);
                        if !power_blocked {
                            sample_gaming(&state, &watched_gaming);
                        }
                        if publish_hybrid_pending(&state.extra, &automatic_pending) {
                            wake.now();
                        }
                    }
                    Ok(Request {
                        job: Job::Turns(rules),
                        ..
                    }) => {
                        state.replace_turns(rules, &send);
                        focus_check = Instant::now();
                    }
                    Ok(Request {
                        job: Job::InputMode(cmd),
                        ..
                    }) => {
                        if let Some(error) = input_modes.process(cmd, pairing.is_some()) {
                            send(Reply::Error(error));
                        }
                        if !state.extra.hybrid_pending().is_empty() {
                            state.extra.retry_hybrid_automatic(
                                &hybrid_automatic_scope(
                                    &state.arrivals,
                                    &state.radios,
                                    &input_modes,
                                ),
                                &send,
                            );
                            if !power_blocked {
                                sample_gaming(&state, &watched_gaming);
                            }
                        }
                        if publish_hybrid_pending(&state.extra, &automatic_pending) {
                            wake.now();
                        }
                    }
                    Ok(Request { job: Job::Quit, .. }) | Err(RecvTimeoutError::Disconnected) => {
                        #[cfg(target_os = "linux")]
                        let was_pairing = pairing.is_some();
                        if let Some((active, ..)) = pairing.take() {
                            finish(
                                active,
                                Reply::Paired(Err("Pairing interrupted by shutdown".into())),
                            );
                        }
                        if let Some(monitor) = state.browser.take() {
                            let _ = monitor.stop();
                        }
                        #[cfg(windows)]
                        if state.has_lighting_restorations() {
                            state.revalidate_lighting_owners_on_wake();
                        }
                        if let Some(Err(e)) = state.managed_lighting(|s| {
                            #[cfg(target_os = "linux")]
                            {
                                s.linux_power(was_pairing, PowerCheck::Exit, &send)
                            }
                            #[cfg(not(target_os = "linux"))]
                            {
                                s.adaptive.stop(None, &mut s.panels)
                            }
                        }) {
                            eprintln!("{e:#}");
                        }
                        crate::activity::stop();
                        if let Some(Err(e)) = state.managed_lighting(|s| s.emote.stop()) {
                            eprintln!("{e:#}");
                        }
                        if let Some(Err(e)) =
                            state.managed_lighting(|s| s.panels.stop(None, None, None))
                        {
                            eprintln!("{e:#}");
                        }
                        if let Err(e) = state.extra.stop_all(
                            None,
                            &state.lighting_revoked,
                            &protected_hybrid(&state.arrivals, &state.radios, &input_modes),
                            &send,
                        ) {
                            eprintln!("{e:#}");
                        }
                        if let Err(e) = state.restore() {
                            eprintln!("{e:#}");
                        }
                        break;
                    }
                    Ok(Request {
                        id,
                        job: Job::StopPairing,
                        ..
                    }) => {
                        if let Some((active, ..)) = pairing.take() {
                            finish(
                                active,
                                Reply::Paired(Err(
                                    "Stopped waiting. Check the receiver before trying again."
                                        .into(),
                                )),
                            );
                        }
                        finish(id, Reply::Acknowledged);
                    }
                    Ok(Request {
                        id,
                        job: Job::StopBrowser,
                        ..
                    }) => {
                        finish(id, state.stop_browser().unwrap_or(Reply::Acknowledged));
                    }
                    Ok(Request {
                        id,
                        job: Job::ConfirmPair(request, receiver, pid),
                        ..
                    }) => {
                        if let Some((current, session, _)) = pairing.as_mut()
                            && *current == request
                            && let Err(e) = session.confirm(receiver, pid)
                        {
                            deliver(
                                Some(request),
                                Reply::Paired(Err(format!("{e:#}"))),
                                e.downcast_ref().copied(),
                                None,
                            );
                            pairing = None;
                        }
                        finish(id, Reply::Acknowledged);
                    }
                    Ok(Request { id, job, .. }) if pairing.is_some() => {
                        // A scan will be requested by the UI once the pairing completes.
                        // Reject, never buffer, writes targeting the previous occupant.
                        rejected(id, reject_for_pairing(job));
                    }
                    Ok(Request {
                        id,
                        job: job @ (Job::LiveButtons(_) | Job::ActivateButtons(_)),
                        arrival,
                    }) => {
                        let pid = job.profile_pid().expect("mouse input request");
                        let mut status = None;
                        let result = (|| -> Result<_> {
                            if let Some(previous) = side_keys.take() {
                                previous.restore().context(side_buttons::Step::Restore)?;
                            }
                            anyhow::ensure!(
                                state.usb.contains(&pid) || state.radios.contains_key(&pid),
                                "Reconnect the mouse and select the profile again"
                            );
                            on_unit(arrival, || {
                                let plan = match job {
                                    Job::LiveButtons(request) => {
                                        let plan = request.plan.clone();
                                        side_keys =
                                            request.apply(&state.radios, &mut state.extra.local)?;
                                        plan
                                    }
                                    Job::ActivateButtons(request) => {
                                        let plan = request.plan().clone();
                                        if let Some(review) =
                                            request.apply(&state.radios, &mut state.extra.local)?
                                        {
                                            return Ok(Reply::LiveButtonUpload(Box::new(review)));
                                        }
                                        plan
                                    }
                                    _ => unreachable!(),
                                };
                                Ok(Reply::LiveButtons(Ok(plan)))
                            })
                        })()
                        .unwrap_or_else(|e| {
                            let step = e.downcast_ref::<side_buttons::Step>().copied();
                            let reason = device_error(e, &mut status);
                            Reply::LiveButtons(Err(LiveButtonFailure {
                                message: format!("Live mouse profile failed. {reason}"),
                                step,
                            }))
                        });
                        deliver(Some(id), result, status, None);
                    }
                    Ok(Request {
                        id,
                        job: Job::Sensitivity(request),
                        arrival,
                    }) => {
                        let pid = request.sensor.pid;
                        let mut status = None;
                        let connected = if request.sensor.model == WIRED {
                            state.link.as_ref().is_some_and(|l| l.pid == pid)
                        } else {
                            state.usb.contains(&pid) || state.radios.contains_key(&pid)
                        };
                        let result = if connected {
                            #[cfg(any(windows, target_os = "macos"))]
                            let power = || {
                                // drain updates the shared snapshot. Every worker
                                // still observes the transition on its next tick.
                                let p = desktop_power.drain();
                                (p.sleeping || p.shutting_down, p.generation)
                            };
                            #[cfg(not(any(windows, target_os = "macos")))]
                            let power = || last_desktop_power;
                            on_unit(arrival, || request.apply(&state.radios, power))
                                .map(|(change, held)| {
                                    clutch = held;
                                    change
                                })
                                .map_err(|e| device_error(e, &mut status))
                        } else {
                            Err("The target mouse disconnected.".into())
                        };
                        deliver(Some(id), Reply::Sensitivity(result), status, None);
                    }
                    Ok(Request {
                        id,
                        job: Job::DockLight(unit, edit),
                        ..
                    }) => {
                        let mut status = None;
                        let result = state
                            .dock_light(unit, edit, &blocked, || Link::connect(DOCK))
                            .map_err(|e| device_error(e, &mut status));
                        deliver(
                            Some(id),
                            Reply::DockLight(unit, edit.is_some(), result),
                            status,
                            None,
                        );
                    }
                    Ok(Request {
                        id,
                        job: Job::InspectDock(receiver),
                        arrival: Some(arrival),
                    }) => {
                        reviewed = None;
                        let mut status = None;
                        let result =
                            on_unit(Some(arrival), || crate::pairing::Review::open(receiver))
                                .map(|review| {
                                    let inventory = review.inventory;
                                    reviewed = Some((review, arrival));
                                    inventory
                                })
                                .map_err(|e| device_error(e, &mut status));
                        deliver(Some(id), Reply::Dock(result), status, None);
                    }
                    Ok(Request {
                        id,
                        job: Job::Unpair(receiver, pid),
                        arrival: Some(arrival),
                    }) => {
                        let mut status = None;
                        let result = reviewed
                            .take()
                            .filter(|(_, old)| *old == arrival)
                            .context("Check the receiver again.")
                            .and_then(|(review, _)| {
                                review.remove_after(receiver, pid, |slots| {
                                    state.release_receiver(
                                        arrival,
                                        slots,
                                        Some(pid),
                                        &input_modes,
                                        &blocked,
                                        &send,
                                    )
                                })
                            })
                            .map_err(|e| device_error(e, &mut status));
                        deliver(Some(id), Reply::Unpaired(result), status, None);
                    }
                    Ok(Request {
                        id,
                        job: Job::Pair(receiver, kind),
                        arrival: Some(arrival),
                    }) => {
                        match reviewed
                            .take()
                            .filter(|(_, old)| *old == arrival)
                            .context("Check the receiver again.")
                            .and_then(|(review, _)| {
                                on_unit(Some(arrival), || {
                                    crate::pairing::Pairing::start_for(review, receiver, kind)
                                })
                            }) {
                            Ok(session) => {
                                pairing = Some((id, session, arrival));
                                poll = Instant::now() + PAIR_POLL;
                            }
                            Err(e) => deliver(
                                Some(id),
                                Reply::Paired(Err(format!("{e:#}"))),
                                e.downcast_ref().copied(),
                                None,
                            ),
                        }
                    }
                    Ok(Request { id, job, arrival }) => {
                        if job.hybrid_write_pid().is_some_and(|pid| {
                            protected_hybrid(&state.arrivals, &state.radios, &input_modes)(pid)
                                .is_some()
                        }) {
                            rejected(
                                id,
                                aborted(
                                    job,
                                    "Advanced Shortcut Control restoration unconfirmed. Reconnect the device.".into(),
                                ),
                            );
                            continue;
                        }
                        if let Err(e) = job
                            .check_startup(
                                |pid| input_modes.active(pid),
                                |unit| input_modes.hybrid_protected(unit),
                                events.get(),
                            )
                            .and_then(|()| state.check_keymap(&job))
                            .and_then(|()| {
                                scenes::with_management(&blocked, || {
                                    state.before_lighting_change(&job)
                                })
                            })
                            .and_then(|()| state.extra.prepare(&job, &send))
                        {
                            rejected(id, aborted(job, format!("{e:#}")));
                            continue;
                        }
                        let changes_lighting = matches!(
                            job,
                            Job::Apply(Area::Lights | Area::All, ..)
                                | Job::Edit(_, _, Area::Lights, ..)
                        );
                        let explicit_write = matches!(
                            job,
                            Job::Assign(..)
                                | Job::RestoreKeys(..)
                                | Job::Activate(..)
                                | Job::Edit(..)
                                | Job::Apply(..)
                                | Job::StoreOnboard(_)
                                | Job::Upload(..)
                                | Job::Delete(..)
                        );
                        let inspecting = matches!(job, Job::Inspect(_));
                        let gaming_changed = matches!(&job, Job::Change(c)
                            if matches!(c.control, crate::catalog::Control::GameMode { .. } | crate::catalog::Control::BladeGame));
                        let (result, status, write) =
                            on_unit(arrival, || state.dispatch_editor(job, &send));
                        let finish = |id, reply| deliver(Some(id), reply, status, write);
                        if matches!(&result, Ok(Reply::Switched(Err(_)))) && state.link.is_some() {
                            // Physical selection may have succeeded while
                            // the complete snapshot failed. Read the active
                            // slot sooner; never resend the profile write.
                            state.failed_mouse_read = None;
                            tick = Instant::now();
                        }
                        if publish_hybrid_pending(&state.extra, &automatic_pending) {
                            wake.now();
                        }
                        if gaming_changed {
                            state
                                .extra
                                .tick_snap_tap(&state.arrivals, &state.radios, &send);
                            if !power_blocked {
                                sample_gaming(&state, &watched_gaming);
                            }
                        }
                        match result {
                            Ok(reply @ Reply::Controls(pid, _)) => {
                                // The OS enumerates panel modes independently of access
                                // to the keyboard's or monitor stand's USB controls.
                                if inspecting
                                    && crate::catalog::system::screen::supported(pid)
                                    && state.usb.contains(&pid)
                                {
                                    let status =
                                        state.extra.screens.entry(pid).or_default().inspect(pid);
                                    send(Reply::ScreenStatus(pid, status.map(Box::new)));
                                }
                                if matches!(&reply, Reply::Controls(_, Ok(_))) {
                                    // A verified change can also return a complete, fresh panel.
                                    state.extra.inspected(pid, inspecting, &send);
                                }
                                finish(id, reply)
                            }
                            Ok(reply @ Reply::SettingsRestored(unit, ..)) => {
                                send(state.extra.reply(unit.pid, String::new()));
                                finish(id, reply)
                            }
                            Ok(reply) => finish(id, reply),
                            Err(e) => {
                                if changes_lighting {
                                    send(Reply::LightingStopped(
                                        state.lighting.options(),
                                        format!("{e:#}"),
                                    ));
                                }
                                let message = format!("{e:#}");
                                finish(
                                    id,
                                    if explicit_write {
                                        Reply::WriteFailed(message)
                                    } else {
                                        Reply::Error(message)
                                    },
                                );
                            }
                        }
                    }
                    Err(RecvTimeoutError::Timeout) => {
                        if let Some((id, session, arrival)) = pairing.as_mut() {
                            let was_reviewing = session.found().is_some();
                            let mut status = None;
                            let result = match session.poll_before_bind(|slots| {
                                state.release_receiver(
                                    *arrival,
                                    slots,
                                    None,
                                    &input_modes,
                                    &blocked,
                                    &send,
                                )
                            }) {
                                Ok(None) => {
                                    if !was_reviewing && let Some(ids) = session.found() {
                                        send(Reply::Found(*id, ids.to_vec()));
                                    }
                                    poll = Instant::now() + PAIR_POLL;
                                    continue;
                                }
                                Ok(Some(pid)) => Ok(pid),
                                Err(e) => Err(device_error(e, &mut status)),
                            };
                            deliver(Some(*id), Reply::Paired(result), status, None);
                            pairing = None;
                            continue;
                        }
                        let now = Instant::now();
                        state.shows.tick(now, &state.usb, |e| send(Reply::Error(e)));
                        if state.emote.deadline().is_some_and(|due| now >= due)
                            && let Some(Err(e)) = state.managed_lighting(|s| s.emote.tick(now))
                        {
                            send(Reply::Emote(Err(format!(
                                "Microphone display stopped. {e:#}"
                            ))));
                        }
                        if now >= tick
                            && let Some(Err(e)) =
                                state.managed_lighting(|s| s.adaptive.tick(&mut s.panels))
                        {
                            send(Reply::Error(format!("{e:#}")));
                        }
                        let mut batch = crate::catalog::scenes::AmbientBatch::default();
                        if now >= colors || !state.panels.animated() {
                            let start = Instant::now();
                            let fast = state.panels.fast_matrix();
                            let result = state.managed_lighting(|s| {
                                s.panels.tick_in(&mut batch)?;
                                Ok::<Vec<_>, anyhow::Error>(s.panels.frame_timings().collect())
                            });
                            let interval = state.panels.frame_interval();
                            let quiet =
                                panel_quiet(interval, fast && matches!(result, Some(Ok(_))));
                            match result {
                                Some(Err(e)) => {
                                    state.games.interrupted(&state.live, &state.panels);
                                    send(Reply::Error(format!("{e:#}")));
                                }
                                Some(Ok(samples)) if !samples.is_empty() => {
                                    send(Reply::SceneTimings(samples));
                                }
                                _ => {}
                            }
                            colors_floor = next_frame(start, Instant::now(), interval, quiet);
                        }
                        if !state.retrying_mouse() && (now >= frame || !state.live.animated()) {
                            let start = Instant::now();
                            let interval = state.live.frame_interval();
                            let mut quiet = FRAME;
                            if let Some(result) = state.managed_lighting(|s| {
                                let Some(link) = s.link.as_mut() else {
                                    return Ok(FRAME);
                                };
                                s.live.tick_in(link, s.power.0, &s.lighting, &mut batch)
                            }) {
                                #[cfg(target_os = "linux")]
                                if let Some(e) = state.live.take_ambient_warning() {
                                    send(Reply::Error(format!("{e:#}")));
                                }
                                if result.is_err() {
                                    state.games.interrupted(&state.live, &state.panels);
                                }
                                match result {
                                    Ok(delay) => quiet = delay,
                                    // Live effects can detect a physical switch
                                    // before the next scheduled refresh.
                                    Err(_)
                                        if state.link.as_mut().is_some_and(|link| {
                                            link.slot()
                                                .is_ok_and(|s| state.observed_slot != Some(s))
                                        }) =>
                                    {
                                        tick = now;
                                    }
                                    Err(e) => send(Reply::Error(format!("{e:#}"))),
                                }
                            }
                            let quiet = if interval < FRAME {
                                quiet.min(interval * 4 / 5)
                            } else {
                                quiet
                            };
                            frame_floor = next_frame(start, Instant::now(), interval, quiet);
                        }
                        if Instant::now() < tick {
                            continue;
                        }
                        input_modes.tick();
                        #[cfg(windows)]
                        let deferred_work = deferred.is_some();
                        #[cfg(not(windows))]
                        let deferred_work = false;
                        if let Some(scan) = state.background_scan(
                            || deferred_work || waiting_for_worker(&mut queued, &request),
                            &send,
                        ) {
                            send(Reply::Products(scan.map_err(|e| e.to_string()), false));
                        }
                        input_modes.forget_replaced_hybrid(|pid| state.arrival(pid));
                        if queued.is_some() {
                            tick = Instant::now() + TICK;
                            continue;
                        }
                        state.tick_power(&send);
                        state.extra.tick(
                            &hybrid_automatic_scope(&state.arrivals, &state.radios, &input_modes),
                            &send,
                        );
                        state
                            .extra
                            .tick_snap_tap(&state.arrivals, &state.radios, &send);
                        if !power_blocked {
                            sample_gaming(&state, &watched_gaming);
                        }
                        if publish_hybrid_pending(&state.extra, &automatic_pending) {
                            wake.now();
                        }
                        if let Some(monitor) = &mut state.browser
                            && let Err(e) = monitor.tick()
                        {
                            let pid = monitor.pid();
                            if let Some(stopped) = state.browser.take() {
                                let _ = stopped.stop();
                            }
                            send(Reply::BrowserStopped(
                                pid,
                                format!("Browser detection stopped. Check the wheel mode. {e:#}"),
                            ));
                        }
                        if let Some(reply) = state.tick() {
                            send(reply)
                        }
                        if enabled.load(std::sync::atomic::Ordering::Relaxed) {
                            if let Some(l) = &mut state.link
                                && state.power.0.is_some()
                                && let Some(sample) = sensitivity::sample(l, state.observed_slot)
                            {
                                send(Reply::ObservedDpi(sample));
                            }
                            state.extra.sample_dpi(&send);
                        }
                        state.managed_lighting(|s| {
                            dedicated_lighting(
                                &mut s.lighting,
                                s.link.as_mut(),
                                &mut s.live,
                                &mut s.games,
                                None,
                                &send,
                            );
                        });
                        #[cfg(target_os = "linux")]
                        crate::activity::release_unused();
                        // Device I/O may have taken longer than a tick.
                        // Never launch another timer batch to catch up.
                        tick = Instant::now() + TICK;
                    }
                }
            }
        }));
        Self {
            tx,
            rx,
            chroma,
            last_id: 0,
            monitor_dpi,
            gaming_watch,
            hybrid_automatic,
            lighting_disabled,
            device_lighting,
            release_pending,
            handle: Some(handle),
        }
    }
}
fn reject_for_pairing(job: Job) -> Reply {
    aborted(
        job,
        "The receiver is pairing. Wait for it to finish and retry.".into(),
    )
}
// Always return the same completion kind as a dispatched job. Consumers
// waiting for a read/review must release their pending state on rejection.
fn aborted(job: Job, reason: String) -> Reply {
    match job {
        Job::WirelessPresence(unit) => Reply::WirelessPresence(unit, Err(reason)),
        Job::RestoreSettings(r) => Reply::SettingsRestored(r.unit, Err(reason), None),
        Job::GamePresets(_) => Reply::Error(reason),
        Job::Pod(..) => Reply::Pod(Err(reason)),
        #[cfg(target_os = "linux")]
        Job::SelectRaptor(_) => Reply::Raptor(Err(reason)),
        Job::Discover => Reply::Products(Err(reason), true),
        Job::Firmware(target) => Reply::Firmware(target, Err(reason)),
        Job::Sensitivity(_) => Reply::Sensitivity(Err(reason)),
        Job::LiveButtons(_) | Job::ActivateButtons(_) => Reply::LiveButtons(Err(reason.into())),
        Job::CalibrateKeys(r) => Reply::CalibrateKeys(r.pid, Err(reason)),
        Job::Actuation(r) => Reply::Actuation(r.pid, Err(reason)),
        Job::GlobalBrightness(_) => Reply::GlobalBrightness(crate::brightness::Report {
            errors: vec![reason],
            ..Default::default()
        }),
        Job::Backlight(r) => Reply::Backlight(r.pid, Err(reason)),
        Job::ReadSlots(pid) => Reply::Slots(pid, Err(reason)),
        Job::ReadMacroStorage(pid) => Reply::MacroStorage(pid, Err(reason)),
        Job::Switch(_) => Reply::Switched(Err(reason)),
        Job::Scene(..) | Job::StartupScene(..) | Job::StopScene(..) | Job::PlayHeadset { .. } => {
            Reply::Scene(Err(reason))
        }
        Job::ReviewHeadsetLighting(unit, _) => Reply::HeadsetLighting(unit.pid, Err(reason)),
        Job::TestHeadsetColors(review) => Reply::HeadsetTest(review.unit().pid, Err(reason)),
        #[cfg(windows)]
        Job::LightingOwner(pid, _) => Reply::LightingOwner(pid, Err(reason)),
        #[cfg(windows)]
        Job::InputSupport(pid) => Reply::InputSupport(pid, Err(reason)),
        Job::Panel(pid) => Reply::Panel(pid, Err(reason)),
        Job::LightingRule(r) => Reply::LightingRule(r.pid, Err(reason)),
        Job::InspectDock(..) => Reply::Dock(Err(reason)),
        Job::DockLight(unit, edit) => Reply::DockLight(unit, edit.is_some(), Err(reason)),
        Job::Pair(..) => Reply::Paired(Err(reason)),
        Job::Unpair(..) => Reply::Unpaired(Err(reason)),
        Job::Memory(req) => Reply::Memory(req.pid(), Err(reason)),
        Job::SelectMap(pid, ..) => Reply::Memory(pid, Err(reason)),
        Job::Boss(_) => Reply::Boss(Err(reason)),
        Job::Button(t, write, _) => Reply::Button(t, Err(reason), write.is_some(), None),
        Job::StoreButton(review) => Reply::ButtonStored(review.target(), Err(reason)),
        Job::Inspect(pid) => Reply::Controls(pid, Err(reason)),
        Job::Mic(_) => Reply::Mic(Err(reason)),
        Job::SpeakerPreset(a) => Reply::SpeakerPreset(a.target.pid, Err(reason)),
        Job::ReturnXbox(r) => Reply::XboxReturn(r.unit(), Err(reason)),
        Job::ControllerLed(r) => Reply::ControllerLed(r.unit(), r.writing(), Err(reason)),
        Job::CameraDefaults(unit) => Reply::CameraDefaults(unit, Err(reason)),
        Job::CameraView { action, .. } => Reply::CameraView(action.unit(), Err(reason)),
        Job::Speakers(a) => Reply::Speakers(a.is_some(), Err(reason)),
        Job::SampleRate(r, name) => Reply::SampleRate(r.pid, name, Err(reason)),
        Job::DefaultAudio(r) => Reply::DefaultAudio(r, Err(reason)),
        Job::MicSource(r) => Reply::MicSource(r.pid, Err(reason)),
        Job::SystemAudio(r) => Reply::SystemAudio(r.pid, r.flow, Err(reason)),
        Job::StopOled(_) => Reply::Error(reason),
        Job::Oled(r) => Reply::Oled(r.pid, r.edit.is_some(), Err(reason)),
        Job::Emote(_) => Reply::Emote(Err(reason)),
        Job::Switchblade(unit, _) => Reply::Switchblade(unit, Err(reason)),
        Job::ControllerPulse(request) => Reply::ControllerPulse(request.tag(), Err(reason)),
        Job::Freyja(_) => Reply::Freyja(Err(reason)),
        Job::Controller(pid, _) => Reply::Controller(pid, Err(reason)),
        Job::SampleSurface(r) => Reply::Surface(r.pid, Err(reason)),
        Job::Change(change) | Job::ManualRate(change, _) => {
            Reply::Controls(change.pid, Err(reason))
        }
        Job::PowerLight(r) => Reply::Controls(r.pid, Err(reason)),
        Job::Fans(r) => Reply::Controls(r.pid, Err(reason)),
        Job::PadShortcut { generation, .. } => Reply::PadShortcut(generation, Err(reason)),
        Job::Cooling(r) => Reply::Controls(r.pid, Err(reason)),
        Job::Screen(r) => Reply::ScreenStatus(r.before.pid, Err(reason)),
        Job::ReviewStaticColor(r) => Reply::StaticColorReview(r.pid, Err(reason)),
        Job::QuickLighting(plan) => Reply::QuickLighting(plan.pid, None, Err(reason)),
        _ => Reply::Error(reason),
    }
}

#[cfg(target_os = "linux")]
enum PowerCheck {
    Running,
    Exit,
}

#[cfg(target_os = "linux")]
impl Session {
    fn linux_power(
        &mut self,
        pairing: bool,
        check: PowerCheck,
        send: &impl Fn(Reply),
    ) -> Result<()> {
        let dock = self.arrival(DOCK);
        let dedicated = self.lighting.needs_sleep();
        let notify = |event| {
            if dedicated {
                dedicated_lighting(
                    &mut self.lighting,
                    self.link.as_mut(),
                    &mut self.live,
                    &mut self.games,
                    Some((event, dock)),
                    send,
                );
            }
        };
        match check {
            PowerCheck::Running => {
                if self
                    .adaptive
                    .power_event(&mut self.panels, pairing, dedicated, notify)?
                {
                    // A missed transition has no new evidence. Do not
                    // keep displaying a successful reading from last time.
                    send(Reply::DockSleep(None));
                }
                Ok(())
            }
            PowerCheck::Exit => self
                .adaptive
                .stop_on_exit(&mut self.panels, pairing, notify),
        }
    }
}

// A logind delay covers this call and the catalog rules. Report errors
// independently so one dimming failure cannot skip the other editor.
fn dedicated_lighting(
    lighting: &mut crate::lighting::Lighting,
    link: Option<&mut Link>,
    live: &mut crate::live_effects::LiveEffects,
    games: &mut game_lights::Games,
    event: Option<(PowerEvent, Option<crate::catalog::units::Unit>)>,
    send: &impl Fn(Reply),
) {
    let clears_receipt = matches!(
        event,
        Some((PowerEvent::Sleep | PowerEvent::Unavailable, _))
    );
    let Some(link) = link else {
        if clears_receipt {
            send(Reply::DockSleep(None));
        }
        return;
    };
    // A short suspend can fit inside the player's sensor cache.
    // Require a fresh receiver and bank check on the next frame.
    if event.is_some() {
        live.invalidate();
    }
    let before_dim = |l: &mut Link, target| {
        live.interrupt_ambient(None, Some(target));
        match live.stop_game(l, target) {
            Ok(()) => games.pause(target),
            Err(e) => {
                games.stop_target(target);
                return Err(e);
            }
        }
        Ok(())
    };
    let result = match event {
        Some((event, dock)) => {
            let result = lighting.power_event(link, event, before_dim);
            if clears_receipt {
                let sample = dock
                    .filter(|_| link.pid == DOCK)
                    .zip(lighting.before_sleep());
                send(Reply::DockSleep(sample));
            }
            result
        }
        None => lighting.tick(link, before_dim),
    };
    if let Err(e) = result {
        send(Reply::LightingStopped(lighting.options(), format!("{e:#}")));
    }
}

#[derive(Default)]
struct Session {
    map_lights: BTreeMap<u16, map_lights::Light>,
    held_map: Option<keymaps::Temporary>,
    #[cfg(windows)]
    owners: crate::catalog::dynamic_lighting::Owners,
    browser: Option<crate::wheel::Browser>,
    // The UI can revoke this permission mid-frame. The worker only
    // installs a fresh one after processing the queued enable message.
    lighting_revoked: Arc<AtomicBool>,
    lighting_disabled: bool,
    #[cfg(windows)]
    session_ended: bool,
    reset_lighting: std::collections::BTreeSet<(u16, crate::catalog::units::Unit)>,
    lighting: crate::lighting::Lighting,
    live: crate::live_effects::LiveEffects,
    panels: scenes::Bank,
    buttons: Vec<crate::studio::trigger::Monitor>,
    games: game_lights::Games,
    headset_lights: crate::catalog::nxp::GameLights,
    legacy_headsets: crate::catalog::kraken::GameLights,
    adaptive: scenes::adaptive::Rules,
    backlight: backlight::Memory,
    global: crate::brightness::Memory,
    last_scan: Option<Instant>,
    last_presence: Option<Instant>,
    mouse_wake: discovery::MouseWake,
    failed_mouse_read: Option<(discovery::MouseConnection, Instant)>,
    deferred_mouse: Option<u16>,
    bluetooth_power: crate::catalog::ble::BatteryPoll,
    bluetooth_unavailable: bool,
    units: Vec<crate::catalog::units::Unit>,
    arrivals: BTreeMap<u16, crate::catalog::units::Unit>,
    usb: Vec<u16>,
    #[cfg(target_os = "linux")]
    raptors: crate::catalog::display::Ports,
    radios: crate::pairing::radio::Routes,
    receiver_slots: BTreeMap<u16, crate::pairing::Inventory>,
    shared_dock: bool,
    shows: crate::catalog::oled::Shows,
    emote: crate::catalog::emote::Display,
    controller_pulse: crate::catalog::gamepad::pulse::Player,
    freyja: crate::catalog::freyja::Player,
    blade: Option<blade::Monitor>,
    xbox_return: Option<crate::catalog::gamepad::xbox::Watch>,
    extra: catalog_state::Devices,
    link: Option<Link>,
    // The dock's polling selector stays at zero across physical switches.
    // Track the active profile independently of the current polling rate.
    observed_slot: Option<u8>,
    local_profile: Option<LocalState>,
    // A bank number alone cannot authorize a new rule for a replacement.
    observed_key: Option<Slot>,
    policy: Option<RatePolicy>,
    last_power: Option<Instant>,
    power: (Option<u8>, crate::catalog::Charge),
    // Only an editor snapshot or a verified transition establishes ownership.
    // Background samples must never adopt a different slot or outside change.
    rate: Option<Polling>,
}
fn on_unit<T>(unit: Option<crate::catalog::units::Unit>, f: impl FnOnce() -> T) -> T {
    match unit {
        Some(unit) => crate::catalog::units::Scope::Device(unit).run(f),
        None => f(),
    }
}

impl Session {
    fn arrival(&self, pid: u16) -> Option<crate::catalog::units::Unit> {
        self.arrivals
            .get(self.radios.get(&pid).unwrap_or(&pid))
            .copied()
    }
    fn input_battery_arrival(&self, pid: u16) -> Option<crate::catalog::units::Unit> {
        let product = crate::catalog::PRODUCTS.get(&pid)?;
        if product.bluetooth_address() || !matches!(product.family, "Mouse" | "Keyboard" | "Keypad")
        {
            return None;
        }
        self.arrival(pid)
    }
    fn paired_battery_arrival(&self, pid: u16) -> Option<crate::catalog::units::Unit> {
        // A single slow battery exchange can exceed the headset's five-second
        // handback deadline. Defer this optional query, never a queued edit.
        if self.panels.has_headset() || self.radios.contains_key(&pid) {
            return None;
        }
        self.arrival(pid)
            .filter(|unit| unit.bluetooth && unit.pid == pid)
    }
    fn tick_controller_pulse(&mut self, pairing: bool) -> Option<Reply> {
        let tag = self.controller_pulse.tag()?;
        let unit = tag.unit();
        let current = !pairing
            && self.xbox_return.is_none()
            && self.usb.contains(&unit.pid)
            && !self.radios.contains_key(&unit.pid)
            && self.arrival(unit.pid) == Some(unit);
        let outcome = on_unit(Some(unit), || {
            self.controller_pulse
                .tick(self.extra.get(unit.pid), current)
        });
        outcome
            .transpose()
            .map(|result| Reply::ControllerPulse(tag, result.map_err(|e| format!("{e:#}"))))
    }
    fn on_arrival(&self, job: &Job, unit: crate::catalog::units::Unit) -> bool {
        let focused = match job {
            Job::Sensitivity(sensitivity::Request {
                sensor,
                trigger: sensitivity::Trigger::Focus(_, _, source),
                ..
            }) => Some((sensor.pid, source)),
            Job::LiveButtons(r) => r.focus.as_ref().map(|(_, _, source)| (r.plan.pid, source)),
            _ => None,
        };
        if let Some((pid, source)) = focused
            && (source.arrival != unit || !source.current(pid, &self.radios, &self.receiver_slots))
        {
            return false;
        }
        let mouse = match job {
            Job::Sensitivity(r) => Some((
                r.sensor.pid,
                matches!(r.trigger, sensitivity::Trigger::Wheel(..)),
            )),
            Job::Button(t, _, Some(_)) => Some((t.pid, true)),
            _ => None,
        };
        if let Some((pid, wheel)) = mouse
            && (unit.bluetooth
                || unit.pid != self.radios.get(&pid).copied().unwrap_or(pid)
                || (wheel
                    && sensitivity::shared_wheel_source(
                        pid,
                        unit.pid,
                        self.shared_dock,
                        &self.radios,
                        self.receiver_slots.get(&unit.pid),
                    )))
        {
            return false;
        }
        if let Job::Controller(pid, _) = job
            && (unit.bluetooth || unit.pid != *pid)
        {
            return false;
        }
        #[cfg(windows)]
        if let Job::LightingOwner(pid, _) = job
            && (unit.bluetooth
                || unit.pid != *pid
                || !self.usb.contains(pid)
                || self.radios.contains_key(pid))
        {
            return false;
        }
        if let Job::ActivateButtons(request) = job
            && (unit.bluetooth
                || unit != request.unit()
                || unit.pid != request.plan().pid
                || self.radios.contains_key(&unit.pid))
        {
            return false;
        }
        job.arrival_pid().and_then(|pid| self.arrival(pid)) == Some(unit)
    }
    fn preflight(
        &self,
        request: Request,
        power: (bool, u64),
        finish: &impl Fn(RequestId, Reply),
    ) -> Option<Request> {
        let reason = if !request.job.current_power(power) {
            if matches!(
                request.job,
                Job::ReviewHeadsetLighting(..)
                    | Job::TestHeadsetColors(..)
                    | Job::PlayHeadset { .. }
            ) {
                "Check headset lighting again."
            } else if matches!(request.job, Job::CameraView { .. }) {
                "Camera shortcut expired"
            } else if matches!(request.job, Job::PadShortcut { .. }) {
                "The cooling pad changed."
            } else if matches!(request.job, Job::Indicators(_)) {
                indicators::STOPPED
            } else {
                "The sensitivity gesture ended."
            }
        } else if !self.current_request(&request) {
            "The device reconnected. Read the settings again."
        } else if matches!(request.job, Job::ScanBluetooth) && self.panels.has_headset() {
            // A second copy of the same model moves both to numbered editors.
            // Keep the original owner until the sample or scene has handed back.
            "Stop Bluetooth headset lighting before scanning again."
        } else if (power.0 || self.adaptive.power_preparing())
            && self.interrupts_sleep(&request.job)
        {
            lighting_power::PAUSED
        } else {
            return Some(request);
        };
        finish(request.id, aborted(request.job, reason.into()));
        None
    }

    fn current_request(&self, request: &Request) -> bool {
        if let Job::RecheckBluetooth(unit) = request.job {
            // A request must never install its own scope via on_unit.
            return request.arrival.is_none() && discovery::paired_editor(unit);
        }
        if let Some(unit) = request.job.headset_unit() {
            return request.arrival == Some(unit) && self.paired_headset(unit);
        }
        if let Some(unit) = match &request.job {
            Job::ReturnXbox(action) => Some(action.unit()),
            Job::ControllerLed(action) => Some(action.unit()),
            Job::ControllerPulse(action) => Some(action.unit()),
            Job::CameraDefaults(u) => Some(*u),
            Job::CameraView { action, .. } => Some(action.unit()),
            _ => None,
        } {
            return request.arrival == Some(unit)
                && !unit.bluetooth
                && self.usb.contains(&unit.pid)
                && !self.radios.contains_key(&unit.pid)
                && self.arrival(unit.pid) == Some(unit);
        }
        if let Job::PadShortcut { action, .. } = request.job {
            return request.arrival == Some(action.pair().pad) && self.pad_attached(action.pair());
        }
        if let Job::Indicators(command) = request.job {
            return match command {
                indicators::Command::Start { device, .. } => {
                    request.arrival == Some(device) && self.blade_attached(device)
                }
                indicators::Command::Stop => true,
            };
        }
        // The user reviewed a pair. A refreshed editor cannot authorize
        // a new Blade or pad that arrived while the prompt was open.
        if let Job::Cooling(r) = &request.job
            && let Some((
                crate::catalog::system::cooling::session::Policy::HyperBoost { blade, pad },
                _,
            )) = &r.plan
        {
            return request.arrival == Some(*blade)
                && blade.pid == r.pid
                && pad.pid == crate::catalog::vent::PAD
                && [blade, pad].into_iter().all(|u| {
                    !u.bluetooth
                        && self.usb.contains(&u.pid)
                        && !self.radios.contains_key(&u.pid)
                        && self.arrival(u.pid) == Some(*u)
                });
        }
        if let Job::Change(c) = &request.job
            && c.control == crate::catalog::Control::SmartDimming
        {
            // Never fall through to the PID-only path for board aliases.
            return request.arrival.is_some()
                && request.arrival
                    == smart_dimming_arrival(c.pid, &self.usb, &self.radios, &self.arrivals)
                && self.catalog_lighting_scope(c.pid, request.arrival).is_ok();
        }
        if let Some(pid) = request.job.catalog_usb_target() {
            let Some(unit) = request.arrival else {
                return false;
            };
            let receiver = self.radios.get(&pid).copied();
            return !unit.bluetooth
                && unit.pid == receiver.unwrap_or(pid)
                && self.usb.contains(&unit.pid)
                && self.arrival(pid) == Some(unit)
                && receiver.is_none_or(|master| {
                    !self.usb.contains(&pid) && crate::pairing::carries(master, pid)
                })
                && match &request.job {
                    Job::Freyja(r) => {
                        receiver.is_none()
                            && r.matches_seat(unit)
                            && self.usb.iter().filter(|&&id| id == pid).count() == 1
                    }
                    Job::Backlight(_) => {
                        backlight::supported(pid)
                            && self.usb.iter().filter(|&&id| id == unit.pid).count() == 1
                    }
                    // Live calibration must open the mouse's notification
                    // collection on this exact arrival, not a guest PID.
                    Job::SampleSurface(_) => receiver.is_none(),
                    Job::ReviseRate(prior, _) => prior.rule.pid == pid,
                    Job::RestoreSettings(r) => {
                        unit.endpoint(pid) == r.unit
                            && r.rules.polling.is_none_or(|rule| rule.pid == pid)
                    }
                    _ => true,
                };
        }
        if let Job::LightingRule(rule) = &request.job {
            // Stop can restore hardware too. Reject stale and unscoped
            // requests before releasing any active player or overrides.
            if crate::catalog::nxp::known(rule.pid)
                && !self
                    .usb
                    .iter()
                    .copied()
                    .filter(|p| crate::catalog::nxp::known(*p))
                    .eq([rule.pid])
            {
                return false;
            }
            return request
                .arrival
                .is_some_and(|u| rule.current_scene(&self.panels, u))
                && self
                    .catalog_lighting_scope(rule.pid, request.arrival)
                    .is_ok();
        }
        if let Job::Firmware(target) = &request.job {
            let pid = target.transport();
            return request.arrival.is_some_and(|unit| {
                target.accepts_unit(unit)
                    && self.arrivals.get(&pid) == Some(&unit)
                    && self.usb.contains(&pid)
                    && !self.radios.contains_key(&pid)
            });
        }
        if let Job::InspectDock(pid) | Job::Pair(pid, _) | Job::Unpair(pid, _) = &request.job {
            return request.arrival == self.arrival(*pid)
                && request
                    .arrival
                    .is_some_and(|unit| unit.pid == *pid && !unit.bluetooth);
        }
        if let Job::DockLight(unit, _) = &request.job {
            return unit.pid == DOCK
                && !unit.bluetooth
                && request.arrival == Some(*unit)
                && self.arrival(DOCK) == Some(*unit);
        }
        if let Some(unit) = request.arrival {
            return self.on_arrival(&request.job, unit);
        }
        // A foreground link must never fall back to selecting by PID.
        match &request.job {
            Job::Actuation(r) if r.gate.is_some() => false,
            Job::LiveButtons(r) if r.focus.is_some() => false,
            // Passive reads may predate a known arrival. Never attach such a
            // request to a newly discovered device or start a calibration.
            Job::Controller(pid, action) => {
                matches!(action, crate::catalog::gamepad::calibration::Action::Test)
                    && self.arrival(*pid).is_none()
            }
            // Keyboard shortcuts, like linked and manual DPI changes, must
            // never adopt a different mouse that appeared after dispatch.
            Job::Sensitivity(_) | Job::Button(_, _, Some(_)) => false,
            Job::ActivateButtons(_) | Job::ReadSlots(_) | Job::ReadMacroStorage(_) => false,
            #[cfg(windows)]
            Job::LightingOwner(..) => false,
            #[cfg(windows)]
            Job::InputSupport(pid) => self.arrival(*pid).is_none(),
            Job::Fans(r) if r.start.is_some() => self.arrival(r.pid).is_none(),
            Job::SystemAudio(r) => self.arrival(r.pid).is_none(),
            Job::Emote(Some(_)) => self.arrival(crate::catalog::emote::PID).is_none(),
            Job::Scene(group, arrivals) | Job::StartupScene(group, arrivals, _) => {
                self.scene_arrivals_match(group, arrivals)
            }
            Job::GamePresets(presets) => presets
                .iter()
                .all(|(&(pid, _), &(unit, _))| self.arrival(pid) == Some(unit)),
            // Missing identity must not select a newly attached unit or
            // a different transport. Some direct endpoints (e.g. the
            // ASRock board alias) have no Razer USB arrival at either end.
            job => job.editor_pid().is_none_or(|pid| {
                self.usb.contains(&pid)
                    && !self.radios.contains_key(&pid)
                    && self.arrival(pid).is_none()
            }),
        }
    }
    fn dock_light(
        &self,
        unit: crate::catalog::units::Unit,
        edit: Option<(crate::device::DockLight, Light)>,
        blocked: &std::sync::atomic::AtomicBool,
        open: impl FnOnce() -> Result<Link>,
    ) -> Result<crate::device::DockLight> {
        let allowed = || {
            !self.lighting_disabled
                && !blocked.load(std::sync::atomic::Ordering::Acquire)
                && scenes::device_lighting_allowed(unit)
        };
        anyhow::ensure!(
            unit.pid == DOCK && !unit.bluetooth && self.arrival(DOCK) == Some(unit),
            "The device reconnected. Read the settings again."
        );
        anyhow::ensure!(
            allowed(),
            "Manage device lighting is off in Settings → Lighting."
        );
        #[cfg(windows)]
        self.require_app_lighting(DOCK)?;
        anyhow::ensure!(
            self.link.as_ref().is_none_or(|l| l.pid != DOCK),
            "Wake the paired Naga V3 Pro and select its dock connection to edit lighting."
        );
        on_unit(Some(unit), || {
            scenes::with_device_target(unit.pid, || open()?.standalone_dock_light(edit, allowed))
        })
    }
    fn forget_slot(&mut self) {
        // Do not restore the previous scene or rate into a different profile.
        self.failed_mouse_read = None;
        self.observed_slot = None;
        self.observed_key = None;
        self.local_profile = None;
        self.forget_effects();
    }

    fn forget_effects(&mut self) {
        self.games.forget_dedicated();
        self.rate = None;
        self.policy = None;
        self.lighting = Default::default();
        self.live = Default::default();
        crate::activity::stop();
    }

    fn remember_snapshot(&mut self, r: Route, s: &Snapshot) {
        self.failed_mouse_read = None;
        self.observed_slot = (s.slot != 0).then_some(s.slot);
        self.observed_key = s.active_key();
        self.rate = Polling::from_snapshot(r, s);
        self.power = (s.battery, s.charging);
        self.last_power = Some(Instant::now());
    }

    fn stop_browser(&mut self) -> Option<Reply> {
        let monitor = self.browser.take()?;
        let pid = monitor.pid();
        let message = match monitor.stop() {
            Ok(()) => "Browser detection stopped.".to_owned(),
            Err(e) => format!("Browser detection stopped. Check scroll settings. {e:#}"),
        };
        Some(Reply::BrowserStopped(pid, message))
    }
    fn inventory(&mut self) -> Result<Inventory> {
        // Only a verified entry from an explicit Bluetooth scan can create
        // this worker. It opens just that service on its own OS event loop.
        if self.last_presence.is_none()
            && let Some(unit) = crate::catalog::units::selected().filter(|u| u.bluetooth)
        {
            crate::catalog::ble::scan_for(Some(unit.pid))?;
        }
        self.current_inventory()
    }
    fn current_inventory(&mut self) -> Result<Inventory> {
        let scan = crate::catalog::units::discover().map(|found| self.scan_usb(found));
        if scan.is_err() {
            self.last_scan = None;
        }
        self.last_presence = Some(Instant::now());
        scan
    }

    // Check USB presence without reading settings or invalidating an in-flight
    // edit. Keep heavier plate and receiver discovery on its own schedule.
    fn background_scan(
        &mut self,
        waiting: impl FnMut() -> bool,
        send: &impl Fn(Reply),
    ) -> Option<Result<Inventory>> {
        self.check_presence(crate::catalog::units::discover, waiting, send)
    }

    fn check_presence(
        &mut self,
        discover: impl FnOnce() -> Result<crate::catalog::units::Discovery>,
        mut waiting: impl FnMut() -> bool,
        send: &impl Fn(Reply),
    ) -> Option<Result<Inventory>> {
        if self.last_presence?.elapsed() < PRESENCE_INTERVAL {
            return None;
        }
        let found = match discover() {
            Ok(usb) => usb,
            Err(e) => {
                self.last_scan = None;
                self.last_presence = Some(Instant::now());
                return Some(Err(e));
            }
        };
        // Process an actual removal or replacement before any queued edits.
        // Postpone optional retries when another worker request has arrived.
        let required = self.bluetooth_unavailable != found.bluetooth_unavailable
            || self.units != found.units
            || self.arrivals != found.arrivals
            || self.needs_scan(&found.usb);
        if !required && self.link.is_some() {
            self.check_sleeping_receiver(&mut waiting);
        }
        // A background hotplug scan can skip the active mouse while its
        // sensor is unavailable. Its first good tick recovers power but
        // cannot repopulate the receiver route or the side plate.
        let resumed = !required
            && self
                .link
                .as_ref()
                .is_some_and(|l| self.deferred_mouse == Some(l.pid))
            && self.failed_mouse_read.is_none()
            && self.power.0.is_some()
            && !waiting();
        let wake = !required
            && self.link.is_none()
            && !waiting()
            && self.mouse_wake.changed(
                &self.receiver_slots,
                |pid| {
                    crate::pairing::radio::discover_slots_at(&[pid], &self.arrivals)
                        .1
                        .remove(&pid)
                },
                |r| {
                    let Some(&unit) = self
                        .arrivals
                        .get(&r.pid)
                        .filter(|u| !u.bluetooth && u.pid == r.pid)
                    else {
                        return false;
                    };
                    on_unit(Some(unit), || {
                        let mut link = crate::pairing::radio::dedicated(r.id, &self.radios)?;
                        link.verify()?;
                        link.power()
                    })
                    .is_ok()
                },
            );
        let result = (required || resumed || wake)
            .then(|| Ok(self.scan_usb_while_idle(found, waiting, Some(send))));
        if resumed {
            // One extra scan at most. Even if this probe also fails,
            // leave the next attempt to normal inventory or manual refresh.
            self.deferred_mouse = None;
        }
        self.last_presence = Some(Instant::now());
        result
    }

    fn needs_scan(&self, usb: &[u16]) -> bool {
        #[cfg(target_os = "linux")]
        if self.raptors.lost_stand() {
            return true;
        }
        self.usb != usb
            || self
                .last_scan
                .is_none_or(|t| t.elapsed() >= INVENTORY_INTERVAL)
    }

    // The Linux Raptor editor multiplexes identical stands. Only the
    // selected physical port (or the sole stand) can own a receipt. Keep
    // requests and the published inventory on the very same attachment.
    #[cfg(target_os = "linux")]
    fn track_raptor(&mut self) {
        use crate::catalog::display::FAST;
        if !self.raptors.usb.is_empty() {
            self.arrivals.remove(&FAST);
            if let Some(unit) = self.raptors.selected_arrival() {
                self.arrivals.insert(FAST, unit);
            }
        }
    }
    fn scan_usb(&mut self, found: crate::catalog::units::Discovery) -> Inventory {
        self.scan_usb_while_idle(found, || false, None)
    }
    fn scan_usb_while_idle(
        &mut self,
        found: crate::catalog::units::Discovery,
        waiting: impl FnMut() -> bool,
        background: Option<&dyn Fn(Reply)>,
    ) -> Inventory {
        // A partial inventory will retire unnumbered connections. Give
        // only an existing player a chance to verify and release itself
        // before removing its route. Never publish it as a fresh arrival.
        let headset_warning = if found.bluetooth_unavailable {
            self.release_unverified_headset()
                .err()
                .map(|e| format!("{e:#}"))
        } else {
            None
        };
        let usb = found.usb;
        self.bluetooth_unavailable = found.bluetooth_unavailable;
        self.units = found.units;
        let previous = std::mem::replace(&mut self.arrivals, found.arrivals);
        self.live.invalidate();
        self.usb.clone_from(&usb);
        let (radios, receiver_slots) =
            crate::pairing::radio::discover_slots_at(&usb, &self.arrivals);
        let shared_dock = receiver_slots.get(&DOCK).map_or_else(
            || {
                // A failed read on the same dock does not release a radio slot.
                self.shared_dock
                    && usb.contains(&DOCK)
                    && previous.get(&DOCK) == self.arrivals.get(&DOCK)
            },
            |slots| slots.devices().count() > 1,
        );
        #[cfg(target_os = "linux")]
        let lost_stand = {
            let next = crate::catalog::display::Ports::scan(&usb);
            let lost = next.invalidate_missing(&self.raptors);
            self.raptors = next;
            self.track_raptor();
            lost
        };
        let changed = |pid: &u16| {
            #[cfg(target_os = "linux")]
            if *pid == crate::catalog::display::FAST && lost_stand {
                return true;
            }
            !crate::catalog::units::same_arrival(
                *pid,
                &previous,
                &self.radios,
                &self.arrivals,
                &radios,
            ) || self.shared_dock != shared_dock
                && (*pid == crate::model::DOCK || radios.get(pid) == Some(&crate::model::DOCK))
        };
        let mut devices = usb.clone();
        devices.extend(radios.keys().copied());
        let retained = devices
            .iter()
            .copied()
            .filter(|pid| !changed(pid))
            .collect::<Vec<_>>();
        self.legacy_headsets.retain(&retained);
        // Discard handles on removal. A new connection with the same PID
        // must not inherit a policy or authorization from the previous one.
        if self
            .link
            .as_ref()
            .is_some_and(|l| !retained.contains(&route(l.pid).pid))
        {
            self.link = None;
            self.power = (None, crate::catalog::Charge::Unavailable);
            self.last_power = None;
            self.forget_slot();
        }
        self.extra.forget_removed(&retained);
        // Do not restore a prior frame over another lighting controller.
        #[cfg(windows)]
        let light_ids = self.scan_lighting_owners(&usb, &retained);
        #[cfg(not(windows))]
        let light_ids = &retained;
        if previous
            .keys()
            .chain(self.arrivals.keys())
            .chain(self.radios.keys())
            .chain(radios.keys())
            .any(|&pid| scenes::frame_debug(pid))
        {
            for (target, token) in self.panels.tokens() {
                let Output::Product(model) = target else {
                    continue;
                };
                for pid in self
                    .radios
                    .keys()
                    .chain(radios.keys())
                    .chain(previous.keys())
                    .chain(self.arrivals.keys())
                    .copied()
                    .collect::<std::collections::BTreeSet<_>>()
                {
                    if !scenes::frame_debug(pid)
                        || crate::catalog::PRODUCTS
                            .get(&pid)
                            .is_none_or(|p| p.model != model)
                    {
                        continue;
                    }
                    let old_rx = self.radios.get(&pid).copied();
                    let new_rx = radios.get(&pid).copied();
                    let master = old_rx.unwrap_or(pid);
                    let status = old_rx
                        .and_then(|rx| receiver_slots.get(&rx))
                        .map(|s| s.status(pid));
                    if old_rx == new_rx
                        && previous.get(&master) == self.arrivals.get(&master)
                        && retained.contains(&pid)
                        && light_ids.contains(&pid)
                        && self.shared_dock == shared_dock
                    {
                        continue;
                    }
                    eprintln!(
                        "[FRAME {pid:04X}] inventory token={token} old_rx={old_rx:?} new_rx={new_rx:?} child={status:?} same_arrival={} retained={} lighting_allowed={} shared_dock_changed={} dedicated_link_missing={}",
                        previous.get(&master) == self.arrivals.get(&master),
                        retained.contains(&pid),
                        light_ids.contains(&pid),
                        self.shared_dock != shared_dock,
                        self.link.is_none()
                    );
                }
            }
        }
        self.retain_lighting(light_ids.as_slice());
        if self
            .browser
            .as_ref()
            .is_some_and(|b| !retained.contains(&b.pid()))
        {
            self.browser = None;
        }
        self.radios.clone_from(&radios);
        self.receiver_slots.clone_from(&receiver_slots);
        self.shared_dock = shared_dock;
        self.reconcile_device_lighting();
        let mut battery = std::collections::BTreeMap::new();
        let mut bluetooth = Vec::new();
        let mut receiver_quality = BTreeMap::new();
        for &pid in &devices {
            if receiver_slots.get(&pid).is_some_and(|s| s.asleep(pid)) {
                continue;
            }
            if !radios.contains_key(&pid)
                && let Some(q) = self.extra.receiver_quality(pid)
            {
                receiver_quality.insert(pid, q);
            }
            if crate::catalog::ble::BatteryPoll::supports(pid) {
                if let Some(unit) = self.paired_battery_arrival(pid) {
                    bluetooth.push(unit);
                }
                continue;
            }
            // Fresh USB reads must belong to this inventory, including
            // when a child borrows the receiver's physical connection.
            if let Ok(power) = on_unit(self.input_battery_arrival(pid), || {
                self.extra.battery(pid, &radios)
            }) {
                battery.insert(pid, power);
            }
        }
        let mut paired_routes = std::collections::BTreeSet::new();
        // A background scan runs immediately before the editor tick. Share
        // its retry delay only on the same open route, after updating the
        // USB arrival, receiver slots and child routing. Explicit scans
        // can always check again.
        let mut paused = None;
        for r in ROUTES.iter().filter(|r| devices.contains(&r.pid)) {
            let active = self.link.as_ref().is_some_and(|l| l.pid == r.id);
            if receiver_slots
                .get(&r.pid)
                .is_some_and(|s| s.asleep(r.paired().unwrap_or(r.pid)))
            {
                if active {
                    paused = Some(r.id);
                    if let Some(send) = background
                        && !self.retrying_mouse()
                    {
                        send(self.mouse_unavailable());
                    }
                }
                continue;
            }
            if active && background.is_some() && self.retrying_mouse() {
                paused = Some(r.id);
                continue;
            }
            let unit = self.arrival(r.pid);
            let mut temporary;
            let link = match &mut self.link {
                Some(l) if l.pid == r.id => l,
                _ => {
                    let Ok(l) = on_unit(unit, || crate::pairing::radio::dedicated(r.id, &radios))
                    else {
                        continue;
                    };
                    temporary = l;
                    &mut temporary
                }
            };
            // Also serve --status and the dashboard before the editor opens.
            let probe = link.verify().and_then(|()| {
                if r.paired().is_some() {
                    paired_routes.insert(r.id);
                }
                r.model.wireless.then(|| link.power()).transpose()
            });
            if let Ok(Some(power)) = probe {
                battery.insert(r.id, power);
                if active {
                    self.failed_mouse_read = None;
                }
            } else if probe.is_err()
                && active
                && let Some(send) = background
                && discovery::MouseConnection::current(self).is_some()
            {
                paused = Some(r.id);
                send(self.mouse_unavailable());
            }
        }
        let mut plates = std::collections::BTreeMap::new();
        for &pid in &devices {
            if receiver_slots.get(&pid).is_some_and(|s| s.asleep(pid)) {
                continue;
            }
            let unit = self.arrival(pid);
            let current = match pid {
                0x67 | 0x8f | 0x90 | 0xa7 | 0xa8 => on_unit(unit, || {
                    crate::pairing::radio::controls(pid, &radios)
                        .and_then(|mut l| crate::wheel::plate(&mut l))
                }),
                _ => {
                    let Some(r) = ROUTES.iter().find(|r| {
                        r.pid == pid
                            && paused != Some(r.id)
                            && !r.model.plates.is_empty()
                            && (r.paired().is_none() || paired_routes.contains(&r.id))
                    }) else {
                        continue;
                    };
                    match &mut self.link {
                        Some(l) if l.pid == r.id => crate::wheel::plate(l),
                        _ => on_unit(unit, || {
                            crate::pairing::radio::dedicated(r.id, &radios)
                                .and_then(|mut l| crate::wheel::plate(&mut l))
                        }),
                    }
                }
            };
            if let Ok(count) = current {
                plates.insert(pid, count);
            }
        }
        battery.extend(self.bluetooth_power.sample(&bluetooth, waiting));
        self.panels
            .dock_levels(&self.arrivals, &self.units, &radios, &battery);
        let inventory = Inventory {
            bluetooth_unavailable: self.bluetooth_unavailable,
            headset_warning,
            #[cfg(target_os = "linux")]
            raptors: self.raptors.clone(),
            #[cfg(windows)]
            owners: self.owners.clone(),
            plates,
            units: self.units.clone(),
            arrivals: self.arrivals.clone(),
            usb,
            radios,
            shared_dock,
            receiver_slots,
            battery,
            receiver_quality,
            paired_routes,
            deferred_mouse: paused,
        };
        self.deferred_mouse = paused;
        self.retire_missing_dock_mouse(&inventory);
        let now = Instant::now();
        self.mouse_wake.observe(&inventory, now);
        self.last_scan = Some(now);
        inventory
    }
    fn retire_missing_dock_mouse(&mut self, scan: &Inventory) {
        // A new mouse can replace a Naga while the physical dock stays on
        // USB. Discard the old session without restoring its settings into
        // the replacement or disturbing any unrelated mouse connection.
        if self.link.as_ref().is_some_and(|l| l.pid == DOCK) && scan.standalone_dock() {
            self.link = None;
            self.power = (None, crate::catalog::Charge::Unavailable);
            self.last_power = None;
            self.forget_slot();
        }
    }
    fn restore_live_lighting(&mut self) -> Result<()> {
        let mut error = None;
        self.live.interrupt_ambient(None, None);
        if let Some(l) = &mut self.link {
            for target in [Target::Mouse, Target::Dock] {
                // Exit can arrive after a shutdown signal. Returning a
                // player or a raw baseline would turn this zone back on.
                if self.lighting.sleeping(target) {
                    continue;
                }
                if let Err(e) = self.lighting.stop(l, target) {
                    error = Some(e);
                }
                if let Err(e) = self.live.stop(l, target) {
                    self.games.stop_target(target);
                    error = Some(e);
                }
            }
        }
        error.map_or(Ok(()), Err)
    }
    fn restore(&mut self) -> Result<()> {
        if let Some(Err(error)) = self.managed_lighting(Self::restore_live_lighting) {
            eprintln!("{error:#}");
        }
        // The polling policy is independent of lighting ownership.
        self.restore_rate()
    }
    fn restore_rate(&mut self) -> Result<()> {
        if let (Some(l), Some(p), Some(last)) =
            (&mut self.link, self.policy.take(), self.rate.take())
            && last.hz != p.profile.hz
        {
            l.verify()?;
            anyhow::ensure!(
                self.observed_slot == Some(l.slot()?),
                "Onboard profile changed. Skipped the previous polling rate."
            );
            p.set(l, last, p.profile.hz)
                .context("Automatic polling stopped. Could not restore the previous rate. Check the original profile")?;
        }
        Ok(())
    }
    fn stop_rate(&mut self, reason: &str) -> Reply {
        self.policy = None;
        self.rate = None;
        Reply::RateStopped(format!(
            "{reason} Automatic polling is off. Refresh the mouse and check the original profile's rate."
        ))
    }
    #[cfg(test)]
    fn dispatch(&mut self, job: Job) -> Result<Reply> {
        self.dispatch_report(job).0
    }
    fn dispatch_report(&mut self, job: Job) -> Dispatch {
        let mut status = None;
        let mut write = None;
        let result = if job.dedicated_save() {
            use crate::link::EditWrite;
            let requested_hz = match &job {
                Job::Edit(_, _, Area::Sensor, p, Fields { rate: true, .. })
                | Job::Apply(Area::Sensor | Area::All, p, _) => {
                    self.link.as_ref().map(|l| p.rates(l.pid)[0])
                }
                _ => None,
            };
            let (result, transfer) =
                crate::link::observe_edit(|| self.dispatch_inner(job, &mut status, &mut write));
            if matches!(
                result,
                Err(_) | Ok(Reply::Switched(Err(_)) | Reply::RateStopped(_))
            ) {
                write = match transfer {
                    EditWrite::NotSent => Some(WriteEvidence::NotSent),
                    EditWrite::Attempted => None,
                    EditWrite::Acknowledged => Some(WriteEvidence::Sent),
                };
                if transfer == EditWrite::Acknowledged
                    && let Err(error) = &result
                    && let Some(mismatch) = error.downcast_ref::<crate::device::feedback::Mismatch>()
                    // A receiver restart can pass through an intermediate rate.
                    && !matches!(mismatch.difference, crate::device::Difference::Polling { requested, .. } if Some(requested) != requested_hz)
                {
                    write = Some(WriteEvidence::Dedicated(mismatch.difference));
                }
            } else {
                write = None;
            }
            result
        } else {
            self.dispatch_inner(job, &mut status, &mut write)
        };
        if status.is_none()
            && let Err(e) = &result
        {
            status = e.downcast_ref().copied();
        }
        (result, status, write)
    }
    fn dispatch_inner(
        &mut self,
        job: Job,
        status: &mut Option<DeviceStatus>,
        write: &mut Option<WriteEvidence>,
    ) -> Result<Reply> {
        match job {
            Job::CalibrateKeys(r) => {
                let pid = r.pid;
                let result = if self.usb.contains(&pid) {
                    r.run(self.extra.get(pid))
                        .map_err(|e| device_error(e, status))
                } else {
                    Err("Keyboard disconnected.".into())
                };
                return Ok(Reply::CalibrateKeys(pid, result));
            }
            Job::Actuation(r) => {
                let pid = r.pid;
                let result = if self.usb.contains(&pid) || self.radios.contains_key(&pid) {
                    let unit = self.arrival(pid);
                    // New native automation always needs the same verified
                    // physical arrival used by the UI request.
                    self.extra
                        .actuation(r, unit, &self.radios)
                        .map_err(|e| device_error(e, status))
                } else {
                    Err("Keyboard disconnected.".into())
                };
                return Ok(Reply::Actuation(pid, result));
            }
            Job::LightingRule(r) => {
                let pid = r.pid;
                let enabled = r.target.is_some();
                let result =
                    if enabled && !self.usb.contains(&pid) && !self.radios.contains_key(&pid) {
                        Err("Reconnect the lighting device.".to_owned())
                    } else {
                        self.lighting_request(|s| {
                            if scenes::adaptive::headset_effect(pid) {
                                scenes::adaptive::Rules::prepare_headset(pid, s.extra.get(pid));
                            }
                            s.adaptive.change(r, &mut s.panels, &s.radios)
                        })
                        .map(|()| enabled)
                        .map_err(|e| device_error(e, status))
                    };
                return Ok(Reply::LightingRule(pid, result));
            }
            Job::GlobalBrightness(r) => {
                let report = self
                    .managed_lighting(|s| s.global_brightness(r))
                    .unwrap_or_else(|| crate::brightness::Report {
                        errors: vec![scenes::MANAGEMENT_DISABLED.into()],
                        ..Default::default()
                    });
                return Ok(Reply::GlobalBrightness(report));
            }
            Job::Backlight(r) => {
                let result = if !backlight::supported(r.pid)
                    || (!self.usb.contains(&r.pid) && !self.radios.contains_key(&r.pid))
                {
                    Err("Keyboard disconnected.".into())
                } else if self.panels.tokens().any(|(output, _)| {
                    output == Output::Product(crate::catalog::PRODUCTS[&r.pid].model)
                }) {
                    Err(
                        "Stop the active lighting scene before adjusting the keyboard backlight."
                            .into(),
                    )
                } else {
                    self.extra
                        .backlight(
                            r,
                            &mut self.backlight,
                            &self.radios,
                            crate::catalog::system::banks::Supply::sample,
                        )
                        .map_err(|e| device_error(e, status))
                };
                return Ok(Reply::Backlight(r.pid, result));
            }
            #[cfg(windows)]
            Job::LightingOwner(pid, expected) => {
                let result = self.lighting_request(|s| s.switch_lighting_owner(pid, expected));
                return Ok(Reply::LightingOwner(
                    pid,
                    result.map_err(|e| format!("{e:#}")),
                ));
            }
            Job::Panel(pid) => {
                return Ok(Reply::Panel(
                    pid,
                    self.panels
                        .probe(pid, &self.radios)
                        .map_err(|e| device_error(e, status)),
                ));
            }
            Job::Scene(request, arrivals) => {
                return Ok(Reply::Scene(
                    self.lighting_request(|s| s.play_group(request, &arrivals))
                        .map_err(|e| format!("{e:#}")),
                ));
            }
            Job::ReviewHeadsetLighting(unit, generation) => {
                let result = self.lighting_request(|s| {
                    s.check_headset(unit)?;
                    headset_lighting::review(s.extra.get(unit.pid), unit, generation)
                });
                return Ok(Reply::HeadsetLighting(
                    unit.pid,
                    result.map_err(|e| format!("{e:#}")),
                ));
            }
            Job::TestHeadsetColors(review) => {
                let unit = review.unit();
                let result = self.lighting_request(|s| {
                    s.check_headset(unit)?;
                    s.panels.test_headset_colors(s.extra.get(unit.pid), review)
                });
                return Ok(Reply::HeadsetTest(
                    unit.pid,
                    result.map_err(|e| format!("{e:#}")),
                ));
            }
            Job::PlayHeadset {
                sample,
                token,
                timeline,
            } => {
                let result = self.lighting_request(|s| {
                    let unit = sample.unit();
                    s.check_headset(unit)?;
                    s.panels
                        .start_headset(s.extra.get(unit.pid), sample, token, *timeline)
                });
                return Ok(Reply::Scene(result.map_err(|e| format!("{e:#}"))));
            }
            Job::StartupScene(request, arrivals, slot) => {
                return Ok(Reply::Scene(
                    self.lighting_request(|s| s.play_startup(request, &arrivals, slot))
                        .map_err(|e| format!("{e:#}")),
                ));
            }
            Job::StopScene(token, only) => {
                return Ok(Reply::Scene(
                    self.lighting_request(|s| s.stop_group(token, only))
                        .map_err(|e| format!("{e:#}")),
                ));
            }
            Job::ReadSlots(pid) => {
                return Ok(Reply::Slots(
                    pid,
                    self.read_slots(pid).map_err(|e| device_error(e, status)),
                ));
            }
            Job::ReadMacroStorage(pid) => {
                return Ok(Reply::MacroStorage(
                    pid,
                    self.read_macro_storage(pid)
                        .map(Box::new)
                        .map_err(|e| device_error(e, status)),
                ));
            }
            Job::Switch(ticket) => {
                return Ok(Reply::Switched(
                    self.switch_profile(ticket)
                        .map_err(|e| device_error(e, status)),
                ));
            }
            Job::Wheel(pid, edit) => {
                let write = edit.is_some();
                let result = crate::wheel::execute(pid, edit, &mut self.browser, &self.radios)
                    .map_err(|e| device_error(e, status));
                return Ok(Reply::Wheel(
                    pid,
                    result,
                    write,
                    self.browser.as_ref().map(crate::wheel::Browser::pid),
                ));
            }
            Job::ReviseRate(expected, rule) => {
                let result = foreground::polling_active()
                    .context("Full-screen detection unavailable")
                    .and_then(|(full, _)| self.extra.revise_rate(expected, rule, full));
                return Ok(self.extra.reply(
                    rule.pid,
                    match result {
                        Ok(()) => String::new(),
                        Err(e) => format!(
                            "Could not update Smart Polling. {}",
                            device_error(e, status)
                        ),
                    },
                ));
            }
            Job::Polling(rule, slot) => {
                let result = foreground::polling_active()
                    .context("Full-screen detection unavailable")
                    .and_then(|_| self.extra.start(rule, slot.as_ref()));
                return Ok(self.extra.reply(
                    rule.pid,
                    match result {
                        Ok(()) => String::new(),
                        Err(e) => {
                            format!("Could not start Smart Polling. {}", device_error(e, status))
                        }
                    },
                ));
            }
            Job::StopRate(pid, slot) => {
                let result = self.extra.stop(pid, slot);
                return Ok(self.extra.reply(
                    pid,
                    match result {
                        Ok(()) => String::new(),
                        Err(e) => format!(
                            "Smart Polling stopped. Check the desktop rate. {}",
                            device_error(e, status)
                        ),
                    },
                ));
            }
            Job::Pod(action, deadline) => {
                let session = self.extra.get(crate::catalog::onboard::pod::PID);
                return Ok(Reply::Pod(
                    action
                        .execute(session, deadline)
                        .map(|()| action.sent())
                        .map_err(|e| device_error(e, status)),
                ));
            }
            Job::ScanBluetooth => {
                crate::catalog::ble::scan_for(None)?;
                return Ok(Reply::Products(
                    self.inventory().map_err(|e| e.to_string()),
                    true,
                ));
            }
            Job::RecheckBluetooth(unit) => {
                discovery::recheck_bluetooth(
                    unit,
                    crate::catalog::ble::connected,
                    crate::catalog::ble::scan_for,
                )?;
                return Ok(Reply::Products(
                    self.current_inventory().map_err(|e| e.to_string()),
                    true,
                ));
            }
            Job::Firmware(target) => {
                return Ok(Reply::Firmware(
                    target,
                    target
                        .read(&self.usb, &self.radios)
                        .map_err(|e| format!("{e:#}")),
                ));
            }
            Job::Discover => {
                #[cfg(windows)]
                if discovery::refresh_usb(
                    crate::catalog::units::selected(),
                    self.last_presence.is_none(),
                ) {
                    crate::catalog::units::refresh_usb();
                }
                let result = self.inventory().map_err(|e| e.to_string());
                return Ok(Reply::Products(result, true));
            }
            Job::SelectMap(pid, slot, action, trigger) => {
                return self.select_map(pid, slot, action, trigger);
            }
            Job::Memory(request) => {
                use crate::catalog::onboard::Response;
                let pid = request.pid();
                let result = self.extra.get(pid).memory_with_lighting(
                    &self.radios,
                    request,
                    Some(&self.lighting_revoked),
                );
                if matches!(&result, Ok(Response::Switched(_)))
                    || matches!(&result, Ok(Response::Stored(inv, _, slot, _)) if *slot == inv.active)
                {
                    self.extra.local.remove(&pid);
                }
                return Ok(Reply::Memory(
                    pid,
                    result.map_err(|e| device_error(e, status)),
                ));
            }
            Job::ControllerLed(action) => {
                let unit = action.unit();
                let writing = action.writing();
                let result = action
                    .run(self.extra.get(unit.pid))
                    .map_err(|e| device_error(e, status));
                return Ok(Reply::ControllerLed(unit, writing, result));
            }
            Job::ReturnXbox(action) => {
                let unit = action.unit();
                let result = if self.xbox_return.is_some() {
                    Err(
                        "Another device operation is in progress. Try again after it finishes."
                            .into(),
                    )
                } else {
                    action
                        .run(self.extra.get(unit.pid))
                        .map(|watch| {
                            self.xbox_return = Some(watch);
                            crate::catalog::gamepad::xbox::Status::Checking
                        })
                        .map_err(|e| device_error(e, status))
                };
                return Ok(Reply::XboxReturn(unit, result));
            }
            Job::CameraDefaults(unit) => {
                let result = crate::catalog::camera::defaults::read(self.extra.get(unit.pid), unit)
                    .map_err(|e| device_error(e, status));
                return Ok(Reply::CameraDefaults(unit, result));
            }
            Job::CameraView { action, .. } => {
                let unit = action.unit();
                let result = if self.usb.contains(&unit.pid) && self.arrival(unit.pid) == Some(unit)
                {
                    action
                        .run(self.extra.get(unit.pid))
                        .map_err(|e| device_error(e, status))
                } else {
                    Err("Camera disconnected".into())
                };
                return Ok(Reply::CameraView(unit, result));
            }
            Job::SpeakerPreset(action) => {
                let pid = action.target.pid;
                let result = if self.usb.contains(&pid) {
                    action.run().map_err(|e| device_error(e, status))
                } else {
                    Err("Speaker disconnected.".into())
                };
                let result = action.finish(self.extra.get(pid), result);
                return Ok(Reply::SpeakerPreset(pid, result));
            }
            Job::Speakers(action) => {
                return Ok(Reply::Speakers(
                    action.is_some(),
                    crate::catalog::levels::outputs::run(action).map_err(|e| format!("{e:#}")),
                ));
            }
            Job::Mic(action) => return Ok(Reply::Mic(action.run().map_err(|e| format!("{e:#}")))),
            Job::SampleRate(r, profile) => {
                return Ok(Reply::SampleRate(
                    r.pid,
                    profile,
                    r.run().map_err(|e| format!("{e:#}")),
                ));
            }
            Job::DefaultAudio(r) => {
                let result = r.run().map_err(|e| format!("{e:#}"));
                return Ok(Reply::DefaultAudio(r, result));
            }
            Job::MicSource(r) => {
                return Ok(Reply::MicSource(
                    r.pid,
                    r.run(self.extra.get(r.pid))
                        .map_err(|e| device_error(e, status)),
                ));
            }
            Job::SystemAudio(r) => {
                return Ok(Reply::SystemAudio(
                    r.pid,
                    r.flow,
                    r.run().map_err(|e| format!("{e:#}")),
                ));
            }
            #[cfg(target_os = "linux")]
            Job::SelectRaptor(target) => {
                let pid = crate::catalog::display::FAST;
                if !self.raptors.usb.contains(&target) {
                    return Ok(Reply::Raptor(Err(
                        "The selected Raptor stand disconnected. Refresh devices.".into(),
                    )));
                }
                if self
                    .panels
                    .tokens()
                    .any(|(output, _)| output == Output::Product(pid))
                    || self.adaptive.status().contains_key(&pid)
                    || self.adaptive.recovering(pid)
                    || self
                        .extra
                        .screens
                        .get(&pid)
                        .is_some_and(|s| s.running().is_some())
                {
                    return Ok(Reply::Raptor(Err("Stop active Raptor lighting or refresh rate rules before switching monitors.".into())));
                }
                if let Err(e) = target.activate() {
                    return Ok(Reply::Raptor(Err(e.to_string())));
                }
                self.track_raptor();
                self.reconcile_device_lighting();
                self.global.forget(pid);
                self.extra.screens.remove(&pid);
                *self.extra.get(pid) = Default::default();
                return Ok(Reply::Raptor(Ok(target)));
            }
            #[cfg(windows)]
            Job::InputSupport(pid) => {
                return Ok(Reply::InputSupport(
                    pid,
                    Ok(crate::catalog::onboard::local::windows_support(pid)),
                ));
            }
            Job::Inspect(pid) => {
                return Ok(Reply::Controls(
                    pid,
                    self.inspect_controls(pid, status)
                        .map_err(|e| device_error(e, status)),
                ));
            }
            Job::Boss(plan) => {
                return Ok(Reply::Boss(
                    self.extra
                        .get(crate::product::boss::MODEL)
                        .boss(plan)
                        .map_err(|e| device_error(e, status)),
                ));
            }
            Job::Button(target, mut edit, wheel) => {
                // A wheel receipt can only verify a live F-key. Never
                // prepare or upload a macro on its behalf.
                if wheel.is_none()
                    && let Some(change) = &mut edit
                {
                    match self.extra.get(target.pid).prepare_button(target, change) {
                        Ok(true) => {
                            return Ok(Reply::CatalogUpload(
                                target,
                                Box::new(edit.expect("prepared button")),
                            ));
                        }
                        Ok(false) => {}
                        Err(e) => {
                            return Ok(Reply::Button(
                                target,
                                Err(device_error(e, status)),
                                true,
                                None,
                            ));
                        }
                    }
                }
                let write = edit.is_some();
                let saved = edit
                    .as_ref()
                    .filter(|e| !e.binding.kind.is_macro() && !e.touches_turn())
                    .map(|e| (e.profile.clone(), e.binding.clone()));
                let result = match edit {
                    Some(edit) if let Some(mut local) = self.extra.local.remove(&target.pid) => {
                        let result =
                            local.edit(self.extra.get(target.pid), target, edit, wheel.as_ref());
                        self.extra.local.insert(target.pid, local);
                        result
                    }
                    edit => self
                        .extra
                        .get(target.pid)
                        .checked_button(target, edit, wheel.as_ref()),
                };
                // Only an explicit live save can offer this follow-up. Missing
                // or uncertain stored state never turns into a write.
                let review = saved.and_then(|(profile, binding)| {
                    let report = *result.as_ref().ok()?;
                    self.extra
                        .get(target.pid)
                        .review_button_slot(target, report, profile, binding)
                        .ok()
                        .map(Box::new)
                });
                return Ok(Reply::Button(
                    target,
                    result.map_err(|e| device_error(e, status)),
                    write,
                    review,
                ));
            }
            Job::StoreButton(review) => {
                let target = review.target();
                let result = self.extra.get(target.pid).store_button(*review);
                if result.is_ok()
                    && let Some(local) = self.extra.local.get_mut(&target.pid)
                {
                    local.stored_button(target);
                }
                return Ok(Reply::ButtonStored(
                    target,
                    result.map_err(|e| device_error(e, status)),
                ));
            }
            Job::Screen(r) => {
                let pid = r.before.pid;
                let status = if self.usb.contains(&pid) {
                    self.extra.screens.entry(pid).or_default().apply(*r)
                } else {
                    Err("The display is disconnected.".into())
                };
                return Ok(Reply::ScreenStatus(pid, status.map(Box::new)));
            }
            Job::Fans(r) => {
                let pid = r.pid;
                let edit = self.extra.fan_edit(*r);
                // A failed confirmation can consume the authorization. Take
                // a fresh reading on the same arrival, never resend the edit.
                if let Err(e) = edit {
                    let message = format!("Check the fan controller. {}", device_error(e, status));
                    if pid == crate::catalog::vent::PAD
                        && let Ok(rows) = self.read_base_controls(pid)
                    {
                        return Ok(Reply::RefreshedAfterError(pid, rows, message));
                    }
                    return Ok(Reply::Controls(pid, Err(message)));
                }
                let result = self
                    .read_base_controls(pid)
                    .map_err(|e| format!("Check the fan controller. {}", device_error(e, status)));
                return Ok(Reply::Controls(pid, result));
            }
            Job::Cooling(r) => {
                let pid = r.pid;
                let mut attempted = false;
                let edit = self.extra.cooling_edit(*r, &mut attempted);
                if edit.is_err() && !attempted {
                    *write = Some(WriteEvidence::NotSent);
                }
                let result = edit
                    .and_then(|()| self.read_base_controls(pid))
                    .map_err(|e| {
                        format!(
                            "Check the current performance settings. {}",
                            device_error(e, status)
                        )
                    });
                return Ok(Reply::Controls(pid, result));
            }
            Job::PowerLight(r) => {
                let pid = r.pid;
                // Stopping is always possible. Only restore the temporary
                // brightness while this worker still owns lighting.
                let result = if r.action == crate::catalog::system::follow::Action::Stop
                    && crate::catalog::system::dual_power(pid)
                {
                    self.managed_lighting(|s| s.extra.stop_power(pid))
                        .unwrap_or(Ok(()))
                } else {
                    self.extra.power_edit(*r)
                }
                .and_then(|()| self.read_base_controls(pid))
                .map_err(|e| format!("Read system lighting again. {}", device_error(e, status)));
                return Ok(Reply::Controls(pid, result));
            }
            Job::WirelessPresence(unit) => {
                let result = if self.arrivals.get(&unit.pid) == Some(&unit) {
                    crate::catalog::units::Scope::Device(unit)
                        .run(|| {
                            if crate::catalog::audio_presence::supported(unit.pid) {
                                crate::catalog::audio_presence::online(unit.pid)
                            } else {
                                crate::catalog::restore::wireless::online(unit.pid)
                            }
                        })
                        .map_err(|e| format!("{e:#}"))
                } else {
                    Err("Device connection changed".into())
                };
                return Ok(Reply::WirelessPresence(unit, result));
            }
            Job::RestoreSettings(mut request) => {
                let unit = request.unit;
                let paused = self.pause_reconnect_lighting(&mut request);
                self.freyja.release_grant(unit.pid);
                let mut activated = None;
                let pid = unit.pid;
                let receiver = self.radios.get(&pid).copied().unwrap_or(pid);
                let result = if let Some(&master) = self.arrivals.get(&receiver) {
                    let lighting = !self.lighting_disabled
                        && !self.reset_lighting.contains(&(pid, master))
                        && scenes::device_lighting_allowed(master)
                        && !self.lighting_revoked.load(Ordering::Acquire)
                        && !self.adaptive.recovering(pid)
                        && !self.games.owns_pid(pid)
                        && !crate::catalog::PRODUCTS.get(&pid).is_some_and(|p| {
                            let output = crate::studio::Output::model(p.model);
                            self.scene_tokens().contains_key(&output)
                        })
                        && !self.extra.power_status().contains_key(&pid);
                    #[cfg(windows)]
                    let lighting = lighting && self.require_app_lighting(pid).is_ok();
                    let dim =
                        request
                            .rules
                            .lighting
                            .clone()
                            .filter(|_| lighting)
                            .map(|mut settings| {
                                if !scenes::adaptive::wireless(pid, &self.radios) {
                                    settings.options.moving = None;
                                }
                                settings
                            });
                    #[cfg(any(target_os = "windows", target_os = "macos"))]
                    let dim = dim.map(|mut settings| {
                        if !self.adaptive.desktop_power_available(pid) {
                            settings.options.sleep = false;
                        }
                        settings
                    });
                    let active = self.adaptive.status();
                    // Unsupported options cannot authorize stopping some
                    // other active policy. Only resume a usable selection.
                    let dim = dim.filter(|settings| {
                        settings.options.enabled() && active.get(&pid) != Some(settings)
                    });
                    let lighting =
                        (lighting && !active.contains_key(&pid)).then_some(&self.lighting_revoked);
                    self.extra
                        .restore_settings(*request, master, &self.radios, lighting, &mut activated)
                        .and_then(|count| {
                            if let Some(settings) = dim
                                && scenes::device_lighting_allowed(master)
                            {
                                crate::catalog::units::Scope::Device(master).run(|| {
                                    self.lighting_request(|state| {
                                        // Rule::start binds the full slot and mode on the
                                        // scoped lighting link. The profile editor accepts
                                        // a narrower set of mode replies than lighting.
                                        state.adaptive.change(
                                            scenes::adaptive::Request {
                                                pid,
                                                scene: None,
                                                target: Some(settings),
                                            },
                                            &mut state.panels,
                                            &state.radios,
                                        )
                                    })
                                })?;
                            }
                            Ok(count)
                        })
                        .map_err(|e| format!("{e:#}"))
                } else {
                    Err("Device connection changed".into())
                };
                let result = match result {
                    Ok(_) if paused => Err(lighting_power::PAUSED.to_owned()),
                    Err(e) if paused => Err(format!("{}\n{e}", lighting_power::PAUSED)),
                    other => other,
                };
                return Ok(Reply::SettingsRestored(unit, result, activated));
            }
            Job::GamePresets(request) => {
                return Ok(Reply::GamePresets(
                    self.extra.game_presets(request, &self.radios),
                ));
            }
            Job::StopOled(pid) => {
                self.shows.stop(pid);
                return Ok(Reply::OledStatus(self.shows.status()));
            }
            Job::Oled(r) => {
                let pid = r.pid;
                let writing = r.edit.is_some();
                let result = if self.usb.contains(&pid) {
                    self.shows.run(*r).map_err(|e| device_error(e, status))
                } else {
                    Err("The display is disconnected.".into())
                };
                return Ok(Reply::Oled(pid, writing, result));
            }
            Job::ControllerPulse(request) => {
                let tag = request.tag();
                let result = if self.xbox_return.is_some() {
                    Err(
                        "Another device operation is in progress. Try again after it finishes."
                            .into(),
                    )
                } else {
                    self.controller_pulse
                        .start(request, self.extra.get(tag.unit().pid))
                        .map_err(|e| device_error(e, status))
                };
                return Ok(Reply::ControllerPulse(tag, result));
            }
            Job::Freyja(request) => {
                return Ok(Reply::Freyja(
                    self.freyja
                        .start(request)
                        .map_err(|e| device_error(e, status)),
                ));
            }
            Job::Switchblade(unit, screens) => {
                let result = if self.usb.contains(&unit.pid)
                    && self.arrivals.get(&unit.pid) == Some(&unit)
                {
                    screens.show(unit).map_err(|e| device_error(e, status))
                } else {
                    Err("The Switchblade connection changed. No images sent.".into())
                };
                return Ok(Reply::Switchblade(unit, result));
            }
            Job::Emote(clip) => {
                return Ok(Reply::Emote(
                    self.emote.set(clip).map_err(|e| device_error(e, status)),
                ));
            }
            Job::Controller(pid, action) => {
                return Ok(Reply::Controller(
                    pid,
                    self.extra
                        .get(pid)
                        .calibrate_controller(pid, action)
                        .map_err(|e| device_error(e, status)),
                ));
            }
            Job::SampleSurface(r) => {
                let pid = r.pid;
                return Ok(Reply::Surface(
                    pid,
                    r.measure(self.extra.get(pid))
                        .map_err(|e| device_error(e, status)),
                ));
            }
            Job::ReviewStaticColor(request) => {
                let pid = request.pid;
                let result = self
                    .extra
                    .get(pid)
                    .review_static_color(request)
                    .map_err(|e| device_error(e, status));
                return Ok(Reply::StaticColorReview(pid, result));
            }
            Job::QuickLighting(plan) => {
                let pid = plan.pid;
                if self.panels.argb_live_levels(plan.live_edits()) {
                    let mut attempted = false;
                    let result = self
                        .panels
                        .change_argb_live_levels(plan.live_edits(), &mut attempted);
                    *write = if attempted {
                        None
                    } else {
                        Some(WriteEvidence::NotSent)
                    };
                    let result = result
                        .and_then(|()| {
                            *write = Some(WriteEvidence::Sent);
                            self.read_base_controls(pid)
                        })
                        .map_err(|e| device_error(e, status));
                    return Ok(Reply::QuickLighting(pid, None, result));
                }
                let stored = plan.storage().map(|p| p.slot.id);
                let write_only = plan.write_only();
                let checked = self
                    .extra
                    .get(pid)
                    .apply_quick_lighting_observed(plan, write);
                // An idle rule or another controller can change a live value
                // between rendering the panel and releasing the slider. Rebase
                // the panel once, never the user's gesture or slot approval.
                if let Err(error) = &checked
                    && error.is::<crate::catalog::quick_lighting::StaleLighting>()
                    && *write == Some(WriteEvidence::NotSent)
                    && stored.is_none()
                    && !write_only
                    && scenes::require_management().is_ok()
                    && let Ok(rows) = self.read_base_controls(pid)
                {
                    return Ok(Reply::RefreshedAfterError(pid, rows, error.to_string()));
                }
                let result = checked
                    .with_context(|| if *write == Some(WriteEvidence::NotSent) {
                        "Lighting check failed before any changes. Read controls again"
                    } else {
                        "Lighting could not be verified. Partial changes may remain. Read controls again"
                    })
                    .and_then(|()| self.extra.get(pid).read_via(pid, &self.radios)
                        .inspect_err(|_| *write = Some(WriteEvidence::Sent)))
                    .map_err(|e| device_error(e, status));
                return Ok(if write_only {
                    Reply::UnverifiedLighting(pid, stored, result)
                } else {
                    Reply::QuickLighting(pid, stored, result)
                });
            }
            Job::ManualRate(change, reviewed) => {
                use crate::catalog::polling::UnconfirmedRate;
                let pid = change.pid;
                let result = self
                    .extra
                    .get(pid)
                    .apply_manual_rate(change, reviewed.as_ref())
                    .and_then(|()| {
                        // A fresh panel can already belong to a replacement
                        // profile. Never save its rate as our confirmation.
                        let rows = self.read_base_controls(pid).context(UnconfirmedRate)?;
                        self.extra
                            .get(pid)
                            .confirm_manual_rate(change, reviewed.as_ref())
                            .context(UnconfirmedRate)?;
                        Ok(rows)
                    });
                return Ok(match result {
                    Err(e) if e.is::<UnconfirmedRate>() => {
                        Reply::UnconfirmedRate(pid, device_error(e, status))
                    }
                    // apply_manual_rate observes actual SETs. An error after
                    // sending even one of them is always UnconfirmedRate.
                    Err(e) => {
                        *write = Some(WriteEvidence::NotSent);
                        Reply::Controls(pid, Err(device_error(e, status)))
                    }
                    Ok(rows) => Reply::Controls(pid, Ok(rows)),
                });
            }
            Job::Change(change) => {
                if matches!(
                    change.control,
                    crate::catalog::Control::Haptics | crate::catalog::Control::HapticZone(_)
                ) {
                    self.freyja.release_grant(change.pid);
                }
                if self.panels.argb_live_levels(std::slice::from_ref(&change)) {
                    let mut attempted = false;
                    let result = self
                        .panels
                        .change_argb_live_levels(std::slice::from_ref(&change), &mut attempted);
                    *write = if attempted {
                        None
                    } else {
                        Some(WriteEvidence::NotSent)
                    };
                    let result = result
                        .and_then(|()| {
                            *write = Some(WriteEvidence::Sent);
                            self.read_base_controls(change.pid)
                        })
                        .map_err(|e| device_error(e, status));
                    return Ok(Reply::Controls(change.pid, result));
                }
                if let crate::catalog::Value::UsbMode(mode) = change.next {
                    let answer = match self.extra.get(change.pid).apply(change) {
                        Ok(()) => Reply::UsbMode(change.pid, mode),
                        Err(e) => Reply::Controls(change.pid, Err(device_error(e, status))),
                    };
                    return Ok(answer);
                }
                if let crate::catalog::Value::StreamLevel(Some(level)) = change.next {
                    let result = self
                        .extra
                        .get(change.pid)
                        .apply(change)
                        .context("Brightness command could not be confirmed. Check the display before trying again")
                        .and_then(|()| {
                            self.extra
                                .get(change.pid)
                                .read_via(change.pid, &self.radios)
                                .inspect_err(|_| *write = Some(WriteEvidence::Sent))
                                .context("Brightness acknowledged. Could not reconnect to the controller")
                        })
                        .map_err(|e| device_error(e, status));
                    return Ok(Reply::StreamLevel(change.pid, level, result));
                }
                if let crate::catalog::Value::Oled(crate::catalog::oled::Setting::Active, _) =
                    change.next
                {
                    self.shows.stop(change.pid);
                }
                let edit = self.extra.observed_change(change, write);
                let applied = edit.is_ok();
                if let Err(e) = &edit {
                    *status = e.downcast_ref().copied();
                }
                return Ok(catalog_state::change_reply(
                    change.pid,
                    change.control,
                    edit,
                    |pid| {
                        // The user can hand lighting to another controller
                        // during USB preflight or while a read is in flight.
                        if change.control.device_lighting() {
                            scenes::require_management()?;
                        }
                        self.read_base_controls(pid).inspect_err(|e| {
                            // A failed recovery read must not replace the original rejection.
                            if applied {
                                *status = e.downcast_ref().copied();
                                if !change.next.app_rule() {
                                    let sent = *write != Some(WriteEvidence::NotSent);
                                    if change.previous.app_rule() {
                                        *write = Some(WriteEvidence::RuleStopped { sent });
                                    } else if sent {
                                        *write = Some(WriteEvidence::Sent);
                                    }
                                }
                            }
                        })
                    },
                ));
            }
            _ => (),
        }
        if let Job::Open(prefer) = job {
            if let Err(e) = self.restore() {
                return Ok(Reply::RateStopped(format!("{e:#}")));
            }
            self.local_profile = None;
            if let Some(reply) = self.refresh_game_link(prefer) {
                return Ok(reply);
            }
            self.games.forget_dedicated();
            self.link = None;
            self.observed_slot = None;
            self.observed_key = None;
            let mut err = vec![];
            for route in ROUTES.iter().filter(|r| prefer == 0 || prefer == r.id) {
                match crate::pairing::radio::dedicated(route.id, &self.radios)
                    .and_then(|mut l| l.snapshot(false).map(|s| (l, s)))
                {
                    Ok((l, s)) => {
                        self.remember_snapshot(l.polling_route(), &s);
                        self.link = Some(l);
                        return Ok(Reply::Connected(route.id, Box::new(s)));
                    }
                    Err(e) => {
                        if prefer == route.id {
                            *status = e.downcast_ref().copied();
                        }
                        err.push(format!("{}: {e:#}", route.name));
                    }
                }
            }
            anyhow::bail!("{}", err.join(" / "))
        }
        let l = self.link.as_mut().context("Connect the mouse first")?;
        let connection = job.dedicated_save().then(|| l.polling_route().connection);
        let mut keys = KeyRead::Unchanged;
        let mut activation = None;
        let mut review = None;
        let mut pending_policy = None;
        let mut scan = None;
        let mut uploaded = None;
        // Edits use the same verify, commit and read-back path as explicit
        // applies, but are restricted to the device, slot and fields captured
        // at the time of the edit. An edit can never authorize an upload.
        let (job, edit) = match job {
            Job::Edit(pid, target, area, p, fields) => {
                (Job::Apply(area, p, vec![]), Some((pid, target, fields)))
            }
            job => (job, None),
        };
        let mut message = match job {
            Job::ExportOnboard(pid, slot) => {
                anyhow::ensure!(pid == l.pid, "The mouse connection changed. Try again.");
                let (snapshot, warnings) = l.export_onboard(slot)?;
                return Ok(Reply::OnboardExport(slot, Box::new(snapshot), warnings));
            }
            Job::ReviewOnboard(request) => {
                return Ok(Reply::OnboardReview(Box::new(l.review_onboard(*request)?)));
            }
            Job::StoreOnboard(mut review) => {
                // This call runs to completion before Quit or any other job.
                // Even an interrupted transfer may have changed the active
                // settings. Force a full read before reusing any cached state.
                let mut started = false;
                let result = l
                    .store_onboard(&review, |link| {
                        self.live.end_games(link, &Default::default())?;
                        started = true;
                        Ok(())
                    })
                    .and_then(|_| l.mouse_key(review.request.slot));
                if started {
                    self.forget_slot();
                }
                review.key = Some(result?);
                return Ok(Reply::OnboardStored(review));
            }
            Job::ReadTracking => return Ok(Reply::Tracking(l.read_tracking()?)),
            Job::Tracking(pid, old, next) => {
                anyhow::ensure!(
                    l.pid == pid,
                    "The mouse connection changed. Read the sensor again."
                );
                l.apply_tracking(&old, &next)?;
                review = Some(Review::Tracking(next));
                "Tracking distance applied and verified".to_owned()
            }
            Job::ReadKeys(pid, wanted) => {
                anyhow::ensure!(
                    pid == l.pid,
                    "The mouse connection changed. Refresh the device."
                );
                scan = Some(wanted);
                "Button scan complete".to_owned()
            }
            Job::Activate(request, allow_upload) => {
                anyhow::ensure!(
                    self.observed_slot == Some(request.from.id),
                    "Onboard profile changed. Refresh the mouse before switching."
                );
                let local_lights = self.local_profile.as_ref().is_some_and(|previous| {
                    previous.on_slot(&request.from) && previous.lighting.is_some()
                });
                let Some((read, applied)) =
                    request.apply(l, allow_upload, &mut self.local_profile)?
                else {
                    return Ok(Reply::ActivationUpload(request));
                };
                if local_lights {
                    lighting_groups::temporary_device_lighting(
                        l.pid,
                        &self.lighting_revoked,
                        || {
                            self.lighting.stop(l, Target::Mouse)?;
                            self.live.stop(l, Target::Mouse)
                        },
                    )?;
                }
                review = Some(Review::Activation(
                    request.profile.stages[request.profile.active],
                    applied,
                ));
                activation = Some(request);
                keys = read;
                String::new()
            }
            Job::RestoreKeys(pid, slot, mut profile, local) => {
                anyhow::ensure!(
                    l.pid == pid
                        && self.observed_slot == Some(slot.id)
                        && self.local_profile.is_none(),
                    "The active profile changed before restoring buttons"
                );
                l.restore_slot_keys(slot, &mut profile, &local)?;
                keys = KeyRead::Applied {
                    resolved: profile.maps,
                    local,
                };
                "Checked saved button assignments".into()
            }
            Job::Assign(request, allow_upload) => {
                if let EditTarget::Overlay(key) = &request.target {
                    anyhow::ensure!(
                        self.local_profile.as_ref().is_some_and(|s| s.on_slot(key)),
                        "Select the local profile again"
                    );
                }
                anyhow::ensure!(
                    self.observed_slot == Some(request.target.slot()),
                    "Onboard profile changed. Refresh the mouse before assigning a button."
                );
                let Some((binding, applied)) = request.apply(l, allow_upload)? else {
                    return Ok(Reply::AssignmentUpload(request));
                };
                if matches!(request.target, EditTarget::Live(_) | EditTarget::Overlay(_))
                    && let Some(local) = &mut self.local_profile
                    && binding.kind != ActionKind::SavedSetting
                {
                    local.assigned(request.key, binding.encode()?);
                }
                review = Some(Review::Assignment {
                    target: request.target,
                    preserve: binding.kind == ActionKind::SavedSetting,
                    applied,
                });
                keys = KeyRead::Assigned {
                    key: request.key,
                    binding,
                    local: request.local,
                };
                "Button updated and verified".into()
            }
            Job::Apply(Area::Sensor, p, _)
                if matches!(
                    edit,
                    Some((_, EditTarget::Overlay(_), Fields { dpi: true, .. }))
                ) =>
            {
                let Some((pid, EditTarget::Overlay(key), fields)) = edit else {
                    unreachable!()
                };
                anyhow::ensure!(
                    pid == l.pid
                        && p.target == Target::Mouse
                        && self.observed_slot == Some(key.id)
                        && fields
                            == (Fields {
                                dpi: true,
                                ..Fields::default()
                            }),
                    "The active local sensitivity changed. Check the profile."
                );
                let dpi = p
                    .stages
                    .get(p.active)
                    .copied()
                    .context("No active sensitivity stage")?;
                self.local_profile
                    .as_mut()
                    .context("Select the local profile again")?
                    .change_dpi(l, &key, dpi)?;
                review = Some(Review::Settings {
                    area: Area::Sensor,
                    target: Some(EditTarget::Overlay(key)),
                    fields,
                    profile: p,
                    polling: None,
                    applied: Applied::default(),
                });
                "Local sensitivity applied and verified".into()
            }
            Job::Apply(area, mut p, local) => {
                if let Some((_, EditTarget::Overlay(key), _)) = &edit {
                    anyhow::ensure!(
                        self.local_profile.as_ref().is_some_and(|s| s.on_slot(key)),
                        "Select the local profile again"
                    );
                }
                [p.hz, p.game_hz] = p.rates(l.pid);
                // Nothing below this gate may allocate a macro, stop a scene,
                // or touch a setting until all requested controls pass.
                let check = match edit {
                    Some((pid, ref target, fields)) => {
                        l.prepare_edit(area, &p, fields, pid, target)
                    }
                    None => l.prepare_apply(area, &p),
                }
                .inspect_err(|_| *write = Some(WriteEvidence::NotSent))
                .context("Profile check failed before any changes")?;
                let fields = check.fields;
                let polling = check.polling;
                if check.polling.is_some() && check.polling != self.rate {
                    return Ok(self.stop_rate(
                        "Apply cancelled. The polling rate or onboard profile changed.",
                    ));
                }
                // In particular, a dock can report exactly the same polling
                // selector and Hz after the user switches mouse profiles.
                anyhow::ensure!(
                    self.observed_slot.is_some()
                        && (check.slot.is_none() || check.slot == self.observed_slot),
                    "Onboard profile changed. Refresh the mouse before changing settings."
                );
                let changes_rule = fields.rate || fields.policy || fields.cap || fields.low;
                let next_policy = if changes_rule {
                    RatePolicy::edit(
                        l,
                        self.policy.as_ref(),
                        self.observed_key.as_ref(),
                        self.rate,
                        fields,
                        &p,
                    )?
                } else {
                    None
                };
                if matches!(area, Area::Lights | Area::All) {
                    if p.options.sleep_off {
                        self.adaptive.prepare_sleep()?;
                    }
                    self.lighting.preflight(l, &p)?;
                    if p.lights.values().any(|light| light.effect == 7) {
                        self.power
                            .0
                            .context("No battery level for the selected live effect")?;
                    }
                    if p.lights.values().any(|light| light.effect == 10) {
                        crate::meter::open().context("Audio meter unavailable")?;
                    }
                }
                // Only these bindings have a resolution to remember. An
                // explicit slot with the same name may hold different events.
                let indirect = p
                    .maps
                    .iter()
                    .filter_map(|(&k, b)| {
                        (b.kind == ActionKind::SavedSetting || (b.kind.is_macro() && b.value == 0))
                            .then_some(k)
                    })
                    .collect::<Vec<_>>();
                l.prepare_assignments(&check, &mut p, &local)
                    .context("Could not prepare button assignments")?;
                if matches!(area, Area::Lights | Area::All) {
                    check.verify(l)?;
                    self.games.stop_target(p.target);
                    scenes::with_management(&self.lighting_revoked, || {
                        self.lighting.stop(l, p.target)?;
                        self.live.stop(l, p.target)
                    })?;
                    anyhow::ensure!(
                        !self.lighting_revoked.load(Ordering::Acquire),
                        scenes::MANAGEMENT_DISABLED
                    );
                }
                let applied = l.apply_reviewed(check, &p).with_context(|| {
                    if crate::link::edit_write() == Some(crate::link::EditWrite::NotSent) {
                        "Profile check failed before any changes"
                    } else {
                        "Apply stopped. Earlier changes may have taken effect"
                    }
                })?;
                if matches!(area, Area::Lights | Area::All) {
                    let local = if matches!(edit, Some((_, EditTarget::Overlay(_), _))) {
                        self.local_profile.as_mut()
                    } else {
                        None
                    };
                    let zones = local
                        .as_ref()
                        .map_or(0, |s| s.lighting.unwrap_or_default() | fields.zones);
                    // The profile transfer above can outlast lighting
                    // permission. Never start a new live effect in that case.
                    lighting_groups::temporary_device_lighting(
                        l.pid,
                        &self.lighting_revoked,
                        || {
                            self.live
                                .start_with_local_zones(l, &p, self.power.0, zones)?;
                            if let Err(e) = self.lighting.enable(l, &p) {
                                let _ = self.live.stop(l, p.target);
                                return Err(e).context(
                                    "Lighting applied. Automatic brightness could not start",
                                );
                            }
                            Ok(())
                        },
                    )?;
                    if let Some(state) = local
                        && scenes::device_pid_allowed(l.pid)
                    {
                        state.lighting = Some(zones);
                    }
                }
                if changes_rule {
                    if fields.rate
                        && let Some(rate) = &mut self.rate
                    {
                        // A manual rate may already have replaced the old
                        // baseline. Never restore it if the refresh fails.
                        self.policy = None;
                        rate.hz = p.hz;
                    }
                    // A failed refresh must not arm a new automatic SET on
                    // the next battery or foreground tick.
                    pending_policy = Some(next_policy);
                }
                if matches!(area, Area::Keys | Area::All) {
                    let resolved = indirect
                        .into_iter()
                        .map(|k| (k, p.maps[&k].clone()))
                        .collect();
                    keys = KeyRead::Applied { resolved, local };
                }
                let automatic = edit.is_some();
                review = Some(Review::Settings {
                    area,
                    target: edit.map(|(_, target, _)| target),
                    fields,
                    profile: p,
                    polling,
                    applied,
                });
                if automatic {
                    "Setting updated and verified"
                } else {
                    "Applied and checked"
                }
                .into()
            }
            Job::Import(id) => return Ok(Reply::Imported(id, l.read_macro(id)?)),
            Job::Upload(seq, target) => {
                let id = l.upload(&seq)?;
                uploaded = target.map(|key| (key, id));
                format!("Saved “{}” to the mouse", seq.name)
            }
            Job::PrepareDelete(id) => {
                return Ok(Reply::DeleteReady(Box::new(l.prepare_delete(id)?)));
            }
            Job::Delete(ticket) => {
                l.delete_macro(&ticket)?;
                "Removed the onboard macro".to_owned()
            }
            _ => unreachable!(),
        };
        let snapshot = l.snapshot(scan.is_some() || matches!(keys, KeyRead::Applied { .. }));
        if snapshot
            .as_ref()
            .is_err_and(|e| e.is::<crate::device::PollingProfileChanged>())
        {
            self.forget_slot();
            anyhow::bail!("Onboard profile changed during the request. Refreshing the mouse.");
        }
        let mut s = snapshot.context("Request completed, refresh failed")?;
        self.failed_mouse_read = None;
        if let KeyRead::Assigned { key, .. } = &keys {
            s.bindings.insert(
                *key,
                l.key(0, *key).context("Button updated, refresh failed")?,
            );
        }
        if let Some(wanted) = scan {
            keys = KeyRead::Scanned(bound_macros(&s, wanted, |id| l.read_macro(id)));
        }
        let active_key = s.active_key();
        if self.observed_slot != Some(s.slot)
            || self.observed_key.is_some() && self.observed_key != active_key
            || review
                .as_ref()
                .and_then(Review::pinned)
                .is_some_and(|key| Some(key) != active_key.as_ref())
        {
            // The header can change without the slot number changing.
            // A partial snapshot cannot carry settings or a live policy to
            // a different (or no longer identifiable) bank. Tick rereads it.
            self.forget_slot();
            anyhow::bail!("Onboard profile changed during the request. Refreshing the mouse.");
        }
        s.rules = self.lighting.options();
        let mut local_read = false;
        if let Some(active) = &self.local_profile
            && !self.lighting_disabled
        {
            active.read_lights(l, &mut s)?;
            local_read = true;
        }
        let route = l.polling_route();
        if connection.is_some_and(|before| before != route.connection) {
            self.forget_slot();
            anyhow::bail!("Device connection changed. Refresh the mouse");
        }
        let observed = Polling::from_snapshot(route, &s);
        self.observed_key = active_key;
        if let Some(policy) = pending_policy {
            self.policy = policy;
        }
        let stopped = self.policy.as_ref().is_some_and(|p| {
            !p.matches(&s)
                || self.rate != observed
                || review
                    .as_ref()
                    .is_some_and(|r| r.conflicts_with_policy(&s, route, &p.profile))
        });
        if stopped {
            self.policy = None;
        }
        self.rate = observed;
        self.power = (s.battery, s.charging);
        self.overlay_policy(&mut s);
        s.save = review.map(|r| r.finish(&s, route, observed, local_read));
        self.live.overlay(&mut s.profile);
        if let Some(text) = s.save.and_then(crate::device::SaveResult::message) {
            message = text.into();
        }
        if stopped {
            message.push(' ');
            message.push_str(POLLING_STOPPED);
        }
        if let Some(request) = activation {
            anyhow::ensure!(
                s.active_key().as_ref() == Some(&request.from),
                "Onboard profile changed during activation. Refresh the mouse."
            );
            return Ok(Reply::Activated(request, Box::new(s), keys));
        }
        Ok(Reply::Updated(Box::new(s), message, uploaded, keys))
    }

    fn refresh_slot(&mut self, slot: u8) -> Option<Reply> {
        self.forget_slot();
        let l = self.link.as_mut()?;
        let polling_route = l.polling_route();
        // A complete key read can span multiple physical button presses.
        // Keep the slot unknown on failure so the next tick retries.
        let result = l.snapshot(true).and_then(|s| {
            l.verify()?;
            anyhow::ensure!(
                s.slot == slot && l.slot()? == slot,
                "Onboard profile changed again"
            );
            Ok(s)
        });
        match result {
            Ok(s) => {
                self.remember_snapshot(polling_route, &s);
                Some(Reply::SlotChanged(Box::new(s)))
            }
            Err(e) => {
                self.power = (None, crate::catalog::Charge::Unavailable);
                Some(Reply::Tick(
                    None,
                    crate::catalog::Charge::Unavailable,
                    None,
                    format!("Refreshing onboard profile • {e:#}"),
                ))
            }
        }
    }

    fn mouse_unavailable(&mut self) -> Reply {
        self.failed_mouse_read =
            discovery::MouseConnection::current(self).map(|c| (c, Instant::now()));
        self.live.interrupt_ambient(None, None);
        self.live.invalidate();
        self.power = (None, crate::catalog::Charge::Unavailable);
        Reply::Tick(
            None,
            crate::catalog::Charge::Unavailable,
            None,
            "Mouse unavailable • wake or reconnect".into(),
        )
    }

    fn retrying_mouse(&self) -> bool {
        self.failed_mouse_read.is_some_and(|(connection, at)| {
            at.elapsed() < connection.sensor_retry()
                && discovery::MouseConnection::current(self) == Some(connection)
        })
    }

    fn tick(&mut self) -> Option<Reply> {
        if self.retrying_mouse() {
            return None;
        }
        let l = self.link.as_mut()?;
        let Ok(slot) = l.verify().and_then(|_| l.slot()) else {
            return Some(self.mouse_unavailable());
        };
        self.failed_mouse_read = None;
        if self.observed_slot != Some(slot) {
            return self.refresh_slot(slot);
        }
        // A single cheap read catches contact changes between level samples.
        // Always re-read the actual charging flag, even at 100% battery.
        let poll = self.power.0.is_none()
            || self
                .last_power
                .is_none_or(|t| t.elapsed() >= POWER_INTERVAL)
            || l.on_dock().is_some_and(|on_pad| {
                self.power
                    .1
                    .active()
                    .is_some_and(|charging| charging != on_pad)
            });
        let mut observed = self.rate.map(PollingReading::Live);
        if poll {
            self.last_power = Some(Instant::now());
            let Ok((level, charging)) = l.power() else {
                return Some(self.mouse_unavailable());
            };
            self.power = (Some(level), charging);
            observed = l.observe_polling(slot).ok();
            if self.policy.is_some() && self.rate != observed.and_then(PollingReading::live) {
                return Some(self.stop_rate(
                    "The polling rate or onboard profile changed or could not be verified.",
                ));
            }
        }
        let (battery, charging) = self.power;
        let mut status = String::new();
        if let (Some(policy), Some(before)) = (&self.policy, self.rate) {
            let p = &policy.profile;
            let (full, app) = if p.smart {
                match foreground::polling_active() {
                    Some(state) => state,
                    None if p.eco
                        && charging.active() == Some(false)
                        && battery.is_some_and(|n| n <= p.low) =>
                    {
                        // A confirmed low-battery cap does not need focus.
                        (false, String::new())
                    }
                    None => {
                        status = "Fullscreen detection unavailable".into();
                        return Some(Reply::Tick(battery, charging, observed, status));
                    }
                }
            } else {
                (false, String::new())
            };
            if let Some(target) = p.desired(battery, charging, full, &app)
                && before.hz != target
            {
                if l.slot().ok() != Some(slot) {
                    self.forget_slot();
                    return None;
                }
                match policy.set(l, before, target) {
                    Ok(rate) => {
                        self.rate = Some(rate);
                        observed = Some(PollingReading::Live(rate));
                        if !p.smart && !p.eco {
                            self.policy = None;
                        }
                    }
                    Err(e) => return Some(self.stop_rate(&format!("{e:#}"))),
                }
            }
        } else if !poll {
            return None;
        }
        Some(Reply::Tick(battery, charging, observed, status))
    }
}

#[cfg(test)]
mod delivery_tests {
    use super::*;

    #[test]
    fn a_background_battery_poll_yields_to_the_original_message_in_order() {
        let (tx, messages) = channel();
        let mut queued = None;
        assert!(!waiting_for_worker(&mut queued, &messages));
        for id in [17, 18] {
            tx.send(Message::from(Request {
                id: RequestId(id),
                job: Job::Discover,
                arrival: None,
            }))
            .unwrap();
        }
        assert!(waiting_for_worker(&mut queued, &messages));
        assert!(waiting_for_worker(&mut queued, &messages));
        for (id, message) in [
            (17, queued.take().unwrap()),
            (18, messages.try_recv().unwrap()),
        ] {
            let Message::Request(request) = message else {
                panic!()
            };
            assert_eq!(request.id, RequestId(id));
        }
        drop(tx);
        assert!(waiting_for_worker(&mut queued, &messages));
    }
    #[test]
    fn fresh_input_samples_use_the_scanned_mouse_or_receiver_arrival() {
        use crate::catalog::units::{self, Scope, Unit};
        for (pid, master) in [
            (0xb9, 0xb9),
            (0x90, 0x271),
            (0x2c9, DOCK),
            (0x75, 0x904),
            (0xa23, 0xa21),
        ] {
            let mut state = Session::default();
            if pid != master {
                assert!(crate::pairing::carries(master, pid));
                state.radios.insert(pid, master);
            }
            assert!(state.input_battery_arrival(pid).is_none());
            let unit = Unit::new(master, b"attached", 1);
            state.arrivals.insert(master, unit);
            Scope::primary().run(|| {
                on_unit(state.input_battery_arrival(pid), || {
                    assert_eq!(units::selected(), Some(unit));
                    assert!(!units::accepts(master, || Some(Unit::new(
                        master,
                        b"attached",
                        2
                    ))));
                    assert!(!units::accepts(master, || Some(Unit::new(
                        master, b"other", 1
                    ))));
                });
                assert_eq!(units::selected(), None);
            });
        }
        for unit in [Unit::paired(0xba, b"BLE"), Unit::new(0x570, b"audio", 1)] {
            let mut state = Session::default();
            state.arrivals.insert(unit.pid, unit);
            assert!(state.input_battery_arrival(unit.pid).is_none());
        }
    }

    #[test]
    fn inspection_cannot_open_a_replacement_between_inventory_scans() {
        use crate::catalog::units::{self, Scope, Unit};
        let pid = 0xa8;
        let original = Unit::new(pid, b"same port", 1);
        let replacement = Unit::new(pid, b"same port", 2);
        let mut state = Session::default();
        state.arrivals.insert(pid, original);
        let job = Job::Inspect(pid);
        let request = Request {
            id: RequestId(1),
            arrival: job.arrival_pid().and_then(|p| state.arrival(p)),
            job,
        };
        assert!(state.current_request(&request));
        // Inventory still names the original. A fresh HID open already
        // sees the replacement. Exercise the real scope without opening it.
        Scope::primary().run(|| {
            on_unit(request.arrival, || {
                assert!(units::accepts(pid, || Some(original)));
                assert!(!units::accepts(pid, || Some(replacement)));
            })
        });
    }

    #[test]
    fn xbox_return_must_not_follow_a_lost_or_replaced_usb_attachment() {
        use crate::catalog::{gamepad::xbox, units::Unit};
        let pid = 0xa4c;
        let unit = Unit::new(pid, b"pad", 1);
        let (control, value) = xbox::sample_polling(pid);
        let mut action = xbox::Request::review(unit, control, value).unwrap();
        action.approve();
        let mut request = Request {
            id: RequestId(1),
            job: Job::ReturnXbox(action),
            arrival: Some(unit),
        };
        let mut state = Session::default();
        state.usb.push(pid);
        state.arrivals.insert(pid, unit);
        assert_eq!(request.job.arrival_pid(), Some(pid));
        assert!(state.current_request(&request));
        request.arrival = None;
        assert!(!state.current_request(&request));
        let replacement = Unit::new(pid, b"pad", 2);
        request.arrival = Some(replacement);
        state.arrivals.insert(pid, replacement);
        assert!(!state.current_request(&request));
        assert!(
            matches!(aborted(request.job,"gone".into()),Reply::XboxReturn(u,Err(_)) if u==unit)
        );
    }

    #[test]
    fn controller_pulse_requires_the_same_attachment_and_returns_pairing_cancellation() {
        use crate::catalog::{
            gamepad::{lighting::PID, pulse},
            units::Unit,
        };
        let unit = Unit::new(PID, b"controller", 1);
        let source = pulse::Source::from_readings(unit, pulse::sample()).unwrap();
        let (lease, action) = pulse::Lease::begin(source, pulse::Strength::Low);
        let tag = action.tag();
        let request = Request {
            id: RequestId(1),
            job: Job::ControllerPulse(action),
            arrival: Some(unit),
        };
        let mut state = Session::default();
        state.usb.push(PID);
        state.arrivals.insert(PID, unit);
        assert_eq!(request.job.arrival_pid(), Some(PID));
        assert!(state.current_request(&request));
        state.arrivals.insert(PID, Unit::new(PID, b"controller", 2));
        assert!(!state.current_request(&request));
        assert!(
            matches!(reject_for_pairing(request.job),Reply::ControllerPulse(id,Err(_)) if id==tag)
        );
        drop(lease);
    }

    #[test]
    fn controller_led_scope_survives_cancellation_without_retargeting() {
        use crate::catalog::{
            gamepad::lighting::{self, PID},
            units::Unit,
        };
        let unit = Unit::new(PID, b"controller", 1);
        let (_, _, view) = lighting::sample(unit);
        let mut edit = view.brightness(75).unwrap().unwrap();
        assert!(edit.approve(view));
        let write = Job::ControllerLed(edit);
        assert!(write.writes_lighting());
        assert_eq!(write.lighting_pid(None), Some(PID));
        assert!(!Job::ControllerLed(lighting::Request::read(view.source())).writes_lighting());
        let mut request = Request {
            id: RequestId(1),
            job: Job::ControllerLed(lighting::Request::read(view.source())),
            arrival: Some(unit),
        };
        let mut state = Session::default();
        state.usb.push(PID);
        state.arrivals.insert(PID, unit);
        assert_eq!(request.job.arrival_pid(), Some(PID));
        assert!(state.current_request(&request));
        request.arrival = None;
        assert!(!state.current_request(&request));
        let other = Unit::new(PID, b"controller", 2);
        request.arrival = Some(other);
        state.arrivals.insert(PID, other);
        assert!(!state.current_request(&request));
        assert!(
            matches!(aborted(request.job,"gone".into()), Reply::ControllerLed(u,false,Err(_)) if u==unit)
        );
    }

    #[test]
    fn camera_defaults_require_the_same_usb_arrival_as_the_open_editor() {
        use crate::catalog::units::Unit;
        let pid = 0xe0a;
        let unit = Unit::new(pid, b"desk", 1);
        let mut state = Session::default();
        state.arrivals.insert(pid, unit);
        state.usb.push(pid);
        let mut request = Request {
            id: RequestId(1),
            arrival: Some(unit),
            job: Job::CameraDefaults(unit),
        };
        assert_eq!(request.job.arrival_pid(), Some(pid));
        assert!(state.current_request(&request));
        request.arrival = None;
        assert!(!state.current_request(&request));
        let other = Unit::new(pid, b"desk", 2);
        state.arrivals.insert(pid, other);
        request.arrival = Some(other);
        assert!(!state.current_request(&request));
        assert!(
            matches!(aborted(request.job, "expired".into()), Reply::CameraDefaults(u, Err(_)) if u == unit)
        );
    }

    #[test]
    fn camera_view_expires_on_power_change_or_replug_before_dispatch() {
        use crate::catalog::{
            camera::{Framing, Views, shortcut::Action},
            units::Unit,
        };
        let pid = 0xe08;
        let unit = Unit::new(pid, b"desk", 1);
        let mut state = Session::default();
        state.arrivals.insert(pid, unit);
        state.usb.push(pid);
        let mut prefs = Default::default();
        Views::save(pid, &mut prefs, Framing::draft(pid).unwrap());
        let views = Views::get(pid, Some(&prefs));
        let action = Action::new(unit, "Desk", views, 1)
            .unwrap()
            .request(unit, "Desk", views)
            .unwrap();
        let job = Job::CameraView {
            action,
            generation: 1,
        };
        assert_eq!(job.arrival_pid(), Some(pid));
        assert!(job.current_power((false, 1)));
        assert!(!job.current_power((true, 1)));
        assert!(!job.current_power((false, 2)));
        let mut request = Request {
            id: RequestId(1),
            arrival: Some(unit),
            job,
        };
        assert!(state.current_request(&request));
        request.arrival = None;
        assert!(!state.current_request(&request));
        let other = Unit::new(pid, b"desk", 2);
        state.arrivals.insert(pid, other);
        request.arrival = Some(other);
        assert!(!state.current_request(&request));
        assert!(
            matches!(aborted(request.job, "expired".into()), Reply::CameraView(u, Err(_)) if u == unit)
        );
    }

    #[test]
    fn editor_reads_reviews_and_followups_keep_the_arrival() -> Result<()> {
        use crate::catalog::{
            Change, Control, Value, onboard, quick_lighting,
            units::{Scope, Unit},
        };
        let pid = 0x99;
        let old = Unit::new(pid, b"mouse", 1);
        let (_, plan) = Scope::Device(old).run(onboard::button_slot_sample)?;
        let target = plan.target();
        assert_eq!(target.pid, pid);
        let pad = onboard::joystick::PID;
        let slot = Slot::named(1, "Example");
        for (id, job) in [
            (pid, Job::Inspect(pid)),
            (pid, Job::Button(target, None, None)),
            (pid, Job::StoreButton(plan)),
            (
                pid,
                Job::Change(Change {
                    pid,
                    control: Control::Polling(0x1f),
                    previous: Value::Polling(500),
                    next: Value::Polling(1000),
                }),
            ),
            (pid, Job::Memory(onboard::Request::Inspect(pid))),
            (
                0xaa,
                Job::ReviewStaticColor(quick_lighting::StaticColor {
                    pid: 0xaa,
                    slot: slot.clone(),
                    profile: "Example".into(),
                    color: [1, 2, 3],
                }),
            ),
            (
                pad,
                Job::SelectMap(pad, slot, crate::bindings::keymaps::Action::Hold(2), 104),
            ),
        ] {
            let mut state = Session::default();
            let first = Unit::new(id, b"mouse", 1);
            let twin = Unit::new(id, b"second", 1);
            assert_eq!(job.profile_pid(), Some(id));
            let mut request = Request {
                id: RequestId(1),
                job,
                arrival: Some(first),
            };
            state.usb.push(id);
            state.arrivals.insert(id, first);
            assert!(state.current_request(&request));
            state.arrivals.insert(id, Unit::new(id, b"mouse", 2));
            assert!(!state.current_request(&request));
            request.arrival = None;
            assert!(!state.current_request(&request));
            state.arrivals.clear();
            state.usb.clear();
            state.units.extend([first, twin]);
            assert!(!state.current_request(&request));
        }
        Ok(())
    }

    #[test]
    fn receiver_child_editor_pins_the_master_even_in_a_numbered_workspace() {
        use crate::catalog::{
            onboard,
            units::{self, Scope, Unit},
        };
        let pid = 0xa8;
        let first = Unit::new(DOCK, b"receiver", 1);
        let next = Unit::new(DOCK, b"receiver", 2);
        let mut state = Session::default();
        state.usb.push(DOCK);
        state.radios.insert(pid, DOCK);
        state.arrivals.insert(DOCK, first);
        for job in [
            Job::Inspect(pid),
            Job::Memory(onboard::Request::Inspect(pid)),
        ] {
            let mut request = Request {
                id: RequestId(1),
                arrival: job.arrival_pid().and_then(|p| state.arrival(p)),
                job,
            };
            assert_eq!(request.arrival, Some(first));
            assert!(state.current_request(&request));
            Scope::Device(first).run(|| {
                on_unit(request.arrival, || {
                    assert!(units::accepts(DOCK, || Some(first)));
                    assert!(!units::accepts(DOCK, || Some(next)));
                    assert!(!units::accepts(pid, || Some(first.endpoint(pid))));
                });
                assert_eq!(units::selected(), Some(first));
            });
            state.arrivals.insert(DOCK, next);
            assert!(!state.current_request(&request));
            state.arrivals.insert(DOCK, first);
            state.radios.remove(&pid);
            assert!(!state.current_request(&request));
            state.radios.insert(pid, DOCK);
            request.arrival = None;
            assert!(!state.current_request(&request));
        }
    }

    #[test]
    fn independent_panel_and_board_discovery_do_not_borrow_a_usb_scope() {
        use crate::catalog::display;
        for pid in [display::STANDARD, display::FAST, 0x030a] {
            let mut state = Session::default();
            state.usb.push(pid);
            let job = Job::Inspect(pid);
            if display::supported(pid) {
                assert_eq!(job.profile_pid(), None);
            }
            assert!(state.current_request(&Request {
                id: RequestId(1),
                job,
                arrival: None
            }));
        }
    }

    #[test]
    fn firmware_requires_the_exact_paired_kitty_v3_and_explicit_bluetooth_scan() {
        use crate::catalog::{firmware::Target, units::Unit};
        let mut state = Session::default();
        let pid = 0x05aa;
        let unit = Unit::paired(pid, b"first");
        let target = Target { pid, via: None };
        let mut request = Request {
            id: RequestId(1),
            job: Job::Firmware(target),
            arrival: Some(unit),
        };
        assert!(target.readable());
        assert!(!state.current_request(&request));
        state.usb.push(pid);
        state.arrivals.insert(pid, unit);
        assert!(state.current_request(&request));
        for wrong in [Unit::paired(pid, b"second"), Unit::new(pid, b"first", 1)] {
            state.arrivals.insert(pid, wrong);
            assert!(!state.current_request(&request));
        }
        request.arrival = state.arrival(pid);
        assert!(!state.current_request(&request));
        assert!(
            !Target {
                pid,
                via: Some(DOCK)
            }
            .readable()
        );
    }

    #[test]
    fn firmware_reads_require_the_selected_usb_arrival_including_paired_docks() {
        use crate::catalog::{firmware::Target, units::Unit};
        for (pid, via) in [
            (0xa8, None),
            (0xa8, Some(0xa4)),
            (0xe7, Some(DOCK)),
            (DOCK, None),
        ] {
            let mut state = Session::default();
            let master = via.unwrap_or(pid);
            let unit = Unit::new(master, b"first", 1);
            let mut request = Request {
                id: RequestId(1),
                job: Job::Firmware(Target { pid, via }),
                arrival: None,
            };
            assert_eq!(request.job.arrival_pid(), Some(master));
            assert_eq!(request.job.profile_pid(), None);
            if via == Some(0xa4) {
                state.radios.insert(pid, master);
            }
            state.usb.push(master);
            state.arrivals.insert(master, unit);
            assert!(!state.current_request(&request));
            request.arrival = Some(unit);
            assert!(state.current_request(&request));
            state
                .arrivals
                .insert(master, Unit::new(master, b"first", 2));
            assert!(!state.current_request(&request));
            state
                .arrivals
                .insert(master, Unit::new(master, b"second", 1));
            assert!(!state.current_request(&request));
            let bluetooth = Unit::paired(master, b"first");
            state.arrivals.insert(master, bluetooth);
            request.arrival = Some(bluetooth);
            assert!(!state.current_request(&request));
        }
    }

    #[cfg(windows)]
    #[test]
    fn windows_support_check_is_bound_to_the_selected_keypad() {
        use crate::catalog::units::Unit;
        let pid = 0x022b;
        let seen = Unit::new(pid, b"keypad", 1);
        let mut request = Request {
            id: RequestId(1),
            job: Job::InputSupport(pid),
            arrival: Some(seen),
        };
        let mut state = Session::default();
        assert!(!state.current_request(&request));
        state.arrivals.insert(pid, seen);
        assert!(state.current_request(&request));
        state.arrivals.insert(pid, Unit::new(pid, b"keypad", 2));
        assert!(!state.current_request(&request));
        request.arrival = None;
        assert!(!state.current_request(&request));
    }

    #[test]
    fn polling_and_surface_commands_require_the_reviewed_usb_arrival() {
        use crate::catalog::{Change, Control, Value, calibration::surfaces, restore, units::Unit};

        let pid = 0x6e;
        let mouse = Unit::new(pid, b"mouse", 1);
        let rate = Rule {
            pid,
            desktop: 1000,
            fullscreen: 500,
        };
        let active = Status {
            rule: rate,
            slot: 0,
            rate: Some(1000),
            live_selector: true,
        };
        let change = Change {
            pid,
            control: Control::Polling(0x1f),
            previous: Value::Polling(1000),
            next: Value::Polling(500),
        };
        let (_handle, measure) = surfaces::Request::new(
            pid,
            surfaces::Mat {
                landing: None,
                key: "Cloth".into(),
                level: 2,
                sample: None,
            },
        );
        for job in [
            Job::ManualRate(change, None),
            Job::Change(change),
            Job::Polling(rate, None),
            Job::ReviseRate(active, rate),
            Job::StopRate(pid, 0),
            Job::RestoreSettings(Box::new(
                restore::Request::polling_activation(mouse, None, None, None).unwrap(),
            )),
            Job::SampleSurface(measure),
        ] {
            let mut state = Session::default();
            state.usb.push(pid);
            let mut request = Request {
                id: RequestId(1),
                job,
                arrival: None,
            };
            assert!(!state.current_request(&request));
            state.arrivals.insert(pid, mouse);
            assert!(!state.current_request(&request));
            request.arrival = Some(mouse);
            assert!(state.current_request(&request));
            state.arrivals.insert(pid, Unit::new(pid, b"mouse", 2));
            assert!(!state.current_request(&request));
            let bt = Unit::paired(pid, b"mouse");
            state.arrivals.insert(pid, bt);
            request.arrival = Some(bt);
            assert!(!state.current_request(&request));
        }
    }

    #[test]
    fn paired_guest_cannot_authorize_a_direct_calibration_listener() {
        use crate::catalog::{calibration::surfaces, units::Unit};
        let pid = 0x7d;
        let receiver = Unit::new(0x271, b"shared", 1);
        assert!(crate::pairing::carries(receiver.pid, pid));
        let mut state = Session::default();
        state.usb.push(receiver.pid);
        state.radios.insert(pid, receiver.pid);
        state.arrivals.insert(receiver.pid, receiver);
        let (_handle, measure) = surfaces::Request::new(
            pid,
            surfaces::Mat {
                landing: None,
                key: "Desk".into(),
                level: 5,
                sample: None,
            },
        );
        assert!(!state.current_request(&Request {
            id: RequestId(1),
            job: Job::SampleSurface(measure),
            arrival: Some(receiver),
        }));
    }

    #[test]
    fn smart_dimming_requires_the_reviewed_mouse_or_receiver_before_dispatch() {
        use crate::catalog::{Change, Control, Value, units::Unit};
        let accepted = |state: &Session, pid, arrival| {
            let request = Request {
                id: RequestId(1),
                arrival,
                job: Job::Change(Change {
                    pid,
                    control: Control::SmartDimming,
                    previous: Value::SmartDimming(false, 25),
                    next: Value::SmartDimming(true, 25),
                }),
            };
            let rejected = std::cell::Cell::new(false);
            let dispatch = state.preflight(request, (false, 0), &|id, reply| {
                assert_eq!(id, RequestId(1));
                assert!(matches!(reply, Reply::Controls(p, Err(_)) if p == pid));
                assert!(!rejected.replace(true));
            });
            assert_eq!(dispatch.is_none(), rejected.get());
            dispatch.is_some()
        };
        for (pid, receiver, eligible) in [
            (0xaa, None, true),
            (0xab, Some(crate::pairing::DOCK_PRO), true),
            (0xab, None, false),
            (0xab, Some(DOCK), false),
            (0xcd, None, true),
            (0xcd, Some(DOCK), true),
            (0xcd, Some(0x1234), false),
            (0xce, None, false),
        ] {
            let master = receiver.unwrap_or(pid);
            let original = Unit::new(master, b"port", 1);
            let mut state = Session::default();
            state.usb.push(master);
            if let Some(rx) = receiver {
                state.radios.insert(pid, rx);
            }
            // HID enumeration can succeed when the physical arrival is missing.
            assert!(!accepted(&state, pid, None));
            assert!(!accepted(&state, pid, Some(original)));
            state.arrivals.insert(master, original);
            assert!(!accepted(&state, pid, None));
            assert_eq!(accepted(&state, pid, Some(original)), eligible);
            assert!(!accepted(&state, pid, Some(Unit::new(master, b"twin", 1))));
            if receiver.is_some() {
                assert!(!accepted(&state, pid, Some(original.endpoint(pid))));
                state.usb.push(pid);
                assert!(!accepted(&state, pid, Some(original)));
                state.usb.pop();
            }
            state.usb.push(master);
            assert!(!accepted(&state, pid, Some(original)));
            state.usb.pop();
            state.lighting_disabled = true;
            assert!(!accepted(&state, pid, Some(original)));
            state.lighting_disabled = false;
            state.arrivals.insert(master, Unit::new(master, b"port", 2));
            assert!(!accepted(&state, pid, Some(original)));
            for bad in [original.persistent(), Unit::paired(master, b"port")] {
                state.arrivals.insert(master, bad);
                assert!(!accepted(&state, pid, Some(bad)));
            }
        }
    }

    #[test]
    fn polling_must_still_belong_to_the_selected_receiver_and_child() {
        use crate::catalog::units::Unit;
        let pid = 0xb7;
        let master = crate::pairing::HYPERPOLLING;
        let receiver = Unit::new(master, b"receiver", 1);
        let mut state = Session::default();
        state.usb.push(master);
        state.radios.insert(pid, master);
        state.arrivals.insert(master, receiver);
        let rule = Rule {
            pid,
            desktop: 1000,
            fullscreen: 4000,
        };
        let mut request = Request {
            id: RequestId(1),
            job: Job::Polling(rule, None),
            arrival: Some(receiver),
        };
        assert!(state.current_request(&request));
        request.arrival = Some(receiver.endpoint(pid));
        assert!(!state.current_request(&request));
        request.arrival = Some(receiver);
        state
            .arrivals
            .insert(master, Unit::new(master, b"receiver", 2));
        assert!(!state.current_request(&request));
        state.arrivals.insert(master, receiver);
        state.usb.push(pid);
        assert!(!state.current_request(&request));
        state.usb.pop();
        request.job = Job::ReviseRate(
            Status {
                rule: Rule { pid: 0xaa, ..rule },
                slot: 0,
                rate: Some(1000),
                live_selector: false,
            },
            rule,
        );
        assert!(!state.current_request(&request));
        request.job = Job::StopRate(pid, 0);
        state.radios.clear();
        assert!(!state.current_request(&request));
    }

    #[test]
    fn replug_or_different_master_invalidates_a_queued_activation() {
        use crate::catalog::units::Unit;
        let old = Unit::new(DOCK, b"receiver", 1);
        let mut state = Session::default();
        let job = Job::Open(DONGLE);
        state.radios.insert(DONGLE, DOCK);
        state.arrivals.insert(DOCK, old);
        assert!(state.on_arrival(&job, old));
        let rule = Rule {
            pid: DONGLE,
            desktop: 1000,
            fullscreen: 4000,
        };
        let revise = Job::ReviseRate(
            Status {
                rule,
                slot: 1,
                rate: Some(1000),
                live_selector: true,
            },
            Rule {
                desktop: 500,
                ..rule
            },
        );
        assert!(state.on_arrival(&revise, old));
        state.arrivals.insert(DOCK, Unit::new(DOCK, b"receiver", 2));
        assert!(!state.on_arrival(&revise, old));
        assert!(!state.on_arrival(&job, old));
        state.arrivals.insert(DOCK, old);
        state.radios.clear();
        assert!(!state.on_arrival(&job, old));
    }
    #[test]
    fn a_fan_change_cannot_follow_a_replacement_pad() {
        use crate::catalog::{
            units::Unit,
            vent::{PAD, session},
        };
        let old = Unit::new(PAD, b"pad", 1);
        let mut state = Session::default();
        state.arrivals.insert(PAD, old);
        let mut request = Request {
            id: RequestId(1),
            job: Job::Fans(Box::new(session::Request {
                pid: PAD,
                profile: "test".into(),
                start: Some(Default::default()),
            })),
            arrival: None,
        };
        assert!(!state.current_request(&request));
        request.arrival = Some(old);
        assert!(state.current_request(&request));
        state.arrivals.insert(PAD, Unit::new(PAD, b"pad", 2));
        assert!(!state.current_request(&request));
    }
    fn queued_worker() -> (Worker, Receiver<Message>) {
        let (mut worker, script) = Worker::scripted();
        worker.last_id = u64::MAX;
        (worker, script.commands)
    }
    #[cfg(windows)]
    #[test]
    fn hybrid_handover_never_blocks_the_worker_or_loses_ui_completion() -> Result<()> {
        use crate::catalog::{Change, Control, Value, units::Unit};
        use crate::game_input::hybrid::physical::AfterHybrid;
        use std::cell::RefCell;

        for pid in [0x02b3, 0x02b4] {
            let unit = Unit::new(pid, b"keyboard", 1);
            let replacement = Unit::new(pid, b"keyboard", 2);
            let job = || {
                Job::Change(Change {
                    pid,
                    control: Control::GameMode { live: true },
                    previous: Value::Toggle(true),
                    next: Value::Toggle(false),
                })
            };
            for outcome in [
                "ok",
                "failed",
                "cancelled",
                "late cancel",
                "cancel before dispatch",
                "power",
                "resumed",
                "timeout",
                "replaced",
                "stop",
            ] {
                let (mut worker, commands) = queued_worker();
                worker.last_id = 40;
                let power = (false, 5);
                let after = AfterHybrid::new(unit, power.1);
                let arrival = if outcome == "replaced" {
                    replacement
                } else {
                    unit
                };
                let id = worker.submit_after_hybrid(job(), Some(arrival), after.clone())?;
                assert_eq!(id, RequestId(41));
                let Message::AfterHybrid(ticket) = commands.try_recv()? else {
                    panic!("Missing Hybrid handover")
                };
                let completed = RefCell::new(Vec::new());
                let finish = |id, _| completed.borrow_mut().push(id);
                let mut pending = None;
                let deadline = ticket.deadline;
                assert!(
                    ticket
                        .resume(Instant::now(), power, &mut pending, &finish)
                        .is_none()
                );
                if outcome == "replaced" {
                    assert!(pending.is_none());
                    assert_eq!(completed.into_inner(), vec![id]);
                    continue;
                }
                assert!(completed.borrow().is_empty());
                // A wake or the Guard stop command remains deliverable.
                worker.manage_lighting(false);
                assert!(matches!(
                    DeferredHybrid::receive(&mut pending, &commands, Duration::ZERO, power)?,
                    Message::Wake
                ));
                assert!(matches!(
                    DeferredHybrid::receive(&mut pending, &commands, Duration::ZERO, power),
                    Err(RecvTimeoutError::Timeout)
                ));
                assert!(pending.is_some());
                if outcome == "cancelled" {
                    after.cancel();
                }
                if outcome != "timeout" {
                    after.finish(outcome != "failed");
                }
                if outcome == "late cancel" {
                    after.cancel();
                }
                if outcome == "stop" {
                    drop(worker);
                    assert!(matches!(
                        DeferredHybrid::receive(&mut pending, &commands, Duration::ZERO, power)?,
                        Message::Request(request) if matches!(request.job, Job::Quit)
                    ));
                    pending.take().unwrap().cancel(&finish);
                } else {
                    let ticket = if outcome == "timeout" {
                        pending.take().unwrap()
                    } else {
                        let Message::AfterHybrid(ticket) = DeferredHybrid::receive(
                            &mut pending,
                            &commands,
                            Duration::ZERO,
                            power,
                        )?
                        else {
                            panic!("Missing handover after cleanup");
                        };
                        ticket
                    };
                    let now = if outcome == "timeout" {
                        deadline
                    } else {
                        Instant::now()
                    };
                    // Power can change after receive and before dispatch.
                    if outcome == "cancel before dispatch" {
                        after.cancel();
                    }
                    let power = match outcome {
                        "power" => (true, 6),
                        "resumed" => (false, 7),
                        _ => power,
                    };
                    let request = ticket.resume(now, power, &mut pending, &finish);
                    if outcome == "ok" {
                        let request = request
                            .expect("successful cleanup should release the original request");
                        assert_eq!(request.id, id);
                        assert_eq!(request.arrival, Some(unit));
                        assert!(!after.dispatch());
                        assert!(completed.borrow().is_empty());
                        let mut session = Session::default();
                        session.arrivals.insert(pid, unit);
                        assert!(session.current_request(&request));
                        session.arrivals.insert(pid, replacement);
                        assert!(!session.current_request(&request));
                        continue;
                    }
                    assert!(request.is_none());
                }
                assert!(pending.is_none());
                assert_eq!(completed.into_inner(), vec![id]);
            }
        }
        Ok(())
    }
    #[test]
    fn rapid_device_lighting_handoff_waits_for_the_last_queued_change() -> Result<()> {
        use crate::catalog::units::Unit;
        let (worker, commands) = queued_worker();
        let receiver = Unit::new(DOCK, b"shared dock", 1);
        let peer = Unit::new(0x028d, b"keyboard", 1);
        let child = 0x00e8;
        let _guard = scenes::install_device_lighting(worker.device_lighting.clone());
        let mut state = Session {
            usb: vec![DOCK, peer.pid],
            arrivals: [(DOCK, receiver), (peer.pid, peer)].into(),
            radios: [(child, DOCK)].into(),
            ..Default::default()
        };
        state.reconcile_device_lighting();
        worker.manage_device_lighting(&[receiver.folder()].into());
        worker.manage_device_lighting(&Default::default());
        for _ in 0..2 {
            // An older job can still be at the head of the queue.
            state.reconcile_device_lighting();
            assert!(!scenes::device_pid_allowed(child));
            assert!(!state.device_lighting_allowed(DOCK));
            assert!(state.device_lighting_allowed(peer.pid));
            let Message::DeviceLighting(generation) = commands.try_recv()? else {
                panic!("Expected a lighting handoff");
            };
            scenes::finish_device_lighting(generation);
        }
        assert!(scenes::device_pid_allowed(child));
        assert!(state.device_lighting_allowed(DOCK));
        assert!(commands.try_recv().is_err());
        Ok(())
    }

    #[test]
    fn rapid_lighting_toggles_cannot_revive_earlier_players_or_queued_requests() -> Result<()> {
        let (mut worker, commands) = queued_worker();
        let original = worker.lighting_disabled.clone();
        worker.manage_lighting(true);
        assert!(commands.try_recv().is_err());
        // Simulate a busy worker that cannot receive until both toggles end.
        for _ in 0..2 {
            worker.manage_lighting(false);
            worker.manage_lighting(true);
        }
        assert!(original.load(Ordering::Acquire));
        for disabled in [true, false] {
            assert!(matches!(commands.try_recv()?, Message::Wake));
            let Message::EnableLighting(next) = commands.try_recv()? else {
                panic!("Missing lighting handoff");
            };
            assert_eq!(next.load(Ordering::Acquire), disabled);
        }
        assert!(commands.try_recv().is_err());
        Ok(())
    }
    #[test]
    fn listener_commands_and_shutdown_never_consume_a_ui_request_id() -> Result<()> {
        let (mut worker, commands) = queued_worker();
        assert!(worker.submit(Job::StopBrowser).is_err());
        let host = worker.input_mode();
        let target = foreground::Target {
            app: "example".into(),
            window: 0,
        };
        drop(host.legacy_keys(0x011a, &target)?);
        drop(worker);
        for _ in 0..2 {
            let Message::Request(request) = commands.try_recv()? else {
                panic!("Expected an input mode command");
            };
            assert_eq!(request.id, RequestId(0));
            assert!(matches!(
                request.job,
                Job::InputMode(input_mode::Command::Legacy(_))
            ));
        }
        assert!(matches!(
            commands.try_recv()?,
            Message::Request(r) if matches!(r.job, Job::Quit)
        ));
        drop(commands);
        assert!(host.legacy_keys(0x011a, &target).is_err());
        Ok(())
    }

    #[test]
    fn controller_calibration_requires_a_direct_usb_arrival_through_save() {
        use crate::catalog::{
            gamepad::calibration::{Action, Part},
            units::Unit,
        };
        let pid = 0xa75;
        for action in [
            Action::Test,
            Action::Begin(Part::LeftTrigger),
            Action::Read(7),
            Action::Next(7),
            Action::Save(7),
        ] {
            let mut state = Session::default();
            let mut request = Request {
                id: RequestId(1),
                job: Job::Controller(pid, action),
                arrival: None,
            };
            assert_eq!(request.job.arrival_pid(), Some(pid));
            assert_eq!(request.job.profile_pid(), None);
            assert_eq!(state.current_request(&request), action == Action::Test);
            let first = Unit::new(pid, b"port", 1);
            state.arrivals.insert(pid, first);
            assert!(!state.current_request(&request));
            request.arrival = Some(first);
            assert!(state.current_request(&request));
            state.arrivals.insert(pid, Unit::new(pid, b"port", 2));
            assert!(!state.current_request(&request));
            let wireless = Unit::paired(pid, b"port");
            request.arrival = Some(wireless);
            state.arrivals.insert(pid, wireless);
            assert!(!state.current_request(&request));
        }
    }

    #[test]
    fn power_revokes_queued_gestures_before_releasing_the_active_clutch() {
        use crate::catalog::{buttons, units::Unit};
        use sensitivity::{Action, Trigger};
        use std::{cell::Cell, sync::Arc};

        let pid = 0xa8;
        let sensor = sensitivity::Sensor::new(pid).unwrap();
        let unit = Unit::new(pid, b"mouse", 1);
        let mut state = Session::default();
        state.arrivals.insert(pid, unit);
        let target = buttons::Target {
            pid,
            id: 4,
            shift: false,
        };
        // Deliberately do not notify the UI. Both registrations are still live.
        let owner = Arc::new(());
        let wheel = Arc::new(std::sync::atomic::AtomicBool::new(true));
        let make = |action, trigger| {
            Job::Sensitivity(sensitivity::Request {
                sensor,
                action,
                trigger,
                expected: Some(1),
                expected_key: Some(Slot::named(1, "Default")),
                power_generation: 7,
            })
        };
        let preflight = |job, power| {
            let request = Request {
                id: RequestId(3),
                job,
                arrival: Some(unit),
            };
            let finished = Cell::new(false);
            let accepted = state.preflight(request, power, &|id, reply| {
                assert_eq!(id, RequestId(3));
                assert!(matches!(
                    reply,
                    Reply::Sensitivity(Err(_)) | Reply::Button(_, Err(_), _, None)
                ));
                assert!(!finished.replace(true));
            });
            assert_eq!(finished.get(), accepted.is_none());
            accepted
        };
        for power in [(true, 7), (true, 8), (false, 8), (false, 9), (false, 7)] {
            // Blocked, prepare, resume-only, a full sleep/wake batch, unchanged.
            let fresh = power == (false, 7);
            for job in [
                make(
                    Action::Increase,
                    Trigger::Registered(104, Arc::downgrade(&owner)),
                ),
                make(
                    Action::Clutch([400; 2]),
                    Trigger::Registered(105, Arc::downgrade(&owner)),
                ),
                make(Action::OnTheFly, Trigger::Manual([800; 2], [900; 2])),
                make(
                    Action::OnTheFly,
                    Trigger::Wheel(106.into(), Arc::downgrade(&wheel), 1, 100),
                ),
                Job::Button(
                    target,
                    None,
                    Some(buttons::WheelReview {
                        key: Some(Slot::named(1, "Default")),
                        power_generation: 7,
                    }),
                ),
            ] {
                let dpi = matches!(job, Job::Sensitivity(_));
                let accepted = preflight(job, power);
                assert_eq!(accepted.is_some(), fresh);
                assert_eq!(
                    accepted.is_some_and(|r| r.job.ends_clutch(sensor.model)),
                    fresh && dpi
                );
            }
            let focus = foreground::Target {
                app: "example".into(),
                window: 0,
            };
            assert!(
                preflight(
                    make(
                        Action::Clutch([400; 2]),
                        Trigger::Focus(
                            focus,
                            Arc::downgrade(&owner),
                            crate::pairing::radio::InputSource {
                                arrival: unit,
                                child: None
                            }
                        )
                    ),
                    power
                )
                .is_some()
            );
            assert!(preflight(Job::Button(target, None, None), power).is_some());
        }
    }

    #[test]
    fn an_unidentified_editor_cannot_adopt_a_new_mouse_keyboard_or_guest() -> Result<()> {
        use crate::catalog::{PRODUCTS, units::Unit};
        use crate::product::Profiles;
        let profiles = Profiles::default();
        let mouse = 0xa8;
        let plan = side_buttons::Plan::manual(
            &PRODUCTS[&mouse],
            &profiles,
            &profiles.selected,
            Some(6),
            None,
            &[],
            true,
        )?
        .unwrap();
        for job in [
            Job::Actuation(actuation::Request {
                pid: 0x2e5,
                gate: None,
                edit: None,
            }),
            Job::LiveButtons(side_buttons::Request { plan, focus: None }),
        ] {
            let pid = job.arrival_pid().unwrap();
            let mut request = Request {
                id: RequestId(1),
                job,
                arrival: None,
            };
            let mut state = Session::default();
            assert!(!state.current_request(&request));
            state.usb.push(pid);
            assert!(state.current_request(&request));
            let unit = Unit::new(pid, b"new", 2);
            state.arrivals.insert(pid, unit);
            assert!(!state.current_request(&request));
            request.arrival = Some(unit);
            assert!(state.current_request(&request));

            if pid == mouse {
                let receiver = Unit::new(0x271, b"shared", 3);
                assert!(crate::pairing::carries(receiver.pid, pid));
                state.usb = vec![receiver.pid];
                state.arrivals.clear();
                state.radios.insert(pid, receiver.pid);
                request.arrival = None;
                assert!(!state.current_request(&request));
                state.arrivals.insert(receiver.pid, receiver);
                assert!(!state.current_request(&request));
                request.arrival = Some(receiver);
                assert!(state.current_request(&request));
            }
        }
        Ok(())
    }

    #[test]
    fn queued_game_overrides_require_the_reviewed_child_slot() -> Result<()> {
        use crate::catalog::{PRODUCTS, units::Unit};
        use crate::product::{Assignment, Layers};
        let mouse = 0xa8;
        let dock = Unit::new(DOCK, b"receiver", 1);
        let mut state = Session::default();
        state.radios.insert(mouse, DOCK);
        state.arrivals.insert(DOCK, dock);
        let target = foreground::Target {
            app: "example".into(),
            window: 0,
        };
        let mut layers = Layers::default();
        layers[0].insert(
            "side-2-KEY_2".into(),
            Assignment {
                binding: Binding::new(ActionKind::Disabled),
                name: None,
            },
        );
        let plan = side_buttons::Plan::for_profile(&PRODUCTS[&mouse], &layers, Some(6))?.unwrap();
        let inventory =
            |slots| crate::pairing::Inventory::read(&mut crate::simulation::dock(slots));
        let first = inventory([2, 1, 0, 0xa8, 1, 2, 0x5c])?;
        let source = crate::pairing::radio::InputSource {
            arrival: dock,
            child: Some((mouse, 0, 2)),
        };
        for job in [
            Job::LiveButtons(side_buttons::Request {
                plan,
                focus: Some((target.clone(), Default::default(), source)),
            }),
            Job::Sensitivity(sensitivity::Request {
                sensor: sensitivity::Sensor::new(mouse).unwrap(),
                action: sensitivity::Action::Clutch([800; 2]),
                trigger: sensitivity::Trigger::Focus(target.clone(), Default::default(), source),
                expected: Some(1),
                expected_key: None,
                power_generation: 0,
            }),
        ] {
            let mut request = Request {
                id: RequestId(1),
                job,
                arrival: Some(dock),
            };
            state.receiver_slots.insert(DOCK, first);
            state.arrivals.insert(DOCK, dock);
            assert!(state.current_request(&request));
            for (slots, allowed) in [
                ([2, 1, 0, 0xa8, 0, 2, 0x5c], true),
                ([2, 1, 2, 0x5c, 1, 0, 0xa8], false),
                ([2, 0, 0, 0xa8, 1, 2, 0x5c], false),
                ([2, 1, 0, 0xcd, 1, 2, 0x5c], false),
            ] {
                state.receiver_slots.insert(DOCK, inventory(slots)?);
                assert_eq!(state.current_request(&request), allowed, "{slots:?}");
            }
            state.receiver_slots.clear();
            assert!(!state.current_request(&request));
            // Even if a new inventory replaced both cached inputs, it cannot
            // replace the unit that was part of the foreground approval.
            let next = Unit::new(DOCK, b"receiver", 2);
            state.receiver_slots.insert(DOCK, first);
            state.arrivals.insert(DOCK, next);
            request.arrival = Some(next);
            assert!(!state.current_request(&request));
        }
        Ok(())
    }

    #[test]
    fn linked_input_requires_the_queued_mouse_or_receiver_arrival() -> Result<()> {
        use crate::catalog::{PRODUCTS, buttons, units::Unit};
        use crate::product::{Assignment, Layers};
        let pid = 0xa8;
        let target = foreground::Target {
            app: "example".into(),
            window: 0,
        };
        let mut layers = Layers::default();
        layers[0].insert(
            "side-2-KEY_2".into(),
            Assignment {
                binding: Binding::new(ActionKind::Disabled),
                name: None,
            },
        );
        let plan = side_buttons::Plan::for_profile(&PRODUCTS[&pid], &layers, Some(6))?.unwrap();
        let direct = Unit::new(pid, b"mouse", 1);
        let source = crate::pairing::radio::InputSource {
            arrival: direct,
            child: None,
        };
        let buttons = Job::LiveButtons(side_buttons::Request {
            plan,
            focus: Some((target.clone(), Default::default(), source)),
        });
        let dpi = |action, trigger| {
            Job::Sensitivity(sensitivity::Request {
                sensor: sensitivity::Sensor::new(pid).unwrap(),
                action,
                trigger,
                expected: Some(1),
                expected_key: None,
                power_generation: 0,
            })
        };
        use sensitivity::{Action, Trigger};
        let clutch = Action::Clutch([800; 2]);
        for job in [
            buttons,
            Job::Button(
                buttons::Target {
                    pid,
                    id: 4,
                    shift: false,
                },
                None,
                Some(buttons::WheelReview {
                    key: Some(Slot::named(1, "Default")),
                    power_generation: 0,
                }),
            ),
            dpi(clutch, Trigger::Focus(target, Default::default(), source)),
            dpi(clutch, Trigger::Key(104)),
            dpi(Action::Increase, Trigger::Key(105)),
            dpi(
                Action::OnTheFly,
                Trigger::Wheel(104.into(), Default::default(), 1, 100),
            ),
            dpi(Action::OnTheFly, Trigger::Manual([800; 2], [1000; 2])),
        ] {
            let mut state = Session::default();
            let mut request = Request {
                id: RequestId(1),
                job,
                arrival: None,
            };
            assert_eq!(request.job.profile_pid(), Some(pid));
            if matches!(request.job, Job::Sensitivity(_) | Job::Button(..)) {
                for wrong in [
                    Unit::paired(pid, b"paired"),
                    Unit::new(DOCK, b"unrelated", 1),
                ] {
                    state.arrivals.insert(pid, wrong);
                    request.arrival = Some(wrong);
                    assert!(!state.current_request(&request));
                }
                request.arrival = None;
            }
            state.arrivals.insert(pid, direct);
            assert!(!state.current_request(&request));
            request.arrival = Some(direct);
            assert!(state.current_request(&request));
            let wheel = matches!(
                &request.job,
                Job::Button(..)
                    | Job::Sensitivity(sensitivity::Request {
                        trigger: Trigger::Wheel(..),
                        ..
                    })
            );
            for master in [DOCK, 0xcf] {
                let receiver = Unit::new(master, b"receiver", 1);
                state.radios.insert(pid, master);
                state.arrivals.insert(master, receiver);
                assert!(!state.current_request(&request));
                request.arrival = Some(receiver);
                let focused = matches!(
                    &request.job,
                    Job::LiveButtons(_)
                        | Job::Sensitivity(sensitivity::Request {
                            trigger: Trigger::Focus(..),
                            ..
                        })
                );
                assert_eq!(state.current_request(&request), !wheel && !focused);
                for peer in [[0, 2, 0x5c], [1, 2, 0x5c], [0, 255, 255]] {
                    let [awake, hi, lo] = peer;
                    let mut link = crate::simulation::dock([2, 1, 0, 0xa8, awake, hi, lo]);
                    link.pid = master;
                    state
                        .receiver_slots
                        .insert(master, crate::pairing::Inventory::read(&mut link)?);
                    assert_eq!(
                        state.current_request(&request),
                        !focused && (!wheel || hi == 255)
                    );
                }
                state
                    .arrivals
                    .insert(master, Unit::new(master, b"receiver", 2));
                assert!(!state.current_request(&request));
            }
        }
        Ok(())
    }

    #[test]
    fn local_macro_review_requires_the_same_direct_arrival_after_dispatch() -> Result<()> {
        use crate::{
            catalog::{PRODUCTS, units::Unit},
            product::Profiles,
        };
        let pid = 0x85;
        let old = Unit::new(pid, b"mouse", 1);
        let new = Unit::new(pid, b"mouse", 2);
        let profiles = Profiles::default();
        let plan = side_buttons::Plan::manual(
            &PRODUCTS[&pid],
            &profiles,
            "Default",
            None,
            None,
            &[],
            true,
        )?
        .unwrap();
        let mut request = Request {
            id: RequestId(1),
            job: Job::ActivateButtons(Box::new(side_buttons::Activation::new(
                plan,
                old,
                "Default".into(),
            ))),
            arrival: None,
        };
        let mut state = Session::default();
        state.arrivals.insert(pid, old);
        assert!(!state.current_request(&request));
        request.arrival = Some(old);
        assert!(state.current_request(&request));
        assert!(request.job.ends_clutch(pid));
        assert!(!request.job.ends_clutch(WIRED));
        state.arrivals.insert(pid, new);
        assert!(!state.current_request(&request));
        request.arrival = Some(new);
        assert!(!state.current_request(&request));
        state.radios.insert(pid, DOCK);
        let receiver = Unit::new(DOCK, b"receiver", 1);
        state.arrivals.insert(DOCK, receiver);
        request.arrival = Some(receiver);
        assert!(!state.current_request(&request));
        assert!(matches!(
            aborted(request.job, String::new()),
            Reply::LiveButtons(Err(_))
        ));
        Ok(())
    }

    #[test]
    fn emote_and_system_audio_jobs_keep_the_original_usb_arrival() {
        use crate::catalog::{emote, levels, units::Unit};
        for (pid, job) in [
            (emote::PID, Job::Emote(Some(emote::Animation::default()))),
            (
                0x524,
                Job::SystemAudio(levels::Request {
                    pid: 0x524,
                    flow: levels::Flow::Playback,
                    edit: None,
                }),
            ),
        ] {
            assert_eq!(job.profile_pid(), Some(pid));
            let old = Unit::new(pid, b"same port", 1);
            let new = Unit::new(pid, b"same port", 2);
            let mut state = Session::default();
            let mut request = Request {
                id: RequestId(1),
                job,
                arrival: Some(old),
            };
            assert!(!state.current_request(&request));
            state.arrivals.insert(pid, old);
            assert!(state.current_request(&request));
            state.arrivals.insert(pid, new);
            assert!(!state.current_request(&request));
            request.arrival = None;
            assert!(!state.current_request(&request));
        }
        assert_eq!(Job::Emote(None).profile_pid(), None);
    }

    #[test]
    fn linked_game_presets_cannot_follow_a_replug_or_a_changed_receiver() {
        use crate::catalog::{game_audio, units::Unit};
        let pid = 1383;
        let old = Unit::new(pid, b"headset", 1);
        let new = Unit::new(pid, b"headset", 2);
        let request = |unit| Request {
            id: RequestId(1),
            job: Job::GamePresets([((pid, game_audio::Output), (unit, "Movie".into()))].into()),
            arrival: None,
        };
        let mut state = Session::default();
        state.arrivals.insert(pid, old);
        let queued = request(old);
        assert!(state.current_request(&queued));
        state.arrivals.insert(pid, new);
        assert!(!state.current_request(&queued));
        assert!(state.current_request(&request(new)));
        let receiver = Unit::new(DOCK, b"receiver", 1);
        state.radios.insert(pid, DOCK);
        state.arrivals.insert(DOCK, receiver);
        assert!(!state.current_request(&request(new)));
        assert!(state.current_request(&request(receiver)));
        state.arrivals.remove(&DOCK);
        assert!(!state.current_request(&request(receiver)));
    }

    #[test]
    fn dock_transitions_update_at_full_charge_without_waiting_for_the_next_sample() {
        use std::{cell::Cell, rc::Rc};
        let power = Rc::new(Cell::new((255, 0, 0)));
        let input = power.clone();
        let mut s = Session {
            link: Some(crate::simulation::power_reports(move || input.get())),
            observed_slot: Some(1),
            ..Default::default()
        };
        assert!(matches!(
            s.tick(),
            Some(Reply::Tick(
                Some(100),
                crate::catalog::Charge::Known(false),
                ..
            ))
        ));
        assert!(s.tick().is_none());
        for charging in [true, false] {
            power.set((255, u8::from(charging), u8::from(charging)));
            assert!(
                matches!(s.tick(), Some(Reply::Tick(Some(100), c, ..)) if c.active()==Some(charging))
            );
        }
        power.set((254, 0, 0));
        s.last_power = Some(Instant::now() - POWER_INTERVAL);
        assert!(matches!(
            s.tick(),
            Some(Reply::Tick(
                Some(99),
                crate::catalog::Charge::Known(false),
                ..
            ))
        ));
        power.set((254, 255, 1));
        assert!(matches!(
            s.tick(),
            Some(Reply::Tick(
                Some(99),
                crate::catalog::Charge::Unavailable,
                _,
                _
            ))
        ));
        power.set((254, 1, 1));
        s.last_power = Some(Instant::now() - POWER_INTERVAL);
        assert!(matches!(
            s.tick(),
            Some(Reply::Tick(
                Some(99),
                crate::catalog::Charge::Known(true),
                ..
            ))
        ));
    }

    #[test]
    fn unplugging_is_detected_before_a_full_scan_is_due() {
        let mut s = Session {
            link: Some(crate::simulation::mock(false)),
            last_scan: Some(Instant::now()),
            usb: vec![0xa7, DOCK],
            power: (Some(100), crate::catalog::Charge::Known(true)),
            ..Default::default()
        };
        assert!(!s.needs_scan(&[0xa7, DOCK]));
        assert!(s.needs_scan(&[DOCK]));
        assert!(s.scan_usb(Default::default()).usb.is_empty());
        assert!(s.link.is_none());
        assert_eq!(s.power, (None, crate::catalog::Charge::Unavailable));
        assert!(s.needs_scan(&[DOCK]));
    }
    #[cfg(target_os = "linux")]
    #[test]
    fn raptor_port_change_triggers_a_scan_even_with_the_same_model() {
        let pid = crate::catalog::display::FAST;
        let s = Session {
            raptors: crate::catalog::display::Ports {
                usb: vec!["test-a".into(), "test-b".into()],
                panels: 2,
            },
            last_scan: Some(Instant::now()),
            usb: vec![pid],
            ..Default::default()
        };
        assert!(s.needs_scan(&[pid]));
    }
    #[test]
    fn background_messages_cannot_complete_other_work() {
        let mut pending = Some(RequestId(9));
        for completed in [
            None,
            Some(RequestId(8)),
            Some(RequestId(9)),
            Some(RequestId(9)),
        ] {
            let message = Delivery {
                completed,
                reply: Reply::Error("independent".into()),
                status: None,
                write: None,
            };
            let expected = pending.is_some() && completed == pending;
            assert_eq!(message.finish(&mut pending), expected);
            if completed != Some(RequestId(9)) {
                assert_eq!(pending, Some(RequestId(9)))
            }
        }
        assert_eq!(pending, None);
    }
    #[test]
    fn aborted_profile_reads_complete_the_waiting_review() {
        assert!(matches!(
            reject_for_pairing(Job::Memory(crate::catalog::onboard::Request::Inspect(0xa8))),
            Reply::Memory(0xa8, Err(_))
        ));
        assert!(matches!(
            aborted(Job::Inspect(0xa8), "lost".into()),
            Reply::Controls(0xa8, Err(_))
        ));
    }
    #[test]
    fn pairing_does_not_swallow_requests_or_queue_writes() {
        assert!(matches!(
            reject_for_pairing(Job::Discover),
            Reply::Products(Err(_), true)
        ));
        assert!(matches!(
            reject_for_pairing(Job::PrepareDelete(2)),
            Reply::Error(_)
        ));
        assert!(matches!(
            reject_for_pairing(Job::InspectDock(DOCK)),
            Reply::Dock(Err(_))
        ));
    }
    #[test]
    fn explicit_write_failures_are_distinct_from_read_errors() {
        let mut worker = Worker::start(Default::default());
        let apply = worker
            .submit(Job::Apply(Area::Wheel, Box::default(), vec![]))
            .unwrap();
        let upload = worker
            .submit(Job::Upload(Sequence::default(), None))
            .unwrap();
        let read = worker.submit(Job::ReadKeys(DOCK, BTreeMap::new())).unwrap();
        for expected in [apply, upload, read] {
            let deadline = Instant::now() + Duration::from_secs(3);
            let event = loop {
                let event = worker
                    .rx
                    .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                    .unwrap();
                if event.completed.is_some() {
                    break event;
                }
            };
            assert_eq!(event.completed, Some(expected));
            if expected != read {
                assert!(
                    matches!(event.reply, Reply::WriteFailed(msg) if msg.contains("Connect the mouse first"))
                );
            } else {
                assert!(matches!(event.reply, Reply::Error(_)));
            }
        }
    }
    #[test]
    fn idle_worker_queues_each_acknowledgment_before_waking_the_ui() {
        let (tx, wakes) = channel();
        let mut worker = Worker::start(Wake::new(move || {
            let _ = tx.send(());
        }));
        let a = worker.submit(Job::StopBrowser).unwrap();
        let b = worker.submit(Job::StopPairing).unwrap();
        assert_ne!(a, b);
        for expected in [a, b] {
            let deadline = Instant::now() + Duration::from_secs(3);
            let event = loop {
                wakes
                    .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                    .unwrap();
                let event = worker.rx.try_recv().unwrap();
                if event.completed.is_some() {
                    break event;
                }
            };
            assert_eq!(event.completed, Some(expected));
            assert!(matches!(event.reply, Reply::Acknowledged));
        }
    }
    #[test]
    fn direct_matrix_wait_handles_commands_shutdown_and_past_deadlines() {
        let (tx, rx) = std::sync::mpsc::channel();
        let due = Instant::now();
        tx.send(1).unwrap();
        assert_eq!(wait_for_matrix(&rx, due), Ok(1));
        assert_eq!(wait_for_matrix(&rx, due), Err(RecvTimeoutError::Timeout));
        tx.send(2).unwrap();
        let next = due + Duration::from_secs(1);
        assert_eq!(wait_for_matrix(&rx, next), Ok(2));
        drop(tx);
        assert_eq!(
            wait_for_matrix(&rx, next),
            Err(RecvTimeoutError::Disconnected)
        );
    }

    #[test]
    fn direct_rows_count_transfer_time_once_and_never_catch_up_in_a_burst() {
        let interval = crate::studio::ambient::Rate::new(30).interval();
        let quiet = panel_quiet(interval, true);
        let start = Instant::now();
        let loaded = start + Duration::from_millis(25);
        assert_eq!(next_frame(start, loaded, interval, quiet), start + interval);
        let checked = start + Duration::from_millis(95);
        assert_eq!(
            next_frame(start, checked, interval, quiet),
            checked + interval / 5
        );
        assert_eq!(panel_quiet(interval, false), interval * 4 / 5);
        assert_eq!(panel_quiet(FRAME, true), Duration::from_millis(80));
        assert_eq!(panel_quiet(FRAME * 5, false), Duration::from_millis(80));
    }

    #[test]
    fn animation_cadence_preserves_the_idle_budget_even_after_overruns() {
        let start = Instant::now();
        let quiet = Duration::from_millis(80);
        assert_eq!(
            next_frame(start, start + Duration::from_millis(12), FRAME, quiet),
            start + FRAME
        );
        let loaded = start + Duration::from_millis(72);
        assert_eq!(next_frame(start, loaded, FRAME, quiet), loaded + quiet);
        let overrun = start + Duration::from_millis(281);
        assert_eq!(next_frame(start, overrun, FRAME, quiet), overrun + quiet);
    }
    #[test]
    fn selected_frame_rate_paces_ticks_above_and_below_the_default() {
        use crate::studio::ambient::Rate;
        let start = Instant::now();
        let wake = |fps: u8| {
            let interval = Rate::new(fps).interval();
            let quiet = FRAME.min(interval * 4 / 5);
            // Without a transfer the selected interval is the deadline.
            let idle = next_frame(start, start, interval, quiet) - start;
            // A loaded host waits for its quiet period after the last transfer.
            let loaded = start + Duration::from_millis(50);
            let late = next_frame(start, loaded, interval, quiet) - loaded;
            (idle, late)
        };
        assert_eq!(
            wake(30),
            (
                Duration::from_nanos(33_333_334),
                Duration::from_nanos(33_333_334) * 4 / 5
            )
        );
        assert_eq!(
            wake(15),
            (
                Duration::from_nanos(66_666_667),
                Duration::from_nanos(66_666_667) * 4 / 5
            )
        );
        // At five frames per second the frame interval still dominates a
        // transfer that ends well before it.
        assert_eq!(
            wake(5),
            (Duration::from_millis(200), Duration::from_millis(150))
        );
        // No picker rate is capped at the old ten frames per second.
        let fastest = wake(30).0;
        assert!(fastest < FRAME, "{fastest:?}");
    }
}

#[cfg(test)]
mod preflight_tests;

impl Job {
    fn dedicated_save(&self) -> bool {
        matches!(
            self,
            Self::Edit(..)
                | Self::Apply(..)
                | Self::Assign(..)
                | Self::Activate(..)
                | Self::Tracking(..)
        ) || matches!(self, Self::Switch(ticket) if ticket.mouse)
    }

    // The UI can still own the registration lease when the worker has
    // already observed sleep or a resume. Reject before ending any clutch.
    fn current_power(&self, power: (bool, u64)) -> bool {
        let generation = match self {
            Self::ReviewHeadsetLighting(_, generation) => *generation,
            Self::TestHeadsetColors(review) => review.generation(),
            Self::PlayHeadset { sample, .. } => sample.generation(),
            Self::Sensitivity(r) if !matches!(r.trigger, sensitivity::Trigger::Focus(..)) => {
                r.power_generation
            }
            Self::Indicators(indicators::Command::Start { generation, .. })
            | Self::CameraView { generation, .. }
            | Self::PadShortcut { generation, .. } => *generation,
            Self::Button(_, _, Some(review)) => review.power_generation,
            _ => return true,
        };
        power == (false, generation)
    }

    fn ends_side_buttons(&self, pid: u16) -> bool {
        use crate::catalog::onboard::Request as Memory;
        match self {
            Self::Quit | Self::Pair(..) | Self::Unpair(..) => true,
            Self::Switch(s) => s.pid == pid,
            Self::Memory(r @ (Memory::Store(_) | Memory::Activate(..))) => r.pid() == pid,
            Self::Button(t, Some(_), ..) => t.pid == pid,
            Self::StoreButton(review) => review.target().pid == pid,
            _ => false,
        }
    }
    fn ends_clutch(&self, model: u16) -> bool {
        use crate::catalog::{Control, onboard::Request as Memory};
        // A game can queue a keyboard switch just after its temporary
        // mouse DPI. Compare logical models, even on a shared receiver.
        // Release before switching this mouse through another connection.
        let same = |pid| {
            crate::catalog::PRODUCTS
                .get(&pid)
                .is_none_or(|p| p.model == model)
        };
        match self {
            Self::Quit
            | Self::Sensitivity(_)
            | Self::Pair(..)
            | Self::ConfirmPair(..)
            | Self::Unpair(..) => true,
            Self::Activate(..)
            | Self::Open(_)
            | Self::StoreOnboard(_)
            | Self::Apply(Area::Sensor | Area::All, ..)
            | Self::Edit(_, _, Area::Sensor | Area::All, ..) => model == WIRED,
            Self::Switch(s) if s.mouse => model == WIRED,
            Self::Switch(s) => same(s.pid),
            Self::Memory(r @ (Memory::Store(_) | Memory::Activate(..))) => same(r.pid()),
            Self::LiveButtons(r) => r.focus.is_none() && same(r.plan.pid),
            Self::ActivateButtons(r) => same(r.plan().pid),
            Self::Change(crate::catalog::Change {
                pid,
                control: Control::Dpi { .. } | Control::Stages { .. },
                ..
            }) => same(*pid),
            _ => false,
        }
    }
}
