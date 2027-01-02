//! Serialize all HID operations off the UI thread. Reading a device never arms automation.
use crate::catalog::{
    backlight, ble::headset_lighting, buttons::live as side_buttons, onboard::actuation, scenes,
    sensitivity,
};
use crate::studio::{Group, Output};
use unsynapsed_engine::hotkeys::{DevicePress, HeldKey, PressTime};
mod feedback;
use feedback::Review;
pub const POLLING_STOPPED: &str = "Automatic polling stopped. Check the original profile's rate.";
mod blade;
mod catalog_edits;
mod dedicated;
mod discovery;
mod dispatch;
mod event_loop;
mod frames;
mod game_lights;
use crate::catalog::system::indicators;
use crate::catalog::vent::{PAD, shortcut as pad};
mod lighting_groups;
mod lighting_power;
pub use lighting_power::PAUSED as LIGHTING_PAUSED;
mod lighting_release;
pub use lighting_release::LightingRelease;
mod mouse_input;
#[cfg(any(target_os = "windows", target_os = "macos"))]
use unsynapsed_engine::power_events;
mod receiver;
mod schedule;
mod transitions;
mod updates;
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

/// Keep the power generation observed by the UI with the original key or
/// stand event. A resume can reach the worker before the queued command.
#[derive(Clone, Copy)]
pub struct ShortcutPress {
    pub at: DevicePress,
    pub generation: u64,
}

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
    GlobalBrightness(crate::brightness::Request, ShortcutPress),
    Backlight(backlight::Request, ShortcutPress),
    LightingRule(scenes::adaptive::Request),
    PowerLight(Box<crate::catalog::system::follow::Request>),
    Indicators(indicators::Command),
    Cooling(Box<crate::catalog::system::cooling::session::Request>),
    Fans(Box<crate::catalog::vent::session::Request>),
    PadShortcut {
        action: pad::Request,
        generation: u64,
        at: PressTime,
    },
    Screen(Box<crate::catalog::system::screen::Request>),
    SelectMap(
        u16,
        Slot,
        crate::bindings::keymaps::Action,
        HeldKey,
        ShortcutPress,
    ),
    Panel(u16),
    // Scenes can span multiple physical devices, including receiver children.
    Scene(Group, BTreeMap<u16, crate::catalog::units::Unit>),
    PlayFire(
        crate::catalog::quick_lighting::matrix::still::fire::Review,
        u64,
    ),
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
    GamingGames(bool),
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
    Apply(Area, Box<Profile>, ApplyInputs),
    Upload(Sequence, Option<u16>),
    Import(u16),
    PrepareDelete(u16),
    Delete(Box<DeleteTicket>),
    Quit,
}

/// Inputs captured together with the draft at confirmation. The dock has
/// its own lighting store, independent of the active mouse bank.
#[derive(Default)]
pub struct ApplyInputs {
    pub bank: Option<(u16, Slot)>,
    pub local: Vec<Sequence>,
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
                &mut check,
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
    CoolingStopped(u16, Option<crate::catalog::units::Unit>, String),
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
    // Some editors change a stored bank or open another USB handle.
    // None may fall back to PID-only access, even on a read.
    fn catalog_usb_target(&self) -> Option<u16> {
        match self {
            Self::Backlight(r, _) => Some(r.pid),
            Self::Freyja(r) => Some(r.pid),
            Self::Wheel(pid, _) => Some(*pid),
            Self::Oled(r) => Some(r.pid),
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
            Self::Wheel(pid, _) => Some(*pid),
            Self::Oled(r) => Some(r.pid),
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
            Self::PlayFire(review, _) => Some(review.unit().pid),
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
            // Stored dock lighting has its own USB lifetime even when the
            // paired mouse exposes no readable bank identity.
            Self::Apply(_, p, _) if p.target == Target::Dock => Some(DOCK),
            Self::Apply(_, _, inputs) => inputs.bank.as_ref().map(|(pid, _)| *pid),
            Self::Assign(s, _) => Some(s.pid),
            Self::RestoreKeys(pid, ..) => Some(*pid),
            Self::Indicators(indicators::Command::Start { device, .. }) => Some(device.pid),
            Self::SystemAudio(r) => Some(r.pid),
            Self::Emote(Some(_)) => Some(crate::catalog::emote::PID),
            Self::Freyja(r) => Some(r.pid),
            Self::Fans(r) => Some(r.pid),
            Self::PadShortcut { .. } => Some(PAD),
            Self::Backlight(r, _) => Some(r.pid),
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

pub struct Worker {
    pub chroma: std::sync::Arc<std::sync::OnceLock<crate::chroma::Feed>>,
    // Power events and lighting handoffs wake the worker without a UI job.
    tx: Sender<Message>,
    monitor_dpi: std::sync::Arc<std::sync::atomic::AtomicBool>,
    gaming_watch: GamingWatch,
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
    // The scripted worker uses the same queue and permission defaults.
    // Only start installs listeners or spawns a device thread.
    fn channels() -> (Self, Receiver<Message>, Sender<Delivery>) {
        let (tx, commands) = channel();
        let (replies, rx) = channel();
        let worker = Self {
            tx,
            rx,
            chroma: Default::default(),
            monitor_dpi: Default::default(),
            gaming_watch: Default::default(),
            hybrid_automatic: Default::default(),
            lighting_disabled: Default::default(),
            device_lighting: Default::default(),
            release_pending: Default::default(),
            last_id: 0,
            handle: None,
        };
        (worker, commands, replies)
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
        Job::GlobalBrightness(..) => Reply::GlobalBrightness(crate::brightness::Report {
            errors: vec![reason],
            ..Default::default()
        }),
        Job::Backlight(r, _) => Reply::Backlight(r.pid, Err(reason)),
        Job::ReadSlots(pid) => Reply::Slots(pid, Err(reason)),
        Job::ReadMacroStorage(pid) => Reply::MacroStorage(pid, Err(reason)),
        Job::Switch(_) => Reply::Switched(Err(reason)),
        Job::Scene(..)
        | Job::StartupScene(..)
        | Job::StopScene(..)
        | Job::PlayFire(..)
        | Job::PlayHeadset { .. } => Reply::Scene(Err(reason)),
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
        // An expired press must not interrupt a live clutch, keymap or scene.
        let expired = match &request.job {
            // A stopped sleep rule no longer blocks its keyboard. Check
            // active blackouts below and the listener again before a SET.
            Job::Backlight(_, press) => !press.at.fresh() || power.1 != press.generation,
            Job::SelectMap(.., press) => !press.at.fresh() || power != (false, press.generation),
            // During preparation each output still honors its own blackout.
            // After resume, a queued burst belongs to the previous session.
            Job::GlobalBrightness(_, press) => {
                let preparing = power.0 && press.generation.checked_add(1) == Some(power.1);
                !press.at.fresh() || (!preparing && power.1 != press.generation)
            }
            _ => false,
        };
        let reason = if expired {
            if power.0 && matches!(request.job, Job::Backlight(..)) {
                lighting_power::PAUSED
            } else {
                "The request expired. Confirm again."
            }
        } else if !request.job.current_power(power)
            || matches!(&request.job, Job::Sensitivity(r) if !r.trigger.can_start())
        {
            if matches!(
                request.job,
                Job::ReviewHeadsetLighting(..)
                    | Job::TestHeadsetColors(..)
                    | Job::PlayHeadset { .. }
            ) {
                "Check headset lighting again."
            } else if matches!(request.job, Job::PlayFire(..)) {
                "The request expired. Confirm again."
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
        } else if let Some(reason) = self.mouse_target_error(&request.job) {
            reason
        } else if let Job::Switch(ticket) = &request.job
            && self.extra.stale_switch(ticket)
        {
            profiles::SOURCE_CHANGED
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
        if let Job::PlayFire(review, _) = &request.job {
            let unit = review.unit();
            return request.arrival == Some(unit)
                && self.arrival(unit.pid) == Some(unit)
                && self.usb.iter().filter(|&&id| id == unit.pid).count() == 1
                && !self.radios.contains_key(&unit.pid)
                && !unit.bluetooth;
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
                    Job::Backlight(..) => {
                        backlight::supported(pid)
                            && self.usb.iter().filter(|&&id| id == unit.pid).count() == 1
                    }
                    // Calibration notifications and both OLED interfaces
                    // belong to the direct USB arrival.
                    Job::SampleSurface(_) | Job::Oled(_) => receiver.is_none(),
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
            Job::Apply(_, _, inputs) if inputs.bank.is_some() => false,
            // A direct mouse handle may predate the first inventory. Don't
            // carry its editor to a newly identified mouse or a radio child.
            job if job.dedicated_save()
                || matches!(job, Job::ReadKeys(..) | Job::RestoreKeys(..)) =>
            {
                job.arrival_pid().is_none_or(|pid| {
                    self.link.as_ref().is_some_and(|l| l.pid == pid)
                        && !self.radios.contains_key(&pid)
                        && self.arrival(pid).is_none()
                })
            }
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
                match foreground::polling_active_for(&p.games) {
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
mod delivery_tests;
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
            Self::PlayFire(review, _) => review.generation(),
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
