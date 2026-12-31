//! Shared native workspace for the product layouts. Only the transport layer
//! can opt in to a hardware control. Switching models clears all live reads.
pub(super) mod actuation;
mod analog;
mod camera_defaults;
mod controller;
mod controller_modes;
mod controller_pulse;
mod emote;
mod gamepad_input;
mod hand;
mod magnetic;
mod maps;
pub(super) mod memory;
mod oled;
mod pad_calibration;
mod pod;
mod special;
pub(super) use special::MouseShifts;
mod strokes;
mod surfaces;
mod switchblade;
mod turn;
use crate::catalog::onboard::{inputs, knob};
pub(crate) mod settings;
mod video;
mod wheel;
use super::*;
use crate::{
    catalog::{PRODUCTS, Product, buttons, headset},
    product::{
        Assignment, Input, Profiles, defaults,
        function_row::{self, Row as FunctionRow},
    },
};
pub(super) fn input_location(p: &Product, b: &Input) -> String {
    format!("{} · {}", tr(&b.view), hand::caption(p, b))
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BindingPick {
    Ordinary,
    Mouse(assignment::LocalMouse),
    SoftwareClutch,
    KeepClutch,
    SoftwareFly,
    KeepFly,
}
#[derive(Clone, Copy)]
struct SoftwareSensitivity {
    clutch: bool,
    current_clutch: bool,
    fly: bool,
    current_fly: bool,
}

const WHEEL_LINK: &str = "For one app, use Preview without switching. Choose Scroll left or Scroll right without “(local)”. Save locally and enable this profile in Linked Games.";

fn linked_wheel(target: buttons::Target) -> bool {
    !target.shift
        && matches!(target.id, 9 | 10)
        && PRODUCTS.get(&target.pid).is_some_and(|p| {
            p.family == "Mouse"
                && p.layout().buttons.iter().any(|b| {
                    matches!(b.input.as_str(), "ScrollUp" | "ScrollDown")
                        && buttons::physical(p, &b.input, &b.view) == Some(target.id)
                        && crate::game_keys::assignments::usage(p, b).is_some()
                })
        })
}

// Macro names are user content, even if they match a localized action.
pub(super) fn assignment_text(a: &Assignment, p: &Product) -> String {
    if let Some(name) = &a.name {
        return name.clone();
    }
    // Match the live binding display. Key names are keyboard legends, and
    // an unnamed onboard macro needs a localized fallback label.
    if (matches!(a.binding.kind, ActionKind::Shortcut | ActionKind::TurboKey)
        || a.binding.kind.is_macro())
        && let Ok(report) = a.binding.encode()
    {
        return action_text(&report, |_| tr("Macro").into());
    }
    notice(a.for_product(p))
}

// A dedicated page owns its content. Keep dispatch and the catalog audit
// together so the ordinary card renderer is never used as an empty fallback.
enum DevicePanel {
    Emote,
    SystemAudio,
    Switchblade,
    Hue,
    Dock,
    Room { layout: bool },
    Stand,
    Magnetic(crate::catalog::onboard::actuation::magnetic::Kind),
    Controller(crate::catalog::gamepad::calibration::Spec),
    Mat(&'static crate::catalog::calibration::surfaces::Spec),
    Wheel,
}
impl DevicePanel {
    fn resolve(p: &Product, section: &str) -> Option<Self> {
        use crate::catalog::{
            calibration::surfaces,
            gamepad::calibration as pad,
            onboard::{actuation::magnetic, local::StandInput},
        };
        Some(match section {
            "Lighting" if p.pid == crate::catalog::emote::PID => Self::Emote,
            crate::catalog::levels::SYSTEM_AUDIO if crate::catalog::levels::standalone(p.pid) => {
                Self::SystemAudio
            }
            "Display" if crate::catalog::switchblade::supported(p.pid) => Self::Switchblade,
            "Home" if p.pid == 0x301 => Self::Hue,
            "Customize" if p.pid == crate::pairing::DOCK_PRO => Self::Dock,
            "Lighting" if crate::catalog::room_lights::supported(p.pid) => {
                Self::Room { layout: false }
            }
            "Customized" if p.pid == crate::catalog::room_lights::STRIP => {
                Self::Room { layout: true }
            }
            "Customize" if p.pid == StandInput::PID => Self::Stand,
            "Calibration" => {
                return magnetic::kind(p.pid)
                    .map(Self::Magnetic)
                    .or_else(|| pad::spec(p.pid).map(Self::Controller))
                    .or_else(|| surfaces::spec(p.model).map(Self::Mat));
            }
            "Scrolling" if p.model == NAGA_V2 => Self::Wheel,
            _ => return None,
        })
    }
    fn render(self, app: &mut App, ui: &mut Ui, p: &Product) {
        match self {
            Self::Emote => app.display_emote(ui, p),
            Self::SystemAudio => app.system_audio_panel(ui, p),
            Self::Switchblade => app.switchblade_display(ui, p),
            Self::Hue => app.hue_page(ui),
            Self::Dock => app.dock_pairing_page(ui, p),
            Self::Room { layout } => app.wifi_page(ui, p.pid, layout),
            Self::Stand => app.stand_page(ui),
            Self::Magnetic(kind) => app.magnetic_calibration(ui, p, kind),
            Self::Controller(spec) => app.controller_calibration(ui, p, spec),
            Self::Mat(spec) => app.surface_page(ui, p, spec),
            Self::Wheel => app.haptic_wheel(ui, p),
        }
    }
}

#[derive(Default, Clone, Copy)]
struct SavedLighting {
    brightness: bool,
    effects: bool,
}

// The modal reads a fresh baseline once. A failed read stays failed until
// the user explicitly asks for another read. Reads never schedule a write.
#[derive(Default, Clone, Copy)]
enum ButtonRead {
    #[default]
    Idle,
    Controls,
    Assignment,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Position {
    pub pid: u16,
    section: usize,
    view: usize,
    layer: usize,
    preview: bool,
    edit_locally: bool,
}

#[derive(Default)]
pub(super) struct Page {
    pid: Option<u16>,
    section: usize,
    reveal_setting: Option<(&'static str, &'static str)>,
    view: usize,
    layer: usize,
    editing: Option<usize>,
    pub(super) draft: Assignment,
    depth: Option<strokes::Editor>,
    pub(super) pad: Option<analog::Editor>,
    controller: controller::Palette,
    surfaces: surfaces::Editor,
    calibration: pad_calibration::Editor,
    input_test: gamepad_input::Test,
    mic_check: Option<Box<settings::setup::Check>>,
    #[cfg(windows)]
    loupedeck: Option<Box<settings::loupedeck::Panel>>,
    shortcuts: settings::instructions::Selection,
    report: Option<Box<settings::report::Viewer>>,
    pod_confirm: Option<crate::catalog::ble::pod::Destination>,
    magnetic: magnetic::Editor,
    emote: emote::Editor,
    switchblade: switchblade::Editor,
    pub(super) oled: oled::Editor,
    // A live read may seed a blank assignment exactly once. Late replies may
    // never replace a selected profile, Key Binds request or in-progress edit.
    initial_read: bool,
    live: Option<(buttons::Target, [u8; 7])>,
    button_read: ButtonRead,
    local: settings::Drafts,
    camera_defaults: camera_defaults::State,
    controller_led: Option<crate::catalog::gamepad::lighting::View>,
    controller_pulse: controller_pulse::Panel,
    wheels: wheel::Editor,
    #[cfg(any(windows, target_os = "linux"))]
    video: video::Video,
    pub(super) switches: actuation::Switches,
    pairs: actuation::pairs::Capture,
    saved_lighting: SavedLighting,
    // A sampled Studio picture is a one-off, unlinked hardware gesture.
    still_choice: Option<(String, u32)>,
    profile_name: String,
    keymap_name: String,
    pub(super) preview: bool,
    // Explicit offline editing also works before the first slot has been saved.
    pub(super) edit_locally: bool,
    manage: bool,
    memory: memory::Dialog,
    joystick: Option<crate::catalog::onboard::joystick::State>,
    joystick_mode: Option<u8>,
    turn: Option<crate::catalog::turn::Game>,
    turn_files: super::file_browser::Browser,
    dial_draft: Option<Option<u8>>,
    pub(super) grouped: Option<shortcuts::dials::Mode>,
}
impl Page {
    pub(super) fn switch_input(&self, model: u16) -> Option<crate::model::switches::Button> {
        let p = PRODUCTS.get(&self.pid?).filter(|p| p.model == model)?;
        let input = p.layout().buttons.get(self.editing?)?;
        Some(crate::model::switches::Button::Catalog {
            input: input.id.clone(),
            shift: self.layer == 1,
        })
    }

    pub(super) fn editing_macro_shortcut(&self) -> bool {
        self.pid
            .and_then(|pid| PRODUCTS.get(&pid))
            .is_some_and(|p| {
                self.editing
                    .and_then(|index| p.layout().buttons.get(index))
                    .is_some_and(|input| input.requires_macro_shortcut(p))
            })
    }
    pub(super) fn current_button_binding(&self) -> Option<Binding> {
        self.live
            .and_then(|(_, report)| Binding::from_report(&report))
    }
    pub(super) fn current_button(&self, target: buttons::Target, old: [u8; 7]) -> bool {
        self.live == Some((target, old))
    }
    pub(super) fn invalidate_boss(&mut self) {
        if matches!(
            self.live,
            Some((
                buttons::Target {
                    shift: true,
                    id: 4 | 5,
                    ..
                },
                _
            ))
        ) {
            self.live = None;
        }
    }
    pub(super) fn draft_macro(&self) -> Option<String> {
        self.draft.name.clone()
    }
    pub(super) fn position(&self) -> Option<Position> {
        Some(Position {
            pid: self.pid?,
            section: self.section,
            view: self.view,
            layer: self.layer,
            preview: self.preview,
            edit_locally: self.edit_locally,
        })
    }
    pub(super) fn return_to(&mut self, pos: Position) {
        let p = &PRODUCTS[&pos.pid];
        self.select(p);
        self.switch(pos.section.min(p.tabs().len().saturating_sub(1)));
        self.view = pos.view.min(input_views(p).len().saturating_sub(1));
        self.layer = pos.layer.min(1);
        self.preview = pos.preview;
        self.edit_locally = pos.edit_locally;
        if self.preview {
            self.profile_selected();
        }
    }
    pub(super) fn change_view(&mut self, index: usize, layer: usize) {
        self.view = index;
        self.layer = layer;
    }
    pub(super) fn assigning(&self) -> bool {
        self.editing.is_some()
    }
    pub(super) fn close_assignment(&mut self) {
        self.editing = None;
        self.depth = None;
        self.live = None;
        self.button_read = ButtonRead::Idle;
        self.initial_read = false;
        self.turn = None;
        self.turn_files = Default::default();
        self.dial_draft = None;
        self.grouped = None;
        self.pad = None;
    }
    fn drawer_open(&self, p: &Product) -> bool {
        self.editing
            .and_then(|i| p.layout().buttons.get(i))
            .is_some_and(|input| {
                input.assignment_allowed(p)
                    && (self.layer == 0
                        || inputs::route(p, input).is_none_or(|r| r.local_layers(p.model)))
            })
    }
    pub(super) fn calibrating_switch(&self) -> bool {
        self.magnetic.calibrating()
    }
    pub(super) fn memory_busy(&self) -> bool {
        self.memory.open
    }
    fn start_assignment(&mut self, index: usize) {
        self.editing = Some(index);
        self.depth = None;
        self.initial_read = true;
        self.turn = None;
        self.turn_files = Default::default();
        self.dial_draft = None;
        self.grouped = None;
        self.pad = None;
        self.live = None;
        self.button_read = ButtonRead::Controls;
    }

    fn next_read(&mut self, target: buttons::Target, inspected: bool, unread: bool) -> Option<Job> {
        match std::mem::take(&mut self.button_read) {
            ButtonRead::Controls | ButtonRead::Assignment if inspected => {
                Some(Job::Button(target, None, None))
            }
            ButtonRead::Controls if unread => {
                self.button_read = ButtonRead::Assignment;
                Some(Job::Inspect(target.pid))
            }
            _ => None,
        }
    }
    pub fn scroll_key(&self) -> (Option<u16>, usize, usize) {
        (self.pid, self.section, self.view)
    }
    pub fn opened(&self, pid: u16) -> bool {
        self.pid == Some(pid)
    }
    pub(super) fn forget_button(&mut self, target: buttons::Target) {
        if self.live.is_some_and(|(t, _)| t == target) {
            self.live = None;
        }
    }
    pub fn received(
        &mut self,
        target: buttons::Target,
        result: Result<[u8; 7], String>,
        write: bool,
    ) -> String {
        if self.pid != Some(target.pid) {
            return String::new();
        }
        match result {
            Ok(value) => {
                self.live = Some((target, value));
                if write && crate::catalog::onboard::spec(target.pid).is_some_and(|s| s.slots > 1) {
                    "Live assignment verified. If the old action still plays, check the active slot in Onboard profiles.".into()
                } else if write {
                    "Live assignment verified.".into()
                } else {
                    "Button read from the mouse.".into()
                }
            }
            Err(e) => {
                self.live = None;
                let mut message = if write {
                    format!("Cannot confirm the change. Read the button again. {e}")
                } else {
                    e
                };
                if linked_wheel(target)
                    && message.contains("Cannot distinguish Standard and HyperShift")
                {
                    message.push('\n');
                    message.push_str(WHEEL_LINK);
                }
                message
            }
        }
    }
    fn select(&mut self, p: &Product) {
        if self.pid != Some(p.pid) {
            *self = Self {
                local: std::mem::take(&mut self.local),
                pid: Some(p.pid),
                ..Default::default()
            };
        }
    }
    pub(super) fn forget_profile(&mut self, model: u16, name: &str, active: bool) {
        self.local.forget_profile(model, name);
        if model == NAGA_V2 {
            self.wheels.forget_profile(name);
        }
        if active
            && self
                .pid
                .and_then(|pid| PRODUCTS.get(&pid))
                .is_some_and(|p| p.model == model)
        {
            self.profile_selected();
            self.draft = Assignment::default();
            self.live = None;
            self.profile_name.clear();
        }
    }
    pub(super) fn renamed_profile(&mut self, model: u16, old: &str, new: &str) {
        self.local.rename(model, old, new);
        if self
            .pid
            .and_then(|id| PRODUCTS.get(&id))
            .is_some_and(|p| p.model == model)
        {
            self.wheels.rename(old, new);
        }
    }
    pub(super) fn stop_mic_check(&mut self) {
        self.mic_check = None;
    }
    pub(super) fn stop_previews(&mut self) {
        self.camera_defaults = Default::default();
        self.controller_led = None;
        self.controller_pulse = Default::default();
        self.stop_mic_check();
        #[cfg(windows)]
        {
            self.loupedeck = None;
        }
        self.input_test = Default::default();
        self.calibration.stop();
        #[cfg(any(windows, target_os = "linux"))]
        {
            self.video = Default::default();
        }
    }
    pub(super) fn disconnected(&mut self, pid: u16) {
        if !self.opened(pid) {
            return;
        }
        self.stop_previews();
        self.shortcuts = None;
        self.pod_confirm = None;
        self.report = None;
        self.magnetic = Default::default();
        self.emote = Default::default();
        self.switchblade = Default::default();
        self.oled = Default::default();
        self.invalidate_live();
        self.memory = Default::default();
        self.preview = false;
        self.edit_locally = false;
        self.wheels = Default::default();
        self.joystick = None;
        self.joystick_mode = None;
        self.turn = None;
        self.turn_files = Default::default();
        self.dial_draft = None;
        self.grouped = None;
        self.pad = None;
    }
    pub(super) fn invalidate_live(&mut self) {
        self.pairs.cancel();
        self.switches.invalidate();
        self.live = None;
        self.button_read = ButtonRead::Idle;
    }
    pub(super) fn selected_catalog_profile(&mut self) {
        self.profile_selected();
    }
    fn profile_selected(&mut self) {
        self.input_test = Default::default();
        self.camera_defaults = Default::default();
        self.controller_led = None;
        self.controller_pulse = Default::default();
        self.mic_check = None;
        #[cfg(windows)]
        {
            self.loupedeck = None;
        }
        self.emote = Default::default();
        self.switchblade = Default::default();
        self.oled = Default::default();
        self.surfaces = Default::default();
        self.calibration = Default::default();
        self.shortcuts = None;
        self.pod_confirm = None;
        self.report = None;
        self.magnetic = Default::default();
        self.pairs.cancel();
        self.switches.invalidate();
        self.close_assignment();
        self.saved_lighting = SavedLighting {
            brightness: true,
            effects: true,
        };
        self.wheels.prefer_saved = true;
    }
    fn switch(&mut self, i: usize) {
        self.reveal_setting = None;
        if self.section != i {
            self.controller_led = None;
            self.controller_pulse = Default::default();
            self.mic_check = None;
            #[cfg(windows)]
            {
                self.loupedeck = None;
            }
            self.oled.leave();
            self.input_test = Default::default();
            self.shortcuts = None;
            self.pod_confirm = None;
            self.report = None;
            self.magnetic = Default::default();
        }
        self.section = i;
        self.close_assignment();
        self.manage = false;
    }
}

pub(super) fn input_views(p: &Product) -> Vec<&'static str> {
    let mut views = Vec::new();
    for b in &p.layout().buttons {
        if b.editable(p) && !views.contains(&b.view.as_str()) {
            views.push(b.view.as_str())
        }
    }
    views
}

pub(super) fn oled_keyboard(p: &Product) -> bool {
    p.family == "Keyboard" && crate::catalog::oled::supported(p.pid)
}

// Keep every row of extra keyboard controls centered, including partial rows.
fn keyboard_extra_rect(b: Rect, board_height: f32, extras: usize, index: usize) -> Rect {
    let w = (b.width() - 112.) / 8.;
    let row = index / 8;
    let count = (extras - row * 8).min(8);
    let row_width = w * count as f32 - 5.;
    rect(
        b.min,
        (b.width() - row_width) / 2. + w * (index % 8) as f32,
        board_height + row as f32 * 44.,
        w - 5.,
        38.,
    )
}

// Older catalogs included controls from shared templates. A saved binding
// must remain removable even when there is no longer a clickable callout.
fn unavailable_inputs<'a>(
    p: &Product,
    profiles: &'a Profiles,
) -> Vec<(usize, &'a str, &'a Assignment)> {
    let mut missing = Vec::new();
    for (layer, assignments) in profiles.entries[&profiles.selected].iter().enumerate() {
        for (id, a) in assignments {
            if !p.layout().buttons.iter().any(|b| {
                b.id == *id
                    && (b.layer_editable(p, layer == 1) || function_row::alternate(p, b))
                    && headset::input(p, id).is_none()
            }) {
                missing.push((layer, id.as_str(), a));
            }
        }
    }
    missing
}

fn short_label(label: &str) -> &str {
    match label {
        "Left" => "←",
        "Right" => "→",
        "Up" => "↑",
        "Down" => "↓",
        "Print Screen" | "Prnt Scrn" => "PrtSc",
        "Scroll Lock" => "ScrLk",
        "Page Down" => "PgDn",
        "Page Up" => "PgUp",
        "Num Lock" => "Num",
        "Num Enter" => "Enter",
        "Windows" => "Win",
        "Right Ctrl" => "R Ctrl",
        "Right Alt" => "R Alt",
        "Previous track" => "Prev",
        "Next track" => "Next",
        "Play / pause" => "Play",
        "Mute Volume" => "Mute",
        "Volume Up" => "Vol+",
        "Volume Down" => "Vol−",
        "AI Prompt Master" => "AI",
        "Alt Key" => "Alt",
        "Battery Level" => "Batt",
        "Bluetooth Mode / Profile" => "BT",
        "Bluetooth Profile 1" => "BT 1",
        "Bluetooth Profile 2" => "BT 2",
        "Bluetooth Profile 3" => "BT 3",
        "Command Dial" => "Dial",
        "Cycle keymap" => "Map",
        "Cycle profile" => "Prof",
        "Game Mode" | "Toggle Gaming Mode" => "Game",
        "HyperSpeed Mode" => "2.4G",
        "Keypad" => "Pad",
        "Num Del" | "Delete" => "Del",
        "Open Xbox Game Bar" => "Xbox",
        "Performance Mode" | "Toggle Performance Mode" => "Perf",
        "Screen Lock" => "Lock",
        "Toggle Mic Mute" => "Mic",
        "Toggle Trackpad" => "Trackpad",
        "Insert" => "Ins",
        other => other
            .strip_prefix("Num ")
            .or_else(|| other.strip_prefix("Side button "))
            .unwrap_or(other),
    }
}

fn keycap_line(
    ui: &Ui,
    label: &str,
    width: f32,
    stock: Option<&str>,
    ink: Color32,
) -> std::sync::Arc<Galley> {
    let width = width - 4.;
    // On numbered keypads the number identifies the key. A translated
    // prefix can otherwise fill the entire keycap and hide the number.
    let physical = stock.filter(|raw| *raw == label || notice(raw) == label);
    if let Some(number) = physical.and_then(|raw| raw.strip_prefix("Key "))
        && number.parse::<u16>().is_ok()
    {
        return input_line(ui, number, 12., width, ink);
    }
    let full = input_line(ui, label, 12., width, ink);
    if !full.elided {
        return full;
    }
    // Never substitute a keyboard abbreviation for the user's own macro name.
    // The tooltip always shows the complete action and physical input.
    let small = input_line(ui, label, 10., width, ink);
    if small.elided
        && let Some(raw) = physical
    {
        // The printed legend fits even if the full translated name does not.
        let compact = raw
            .strip_prefix("Dynamic key ")
            .unwrap_or_else(|| short_label(raw));
        let legend = input_line(ui, compact, 10., width, ink);
        // Small thumb switches only have room for an initial on the illustration.
        return match (raw, legend.elided) {
            ("Cycle keymap", true) => input_line(ui, "M", 10., width, ink),
            ("Cycle profile", true) => input_line(ui, "P", 10., width, ink),
            _ => legend,
        };
    }
    small
}
impl App {
    pub(super) fn receive_catalog_button(
        &mut self,
        target: buttons::Target,
        result: Result<[u8; 7], String>,
        write: bool,
        review: Option<Box<buttons::SlotEdit>>,
    ) {
        let saved = write && result.is_ok();
        if result.is_ok() && self.product.opened(target.pid) {
            self.remember_button_review(target);
        }
        self.hardware.message = self.product.received(target, result, write);
        if saved
            && let Some(plan) = review
            && plan.target() == target
        {
            if self.confirmation.is_none() && self.current_button_store(&plan) {
                self.confirmation = Some(Job::StoreButton(plan));
            } else if self.product.opened(target.pid)
                && self.hardware.connected.contains(&target.pid)
            {
                self.hardware.message = format!(
                    "Live change verified. Onboard slot {} had a different assignment. Check the target in Onboard profiles → Review save before replacing it.",
                    plan.slot()
                );
            }
        }
    }

    // Key Binds opens the normal assignment dialog. Only that dialog can
    // save the draft or start a hardware change.
    pub(super) fn open_product_assignment(
        &mut self,
        p: &Product,
        profile: &str,
        index: usize,
        shift: bool,
        draft: Assignment,
    ) -> bool {
        let Some(input) = p.layout().buttons.get(index).filter(|b| {
            self.function_row(p, Some(profile)).editable(p, b, shift)
                && !self.shift_key_at(p, b, shift, Some(profile))
        }) else {
            return false;
        };
        let Some(section) = p.tabs().iter().position(|t| *t == "Customize") else {
            return false;
        };
        let Some(view) = input_views(p).iter().position(|v| *v == input.view) else {
            return false;
        };
        let mut switched = false;
        if let Some(set) = self.library.products.get(&p.model)
            && profile != set.selected
        {
            if !set.entries.contains_key(profile) {
                return false;
            }
            let mut next = self.library.clone();
            next.products.entry(p.model).or_default().selected = profile.to_owned();
            if !self.update_library(next) {
                return false;
            }
            switched = true;
        }
        // The stick settings shortcut uses this same dialog on the
        // current device. Preserve an existing local preview in that case.
        if self.page != Screen::Product || !self.product.opened(p.pid) || switched {
            self.open_product(p.pid);
        }
        if switched {
            self.product.preview = true;
            self.product.profile_selected();
        }
        self.product.switch(section);
        self.product.view = view;
        self.product.layer = usize::from(shift);
        self.desk.navigator = Default::default();
        self.reset_assignment_link();
        self.product.start_assignment(index);
        self.product.draft = draft;
        self.product.initial_read = false;
        true
    }

    pub(super) fn open_performance(&mut self, p: &Product) {
        self.open_product(p.pid);
        // Keyboards may expose their polling control under Customize rather
        // than Performance. Open the actual card, without adding a new tab.
        let tab = if p.native_switching() {
            "Performance"
        } else {
            p.polling_tab().unwrap_or("Performance")
        };
        if self.page == Screen::Product
            && let Some(index) = p.tabs().iter().position(|t| *t == tab)
        {
            self.product.switch(index);
        }
    }

    pub(super) fn open_product(&mut self, pid: u16) {
        if self.defer_assignment(assignment::Leave::Device(pid)) {
            return;
        }
        let Some(p) = PRODUCTS.get(&pid).filter(|p| p.variant != "Shared") else {
            self.go(Screen::Devices);
            return;
        };
        if let Some(screen) = Screen::dedicated(pid) {
            self.go(screen);
            return;
        }
        let from_profiles = self.page == Screen::Profiles;
        let same = self.product.opened(pid);
        if self.page == Screen::Product && !same {
            self.remember_location();
        }
        self.go(Screen::Product);
        self.hardware.select(pid);
        if let Some(pos) = self.desk.positions.get(&pid).copied().filter(|_| !same) {
            self.product.return_to(pos);
        } else {
            self.product.select(p);
        }
        self.product.preview = from_profiles;
        self.product.edit_locally = false;
        if from_profiles {
            self.product.profile_selected();
        }
        self.hardware.queue_read(pid);
    }
    pub(super) fn open_section(&mut self, index: usize) {
        if self.product.section != index
            && !self.defer_assignment(assignment::Leave::Section(index))
        {
            self.remember_location();
            self.product.switch(index);
        }
    }
    fn catalog_profile_selector(&mut self, menu: &mut Ui, p: &Product) {
        let fallback = Profiles::default();
        let profiles = self.library.products.get(&p.model).unwrap_or(&fallback);
        let active = self.linked_catalog_slot(p.pid);
        let mut choice = None;
        let mut preview = false;
        ComboBox::from_id_salt(("profile", p.model))
            .width(229.)
            .truncate()
            .selected_text(if self.live_catalog_profile(p.pid) {
                trf!("{0} · Local", profiles.selected)
            } else if self.catalog_preview(p.pid) {
                trf!("{0} · Preview", profiles.selected)
            } else if let Some(id) = active
                && profiles.onboard.get(&id) == Some(&profiles.selected)
                && crate::catalog::onboard::spec(p.pid).is_some_and(|s| s.controller())
            {
                trf!("{0} · Slot {1}", profiles.selected, id)
            } else {
                profiles.selected.clone()
            })
            .show_ui(menu, |ui| {
                for name in profiles.entries.keys() {
                    let label = match self.catalog_profile_slot(p, name) {
                        Some(id)
                            if Some(id) == active && !self.switching.local.contains_key(&p.pid) =>
                        {
                            trf!("{0}   • Active", name)
                        }
                        Some(id) => trf!("{0}   · Slot {1}", name, id),
                        None if self.switching.local.get(&p.pid) == Some(name) => {
                            trf!("{0}   • Active", name)
                        }
                        None => name.clone(),
                    };
                    if ui
                        .selectable_label(&profiles.selected == name, label)
                        .clicked()
                    {
                        choice = Some(name.clone())
                    }
                }
                if self.hardware.connected.contains(&p.pid)
                    && (!profiles.onboard.is_empty()
                        || crate::game_keys::assignments::linkable(p, p.family == "Mouse"))
                {
                    ui.separator();
                    ui.menu_button(tr("Preview without switching"), |ui| {
                        for name in profiles.entries.keys() {
                            if ui.button(name).clicked() {
                                preview = true;
                                choice = Some(name.clone());
                                ui.close();
                            }
                        }
                    });
                }
            });
        if let Some(name) = choice
            && !self.defer_assignment(assignment::Leave::ProductProfile(
                p.pid,
                name.clone(),
                preview,
            ))
        {
            if preview {
                self.preview_catalog_profile(p, &name);
            } else {
                self.select_catalog_profile(p, &name);
            }
        }
    }

    pub(super) fn manage_product_profiles(&mut self) {
        self.product.manage = true;
        self.product.profile_name.clear();
    }

    pub(super) fn product_header(&mut self, ui: &mut Ui, o: Pos2, p: &Product) {
        self.product.select(p);
        let tabs = p.tabs();
        let overview = tabs.len() - 1;
        // Support and transport details remain reachable through Help.
        // Reserve the main strip for the original device sections.
        let visible = &tabs[..overview.max(1)];
        let labels: Vec<_> = visible
            .iter()
            .map(|t| crate::i18n::uppercase(tr(t)))
            .collect();
        let widths: Vec<_> = labels
            .iter()
            .map(|label| {
                ui.painter()
                    .layout_no_wrap(label.clone(), FontId::proportional(12.), INK)
                    .size()
                    .x
                    .ceil()
            })
            .collect();
        let text_width = widths.iter().sum::<f32>();
        let onboard = memory::available(p);
        let first = if onboard { 355. } else { 315. };
        let available_width = ui.max_rect().width() - first - 128.;
        // Leave at least ten points per side inside the rounded tab, plus
        // four between neighboring buttons. Dense rows use the section menu.
        let pad = ((available_width - text_width) / visible.len() as f32).clamp(24., 34.);
        let full = text_width + pad * visible.len() as f32;
        if full <= available_width + 0.5 {
            let mut x = ((ui.max_rect().width() - full) * 0.5).max(first);
            for (i, (name, w)) in labels.iter().zip(widths).enumerate() {
                let b = rect(o, x, 87., w + pad - 4., 28.);
                if desktop::tab(ui, b, name, self.product.section == i) {
                    self.open_section(i);
                }
                x += w + pad;
            }
        } else {
            let x = (ui.max_rect().width() * 0.5 - 130.).max(first);
            let mut menu = child(ui, rect(o, x, 86., 260., 35.), "more-tabs");
            ComboBox::from_id_salt("section")
                .width(256.)
                .selected_text(
                    RichText::new(crate::i18n::uppercase(tr(tabs[self.product.section])))
                        .color(GREEN),
                )
                .show_ui(&mut menu, |ui| {
                    for (i, &t) in visible.iter().enumerate() {
                        if ui
                            .selectable_label(i == self.product.section, tr(t))
                            .clicked()
                        {
                            self.open_section(i);
                        }
                    }
                });
        }
        if crate::catalog::room_lights::supported(p.pid) || p.pid == 0x301 {
            self.light_header(ui, o, p.pid);
        } else if tabs.len() == 1 && !onboard {
            if link_at(ui, o + vec2(23., 101.), tr("Devices & Modules")) {
                self.go(Screen::Devices);
            }
        } else {
            self.artwork.symbol(ui, "layers", o + vec2(21., 101.), 21.);
            let mut menu = child(ui, rect(o, 43., 86., 231., 33.), "model-profiles");
            let group = profiles::Group::Catalog(p.model);
            if !self.rename_in_selector(&mut menu, group, p.pid) {
                self.catalog_profile_selector(&mut menu, p);
            }
            self.profile_menu_button(ui, o + vec2(295., 101.), group, p.pid);
        }
        if onboard {
            self.artwork.symbol(ui, "memory", o + vec2(333., 101.), 18.);
            if hit(ui, rect(o, 320., 87., 26., 28.), "model-memory")
                .on_hover_text(tr("Onboard profiles"))
                .clicked()
            {
                self.open_catalog_memory(p);
            }
        }
        let edge = o + vec2(ui.max_rect().width(), 101.);
        let online = self.hardware.connected.contains(&p.pid);
        if p.controller_test_only() {
            text(
                ui,
                edge - vec2(24., 0.),
                Align2::RIGHT_CENTER,
                if online && !self.stopped {
                    tr("Connected")
                } else {
                    tr("Offline")
                },
                13.,
                SOFT,
            );
            return;
        }
        let info = hit(
            ui,
            Rect::from_center_size(edge - vec2(19., 0.), Vec2::splat(28.)),
            ("product-overview", p.pid),
        );
        let ink = if self.product.section == overview || info.hovered() {
            GREEN
        } else {
            INK
        };
        ui.painter().circle_filled(edge - vec2(19., 0.), 9.5, ink);
        text(
            ui,
            edge - vec2(19., 0.),
            Align2::CENTER_CENTER,
            "?",
            14.,
            BLACK,
        );
        let tip = if self.product.section == overview && overview != 0 {
            tr("Back to device controls").to_string()
        } else if crate::catalog::switchblade::supported(p.pid) {
            trf!(
                "Device information · {0}\nKeys use local playback. Send images from Display.",
                notice(p.connection_id())
            )
        } else {
            trf!(
                "Device information · {0}\nRefresh checks live settings. A click or slider release updates the active device.",
                self.hardware.connection_info(p)
            )
        };
        if info.on_hover_text(tip).clicked() {
            self.open_section(if self.product.section == overview {
                0
            } else {
                overview
            });
        }
        if crate::catalog::room_lights::supported(p.pid) || p.pid == 0x301 {
            return;
        }
        if !self.stopped
            && let Some(power) = self.hardware.catalog_charge(p.pid)
        {
            Self::draw_charge(ui, edge - vec2(49., 0.), Some(power));
        } else if !online || self.stopped || self.hardware.reading == Some(p.pid) {
            let state = if !online || self.stopped {
                tr("Offline")
            } else {
                tr("Reading…")
            };
            text(
                ui,
                edge - vec2(43., 0.),
                Align2::RIGHT_CENTER,
                state,
                13.,
                SOFT,
            );
        }
    }
    pub(super) fn product_page(&mut self, ui: &mut Ui) {
        let Some(p) = self
            .hardware
            .selected
            .and_then(|id| PRODUCTS.get(&id))
            .filter(|p| !p.dedicated() && p.variant != "Shared")
        else {
            self.go(Screen::Devices);
            return;
        };
        self.product.select(p);
        let section = p.tabs()[self.product.section];
        let mapping = section == "Customize" && p.can_assign();
        ui.push_id((p.pid, section), |ui| {
            if !self.keyboard_mode_ready(ui, p, true) && section != "Overview" {
                return;
            }
            if let Some(panel) = DevicePanel::resolve(p, section) {
                panel.render(self, ui, p);
                return;
            }
            if mapping {
                let old = (self.product.view, self.product.layer);
                let previous = self.product.editing;
                self.product_list(ui.ctx(), p);
                let drawer = self.product.drawer_open(p) || self.desk.buttons.open(p.pid);
                if drawer {
                    let mut area = ui.available_rect_before_wrap();
                    let inset = self.desk.buttons.content_inset(
                        p.pid,
                        ui.ctx().content_rect(),
                        self.product.drawer_open(p),
                    );
                    area.min.x += inset;
                    ui.scope_builder(UiBuilder::new().max_rect(area), |ui| {
                        self.input_layout(ui, p);
                        self.setting_cards(ui, p, section, true);
                    });
                } else {
                    self.input_layout(ui, p);
                }
                if (self.product.view, self.product.layer) != old
                    && previous == self.product.editing
                {
                    if self.defer_assignment(assignment::Leave::View(
                        self.product.view,
                        self.product.layer,
                    )) {
                        self.product.change_view(old.0, old.1);
                    } else {
                        self.close_binding();
                    }
                }
                if drawer {
                    return;
                }
            }
            if section != "Overview" {
                if section == "Actuation"
                    && (crate::catalog::onboard::actuation::supported(p.pid)
                        || crate::game_keys::response::supported(p.pid))
                {
                    self.switch_panel(ui, p, false, false);
                } else if section == "Customize"
                    && (crate::catalog::onboard::actuation::behavior::zones(p.pid)
                        || crate::game_keys::interrupt::supported(p.pid)
                        || crate::catalog::onboard::actuation::modtap::available(p.pid)
                        || crate::catalog::onboard::actuation::priority_on_customize(p.pid))
                    && !self.inline_controller_switches(p)
                {
                    self.switch_panel(ui, p, true, false);
                }
                self.setting_cards(ui, p, section, mapping);
                return;
            }
            ui.add_space(18.);
            let width = ui.available_width();
            ui.horizontal_top(|ui| {
                ui.add_space(22.);
                ui.vertical(|ui| {
                    ui.set_width((width - 80.) / 2.);
                    card(ui, |ui| {
                        let compact = p.controller_test_only();
                        let height = if compact { 122. } else { 246. };
                        let (b, _) = ui.allocate_exact_size(
                            vec2(ui.available_width(), height),
                            Sense::hover(),
                        );
                        if !self.photos.draw(ui, p.model, b.shrink(8.)) {
                            self.artwork.device_symbol(ui, p.family, b.center(), 85.);
                        }
                        ui.add_space(14.);
                        product_heading(ui, p.name);
                        caption(
                            ui,
                            format!("{}  ·  {}", tr(p.family), self.hardware.connection_info(p)),
                        );
                        if compact {
                            ui.add_space(6.);
                            if command(ui, tr("Rescan USB")).clicked() {
                                self.discover();
                            }
                            return;
                        }
                        ui.horizontal_wrapped(|ui| {
                            for q in PRODUCTS
                                .values()
                                .filter(|q| q.model == p.model && q.variant != "Shared")
                            {
                                if ui
                                    .selectable_label(
                                        q.pid == p.pid,
                                        self.hardware.connection_choice(q, "Main"),
                                    )
                                    .clicked()
                                {
                                    self.open_product(q.pid);
                                }
                            }
                        });
                        wireless::compatible_receivers(ui, p.model);
                        if command(ui, tr("Devices & Modules")).clicked() {
                            self.go(Screen::Devices);
                        }
                    });
                });
                ui.add_space(4.);
                ui.vertical(|ui| {
                    ui.set_width((width - 80.) / 2.);
                    if self.hardware.selected != Some(p.pid) {
                        return;
                    }
                    card(ui, |ui| {
                        if !self.hardware.message.is_empty() {
                            ui.label(notice(&self.hardware.message));
                            ui.separator();
                        }
                        self.device_report_button(ui, Some(p.pid));
                        self.product_support(ui, p);
                    });
                });
            });
        });
        // A conditional card can disappear while opening the page. Never
        // scroll the user later in response to a stale catalog search.
        self.product.reveal_setting = None;
        if self.product.pid == Some(p.pid) && self.page == Screen::Product {
            if self.product.memory.open {
                self.show_catalog_memory(ui.ctx(), p);
            } else if self.product.manage {
                self.product_profiles(ui.ctx(), p);
            } else if let Some(i) = self.product.editing
                && self.confirmation.is_none()
            {
                self.edit_input(ui.ctx(), p, &p.layout().buttons[i]);
            }
        }
    }

    fn product_support(&mut self, ui: &mut Ui, p: &Product) {
        self.v3_controller_modes(ui, p, false);
        if p.controller_test_only() {
            heading(ui, tr("Test inputs"));
            self.controller_input_test(ui, p);
            return;
        }
        heading(ui, tr("Device support"));
        if crate::catalog::room_lights::supported(p.pid) {
            self.wifi_support(ui, p.pid);
            return;
        }
        if p.pid == 0x301 {
            self.wifi.hue.launcher(ui);
            return;
        }
        let tabs = p.tabs();
        crate::ui::hardware::connection_guide(ui, p);
        self.controller_connection(ui, p);
        if !p.controller_mode_only() {
            self.restore_overview(ui, p.pid);
        }
        if memory::available(p) {
            let spec = crate::catalog::onboard::MODELS[&p.model];
            let action = if spec.controller() {
                trf!("Up to {0} onboard profiles", spec.slots)
            } else if spec.slots > 1 {
                trf!("{0} onboard profiles", spec.slots)
            } else {
                tr("One onboard profile").to_owned()
            };
            if ui.link(action).clicked() {
                self.open_catalog_memory(p);
            }
        } else if crate::catalog::switchblade::supported(p.pid) {
            caption(
                ui,
                tr(
                    "Use Customize to assign the ten dynamic keys. Display sends key icons and trackpad images over USB. Pictures are saved in your local profile and the display has no read-back.",
                ),
            );
        } else if !p.can_write() && !p.separate_actions().is_empty() {
            let actions = p
                .separate_actions()
                .iter()
                .map(|a| tr(a))
                .collect::<Vec<_>>();
            caption(ui, trf!("Hardware · {0}", actions.join(" · ")));
        } else if tabs.len() == 1 {
            if !crate::catalog::gamepad::input::supported(p.pid) {
                caption(ui, tr("This connection supports identification only."));
            }
        } else if p.controls.iter().any(|c| !c.read_only()) {
            caption(
                ui,
                tr(
                    "Local settings stay on this computer. Live controls update the device on selection or slider release after a successful read.",
                ),
            );
        }
        if crate::catalog::gamepad::input::supported(p.pid) {
            ui.add_space(6.);
            overline(ui, tr("Test inputs"));
            self.controller_input_test(ui, p);
            ui.add_space(10.);
            ui.separator();
        }
        for (i, &section) in tabs.iter().enumerate() {
            if section == "Overview" {
                continue;
            }
            if ui
                .link(RichText::new(tr(section)).underline().color(INK))
                .clicked()
            {
                self.open_section(i);
            }
            if section == "Customize" {
                let a = p
                    .assignment_support()
                    .for_desktop(crate::game_input::device_scoped());
                if a.inputs > 0 {
                    caption(
                        ui,
                        trf!(
                            "{0} assignable inputs · {1} with hardware mapping",
                            a.inputs,
                            a.device
                        ),
                    );
                    let mut paths = Vec::new();
                    for (count, label) in [
                        (a.local, tr("Local playback")),
                        (a.linked, tr("Linked Games")),
                        (a.offline, tr("Edit assignments offline")),
                    ] {
                        if count > 0 {
                            paths.push(format!("{label} ({count})"));
                        }
                    }
                    if !paths.is_empty() {
                        caption(ui, paths.join(" · "));
                    }
                }
            }
            if p.model == NAGA_V2 && section == "Scrolling" {
                caption(
                    ui,
                    if crate::wheel::supports_haptics(p.pid) {
                        tr("Hardware · Haptic stages, custom curves, acceleration and browser mode")
                    } else {
                        tr("Haptic profiles · Use USB or the receiver to apply")
                    },
                );
                continue;
            }
            if section == "Actuation"
                && (crate::catalog::onboard::actuation::supported(p.pid)
                    || crate::game_keys::response::supported(p.pid))
            {
                use crate::catalog::onboard::actuation as table;
                let mut features = vec![tr("Per-key actuation")];
                if table::rapid(p.pid) {
                    features.extend([tr("Rapid Trigger"), tr("Continuous Rapid Trigger")]);
                }
                features.extend(
                    table::priority::FEATURES
                        .into_iter()
                        .filter(|item| item.available(p.pid))
                        .map(|item| tr(item.title())),
                );
                caption(ui, trf!("Hardware · {0}", features.join(" · ")));
            }
            let local = settings::local_count(self, p, section);
            if local > 0 {
                caption(ui, trf!("Local profile settings · {0}", local));
            }
            let names = p
                .controls
                .iter()
                .filter(|c| c.tab_for(p.pid) == section)
                .map(|c| {
                    let label = tr(c.label());
                    if c.read_only() {
                        trf!("{0} (read only)", label)
                    } else {
                        label.to_owned()
                    }
                })
                .collect::<Vec<_>>();
            if !names.is_empty() {
                caption(ui, trf!("Hardware · {0}", names.join(" · ")));
            }
        }
        if p.bluetooth {
            if !p.controls.is_empty() || memory::available(p) {
                self.bluetooth_scan_button(ui);
            }
        } else if !crate::catalog::room_lights::supported(p.pid)
            && command(ui, tr("Rescan USB")).clicked()
        {
            self.discover();
        }
    }

    pub(in crate::ui) fn function_row(&self, p: &Product, name: Option<&str>) -> FunctionRow {
        if !function_row::supported(p.model) {
            return FunctionRow::default();
        }
        let active = self.library.products.get(&p.model);
        let selected = active.map(|s| (s, name.unwrap_or(&s.selected)));
        let live = (!self.product.preview
            && self.hardware.selected == Some(p.pid)
            && selected.is_none_or(|(s, n)| s.selected == n))
        .then(|| {
            self.hardware
                .readings
                .iter()
                .find_map(|(c, old, _)| match (c, old) {
                    (
                        crate::catalog::Control::FunctionRow { .. },
                        Ok(crate::catalog::Value::Toggle(f)),
                    ) => Some(*f),
                    _ => None,
                })
        })
        .flatten();
        FunctionRow::for_profile(p, selected, live)
    }
    fn is_shift_button(&self, p: &Product, key: &Input) -> bool {
        self.shift_key_at(p, key, self.product.layer == 1, None)
    }
    pub(super) fn shift_key_at(
        &self,
        p: &Product,
        key: &Input,
        shift: bool,
        profile: Option<&str>,
    ) -> bool {
        shift
            && self.function_row(p, profile).media(p, key, false).is_none()
            && self
                .library
                .products
                .get(&p.model)
                .and_then(|s| s.entries.get(profile.unwrap_or(&s.selected)))
                .and_then(|layers| layers[0].get(&key.id))
                .map(|a| a.binding.kind)
                .or_else(|| defaults::binding(p.model, &key.id, false).map(|b| b.kind))
                == Some(ActionKind::HyperShift)
    }
    fn input_details(&self, p: &Product, key: &Input) -> (String, bool, &'static str) {
        self.action_at(p, key, self.product.layer == 1, None)
    }
    // Special buttons have a saved local action even when their source is
    // unavailable or paused. Another armed control is no proof of playback.
    fn inactive_special(
        &self,
        p: &Product,
        key: &Input,
        shift: bool,
        profile: Option<&str>,
    ) -> bool {
        matches!(p.family, "Mouse" | "Keyboard" | "Laptop")
            && matches!(inputs::route(p, key), Some(inputs::Route::Special(_)))
            && (self.stopped
                || !self.hardware.connected.contains(&p.pid)
                || self.catalog_preview(p.pid)
                || profile.is_some_and(|name| {
                    self.library
                        .products
                        .get(&p.model)
                        .is_none_or(|s| s.selected != name)
                })
                || self
                    .playback
                    .get(&p.pid)
                    .is_none_or(|s| !s.playing_special(&self.library, &key.id, shift)))
    }
    pub(super) fn action_at(
        &self,
        p: &Product,
        key: &Input,
        shift: bool,
        profile: Option<&str>,
    ) -> (String, bool, &'static str) {
        let row = self.function_row(p, profile);
        if let Some(label) = row.media(p, key, shift) {
            return (tr(label).into(), false, "Multimedia");
        }
        if self.shift_key_at(p, key, shift, profile) {
            return ("Hypershift".into(), false, "Modifier");
        }
        if let Some(c) = self.pending_combo(p.model, &key.id, shift) {
            return (
                trf!("{0} · Review", shortcuts::combined::title(c)),
                true,
                "Keyboard + mouse",
            );
        }
        let active = self.library.products.get(&p.model);
        let layers = active.and_then(|v| v.entries.get(profile.unwrap_or(&v.selected)));
        let layer = layers.map(|v| &v[usize::from(shift)]);
        let dynamic = active
            .filter(|_| !shift)
            .and_then(|s| s.preferences.get(profile.unwrap_or(&s.selected)))
            .and_then(crate::game_keys::depth::Mappings::get);
        let audio = headset::input(p, &key.id);
        let local_layer = shift
            && (crate::product::keymaps::desktop(p.model)
                || crate::game_keys::mouse_ports::physical_only(p, key));
        let local_override = local_layer
            && layers
                .and_then(|v| v[0].get(&key.id))
                .is_some_and(|a| !row.original(p, key, false, a));
        let custom = layer.and_then(|map| map.get(&key.id)).filter(|a| {
            audio.is_none()
                && (local_override
                    || inputs::route(p, key).is_some()
                    || !row.original(p, key, shift, a))
        });
        if shift
            && custom.is_none()
            && (local_layer || inputs::route(p, key).is_some_and(|r| r.local_layers(p.model)))
        {
            // Unassigned keys keep their Standard command while held.
            let (label, _, kind) = self.action_at(p, key, false, profile);
            return (label, false, kind);
        }
        let stroke = dynamic.and_then(|m| m.0.get(&key.id));
        if let Some(a) = custom
            && stroke.is_none()
            && a.binding.kind.is_macro()
            && key.requires_macro_shortcut(p)
        {
            // A local draft has no approved trigger. Keep its name visible
            // without the green highlight used for an active assignment.
            return (trf!("Draft · {0}", assignment_text(a, p)), false, "Macro");
        }
        let changed = custom.is_some() || stroke.is_some();
        let value = if let Some(rule) = stroke {
            format!(
                "{} · {}",
                tr(rule.title()),
                game_keys::labels::summary(rule)
            )
        } else if let Some(s) = audio {
            if s == headset::Setting::Single {
                tr(s.group()).to_owned()
            } else {
                self.hardware
                    .readings
                    .iter()
                    .find_map(|(c, value, _)| {
                        (*c == crate::catalog::Control::Headset(s))
                            .then(|| value.as_ref().ok().map(|v| hardware::control_value(*v)))
                            .flatten()
                    })
                    .unwrap_or_else(|| tr(s.group()).to_owned())
            }
        } else {
            custom.map_or_else(
                || hand::default_action(p, key, shift),
                |a| {
                    self.linked_action(&a.binding)
                        .unwrap_or_else(|| assignment_text(a, p))
                },
            )
        };

        let category = if let Some(rule) = stroke {
            rule.title()
        } else if audio.is_some() {
            "Audio"
        } else if let Some(a) = custom {
            a.binding.kind.label()
        } else {
            "Default"
        };
        (value, changed, category)
    }
    // The Tartarus Pro stick opens the direction chooser on either layer.
    // The group itself can never be bound or imported as a key.
    pub(super) fn opens_input(p: &Product, row: FunctionRow, b: &Input, shift: bool) -> bool {
        row.editable(p, b, shift)
            || shift
                && b.editable(p)
                && inputs::route(p, b) == Some(inputs::Route::StickGroup)
                && crate::product::keymaps::supported(p.model)
    }
    fn product_list_rows(&self, p: &Product) -> Vec<assignment::Row> {
        let mut rows = Vec::new();
        let views = input_views(p);
        let left_handed = self.mouse_left_handed(p);
        for view in &views {
            let count = p
                .layout()
                .buttons
                .iter()
                .filter(|b| b.view == *view)
                .count();
            let label = if views.len() == 1 {
                String::new()
            } else if crate::game_keys::mouse_ports::model(p)
                && *view == crate::game_keys::mouse_ports::SIDE
            {
                trf!("{0} buttons", count)
            } else if view.starts_with("Side view") {
                trf!("{0}-button plate", count)
            } else {
                tr(view).to_owned()
            };
            for (i, key) in p.layout().buttons.iter().enumerate().filter(|(_, b)| {
                b.view == *view
                    && Self::opens_input(p, self.function_row(p, None), b, self.product.layer == 1)
                    && !self.is_shift_button(p, b)
            }) {
                let (output, custom, category) = self.input_details(p, key);
                let inactive =
                    custom && self.inactive_special(p, key, self.product.layer == 1, None);
                rows.push(assignment::Row {
                    key: i,
                    view: label.clone(),
                    input: hand::caption(p, hand::physical(left_handed, &p.layout().buttons, key)),
                    output,
                    category: if inactive {
                        "Local playback · Inactive"
                    } else {
                        category
                    }
                    .into(),
                    custom,
                    inactive,
                });
            }
        }
        rows
    }
    fn product_list(&mut self, ctx: &Context, p: &Product) {
        if !self.desk.buttons.open(p.pid) {
            return;
        }
        let rows = self.product_list_rows(p);
        let (chosen, _) = self.desk.buttons.show(
            ctx,
            p.pid,
            self.product.editing.is_some(),
            self.product.editing,
            &rows,
            None,
        );
        if let Some(i) = chosen
            && self.product.editing != Some(i)
        {
            self.edit_product_button(i);
        }
    }
    pub(super) fn edit_product_button(&mut self, i: usize) {
        if self.defer_assignment(assignment::Leave::Input(i)) {
            return;
        }
        let Some(p) = self.product.pid.and_then(|pid| PRODUCTS.get(&pid)) else {
            return;
        };
        let Some(input) = p.layout().buttons.get(i) else {
            return;
        };
        // Leave single-layer local controls on Standard.
        let shift = self.product.layer == 1
            && inputs::route(p, input).is_none_or(|r| !r.local() || r.local_layers(p.model));
        if !Self::opens_input(p, self.function_row(p, None), input, shift)
            || self.shift_key_at(p, input, shift, None)
        {
            return;
        }
        let Some(view) = input_views(p).iter().position(|v| *v == input.view) else {
            return;
        };
        self.product.change_view(view, usize::from(shift));
        self.catalog_assignment(p, i);
    }
    fn catalog_assignment(&mut self, p: &Product, i: usize) {
        let layer = self
            .library
            .products
            .get(&p.model)
            .map(|v| &v.entries[&v.selected][self.product.layer]);
        let draft = assignment_draft(
            p,
            &p.layout().buttons[i],
            self.product.layer == 1,
            layer,
            self.function_row(p, None),
        );
        self.desk.navigator = Default::default();
        self.reset_assignment_link();
        self.product.start_assignment(i);
        self.product.draft = draft;
        let b = &p.layout().buttons[i];
        if self.product.draft.binding.kind.is_macro() && b.requires_macro_shortcut(p) {
            self.product.initial_read = false;
            self.reopen_macro_picker(
                self.product.draft.name.clone(),
                crate::bindings::playback::Playback::from_binding(&self.product.draft.binding),
            );
        } else if inputs::route(p, b).is_none()
            && !crate::game_keys::assignments::available(p, b)
            && self.reopen_desktop_macro(
                &self.product.draft.binding.clone(),
                self.product.draft.name.clone().as_deref(),
            )
        {
            self.product.initial_read = false;
        }
        if let Some(c) = self
            .pending_combo(p.model, &p.layout().buttons[i].id, self.product.layer == 1)
            .cloned()
        {
            self.product.initial_read = false;
            let keyboard = c.keyboard.clone();
            self.product.draft = Assignment {
                binding: self.review_combo(c).unwrap_or(keyboard),
                name: None,
            };
        }
        if self.product.layer == 0 {
            self.product.pad = analog::saved(&self.library, p, &p.layout().buttons[i]);
            if self.product.pad.is_some() {
                self.product.initial_read = false;
            }
        }
    }
    // Display only confirmed active Gaming Mode, never the configured toggle alone.
    fn gaming_map_keys(&self, p: &Product) -> crate::game_input::blocking::Keys {
        use crate::catalog::{gaming, onboard};
        use crate::game_input::blocking::Keys;
        let mut keys = Keys::default();
        let pid = p.pid;
        if !self.hardware.connected.contains(&pid)
            || self.catalog_preview(pid)
            || self.catalog_inactive(pid, false)
            || self.switching_busy()
        {
            return keys;
        }
        let profiles = self.library.products.get(&p.model);
        let profile = profiles.map_or("Default", |s| s.selected.as_str());
        if let Some(session) = self
            .game_keys
            .blocks
            .as_ref()
            .filter(|s| s.pid == pid && s.profile == profile && s.active())
        {
            // The running software session is authoritative; never merge stale native state.
            return session.keys;
        }
        if gaming::control(p).is_some() {
            let Some(unit) = self.hardware.arrival(pid) else {
                return keys;
            };
            let slot = if onboard::spec(pid).is_some_and(|s| s.slots > 1) {
                let Some(slot) = self.active_catalog_slot(pid) else {
                    return keys;
                };
                Some(slot)
            } else {
                None
            };
            if self.worker.gaming_active(pid, unit, slot) {
                keys.meta = true;
                if let Some(filter) = self.product.switches.gaming_map_filter(pid, slot) {
                    keys.tab |= filter.tab == Some(true);
                    keys.close |= filter.f4 == Some(true);
                    keys.space |= filter.space == Some(true);
                }
            }
        }
        keys
    }
    pub(super) fn product_map(
        &mut self,
        ui: &mut Ui,
        p: &Product,
        pick: Option<&mut assignment::MapPick<'_>>,
    ) -> Option<usize> {
        let views = input_views(p);
        let mut current = pick
            .as_ref()
            .map_or(self.product.view, |v| v.view)
            .min(views.len().saturating_sub(1));
        let view = *views.get(current)?;
        let profile = pick.as_ref().and_then(|v| v.profile);
        let shift = pick.as_ref().map_or(self.product.layer == 1, |v| v.shift);
        let side_key = plates::side_id(p.model, view);
        let diagram = plates::DIAGRAMS
            .get(&side_key.unwrap_or(p.model))
            .filter(|_| side_key.is_some() || view == "Top view");
        let visible = p
            .layout()
            .buttons
            .iter()
            .enumerate()
            .filter(|(_, b)| b.view == view)
            .collect::<Vec<_>>();
        let fixed_thumb =
            crate::game_keys::mouse_ports::model(p) && view == crate::game_keys::mouse_ports::SIDE;
        let grid = fixed_thumb
            || visible.len() > 20
            || (p.family != "Mouse" && visible.iter().filter(|(_, b)| b.x.is_some()).count() >= 10);
        let positioned = |b: &Input| {
            (b.x.is_some() && b.y.is_some() && b.w.is_some() && b.h.is_some())
                || boards::group(p.model, &b.id).is_some()
        };
        let extras = visible.iter().filter(|(_, b)| !positioned(b)).count();
        let keyboard = grid && extras * 2 < visible.len();
        let board_height = if p.family == "Keypad" { 488. } else { 406. };
        let mut missing = 0;
        let left = visible.iter().filter(|(_, b)| b.side == "left").count();
        let max_rows = left.max(visible.len() - left);
        let height = if diagram.is_some() {
            if p.model == 226 { 422. } else { 368. }
        } else if fixed_thumb {
            310.
        } else if keyboard {
            board_height + extras.div_ceil(8) as f32 * 44.
        } else if grid {
            194. + visible.len().div_ceil(12) as f32 * 48.
        } else {
            (max_rows as f32 * 47. + 48.).max(332.)
        };
        let width = ui.available_width();
        let (b, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
        let center = b.center();
        for y in 1..(height / 22.) as usize {
            for x in 1..(width / 22.) as usize {
                let dot = b.min + vec2(x as f32 * 22., y as f32 * 22.);
                let opacity = (1. - ((dot.x - center.x) / (width / 2.)).powi(2)).max(0.);
                ui.painter().circle_filled(
                    dot,
                    0.95,
                    Color32::from_gray(37 + (opacity * 24.) as u8),
                );
            }
        }
        let top_origin = b.center_top() + vec2(0., 20.);
        let photo = if let Some(view) = diagram {
            view.bounds(top_origin)
        } else if grid {
            Rect::from_center_size(b.center_top() + vec2(0., 91.), vec2(690., 155.))
        } else {
            Rect::from_center_size(center, vec2(278., 258.))
        };
        if let Some(view) = diagram {
            for key in &view.underlay {
                view.labels[key].draw(ui, top_origin, EDGE);
            }
        }
        let drawn = if let Some(id) = side_key {
            self.sides.draw(ui, id, photo)
        } else {
            diagram.is_some()
                && plates::draw_top(
                    ui,
                    &self.artwork,
                    &mut self.tops,
                    p.model,
                    top_origin,
                    self.hardware.plates.get(&p.pid).copied(),
                )
        };
        if !fixed_thumb && !keyboard && !drawn && !self.photos.draw(ui, p.model, photo) {
            self.artwork.symbol(ui, "usb", photo.center(), 90.);
        }
        let mut bounds = b.with_max_y(b.top() + board_height).shrink2(vec2(20., 8.));
        if pick.is_none()
            && keyboard
            && self.product.shows_controller(p.pid)
            && !self.desk.buttons.open(p.pid)
        {
            self.product
                .controller
                .layout(ui, p, &self.library, &mut self.boards, &mut bounds);
        }
        let mut board = keyboard
            .then(|| boards::Board::illustrated(ui, p.model, bounds, &visible, &mut self.boards));
        let drop = board
            .as_ref()
            .filter(|_| pick.is_none())
            .map(|b| self.controller_drop(ui, p, b))
            .unwrap_or_default();
        let image_id = side_key.unwrap_or(p.model);
        let images = if side_key.is_some() {
            &self.sides
        } else {
            &self.tops
        };
        let panel = (drawn && diagram.is_some() && images.has_regions(image_id))
            .then(|| regions::Surface::new(ui, photo, image_id));
        let mut rows = [0, 0];
        let left_handed = self.mouse_left_handed(p);
        let mut picked = None;
        let gaming_keys = if keyboard && pick.is_none() {
            self.gaming_map_keys(p)
        } else {
            Default::default()
        };
        for (n, (i, key)) in visible.iter().enumerate() {
            if let Some(keys) = &mut board
                && let Some(group) = boards::group(p.model, &key.id).filter(|g| g.multi())
            {
                if key.id == group.inputs[0]
                    && let Some(index) = group.select(ui, keys, *i, p, self, (shift, profile))
                {
                    picked = Some(index);
                }
                continue;
            }
            let (value, changed, _) = self.action_at(p, key, shift, profile);
            let inactive = changed && self.inactive_special(p, key, shift, profile);
            let highlight = changed && !inactive;
            let physical = hand::physical(left_handed, &p.layout().buttons, key);
            let group = diagram.and_then(|d| d.groups.get(&physical.id));
            let callout = diagram.and_then(|d| d.labels.get(group.unwrap_or(&physical.id)));
            let side = usize::from(group.map_or_else(
                || callout.map_or(physical.side != "left", |c| c.right()),
                |g| g != "left",
            ));
            let direction = if side == 1 { 1. } else { -1. };
            let anchor = callout.map(|c| top_origin + c.end());
            let (r, point) = if keyboard && !positioned(key) {
                let r = keyboard_extra_rect(b, board_height, extras, missing);
                missing += 1;
                (r, r.center())
            } else if let Some(keys) = &board {
                let r = keys.bounds(*i);
                (r, r.center())
            } else if fixed_thumb {
                // Front of the mouse up. The Hex has a ring around a rest
                // with 2 at the front and 5 at the back. On the 12-button
                // pad the first row is 1, 2, 3 and the last is 10, 11, 12.
                let pitch = ((width - 32.) / 3.).clamp(22., 166.);
                let offset = if visible.len() == 6 {
                    let row = if n < 3 { -1. } else { 1. };
                    row * if n % 3 == 1 { 100. } else { 44. }
                } else {
                    ((n / 3) as f32 - 1.5) * 66.
                };
                let point = center + vec2(((n % 3) as f32 - 1.) * pitch, offset);
                (Rect::from_center_size(point, vec2(pitch - 6., 60.)), point)
            } else if grid {
                let w = (width - 112.) / 12.;
                let r = rect(
                    b.min,
                    56. + w * (n % 12) as f32,
                    184. + (n / 12) as f32 * 48.,
                    w - 5.,
                    42.,
                );
                (r, r.center())
            } else if let Some(diagram) = diagram {
                let point = if let Some(line) = callout {
                    let mut start = line.start();
                    if let Some(group) = group {
                        // Several gestures share one physical control. Stack
                        // the labels alongside their single connector.
                        let groups = &diagram.groups;
                        let controls = visible
                            .iter()
                            .filter(|(_, b)| groups.get(&b.id) == Some(group));
                        let count = controls.clone().count();
                        let row = controls.map(|(j, _)| j).take_while(|j| *j != i).count();
                        if group == "bottom" {
                            start = vec2(50., 266.);
                        }
                        start.y += (row as f32 - (count - 1) as f32 / 2.) * 46.;
                    }
                    top_origin + start
                } else {
                    let row = rows[side];
                    rows[side] += 1;
                    // One mouse has a profile action without a physical endpoint.
                    let y = if side_key.is_none() {
                        316.
                    } else {
                        16. + row as f32 * 50.
                    };
                    top_origin + vec2(direction * 135., y)
                };
                (
                    Rect::from_center_size(point + vec2(direction * 174., 0.), vec2(380., 38.)),
                    point,
                )
            } else {
                let count = if side == 0 {
                    left
                } else {
                    visible.len() - left
                };
                let y = center.y + (rows[side] as f32 - (count - 1) as f32 / 2.) * 47.;
                rows[side] += 1;
                let point = pos2(center.x + direction * 191., y);
                let r = Rect::from_center_size(point + vec2(direction * 187., 0.), vec2(418., 38.));
                (r, point)
            };
            let r = r.intersect(b);
            let function_row = self.function_row(p, profile);
            let is_shift = self.shift_key_at(p, key, shift, profile);
            let enabled = !is_shift
                && if pick.is_some() {
                    function_row.can_bind(p, key, shift)
                } else {
                    Self::opens_input(p, function_row, key, shift)
                };
            let physical_name = hand::caption(p, physical);
            let underside = hand::profile_switch(p, physical);
            let control = if underside {
                physical_name.clone()
            } else {
                format!("{}   ·   {}", physical_name, key.input)
            };
            let saved;
            let detail = if is_shift {
                tr("This button activates Hypershift.")
            } else if !enabled {
                tr("Fixed input")
            } else if inactive {
                saved = trf!("Saved, inactive · {0}", &value);
                saved.as_str()
            } else {
                value.as_str()
            };
            let tooltip = format!("{control}\n{detail}");
            let blocked = gaming_map_blocked(&physical.id, gaming_keys);
            let shaped = keyboard && positioned(key);
            let highlighted = pick.as_ref().map_or_else(
                || {
                    drop.highlight == Some(*i)
                        || self.product.editing == Some(*i)
                        || self.desk.buttons.highlights(p.pid, *i)
                },
                |v| v.focus == Some(*i),
            );
            let (mut hover, mut plate_click) = if let Some(keys) = board.as_mut().filter(|_| shaped)
            {
                keys.draw_key_status(ui, *i, enabled, highlight, tooltip, (highlighted, blocked))
            } else {
                let response = if enabled {
                    hit(ui, r, ("key", i))
                } else {
                    ui.interact(r, ui.id().with(("key", i)), Sense::hover())
                }
                .on_hover_text(tooltip);
                (
                    (response.hovered() || highlighted) && enabled,
                    response.clicked(),
                )
            };
            if let Some(surface) = &panel
                && let Some(polygon) = images.hotspot(image_id, &physical.id, photo)
            {
                let (hot, clicked) =
                    surface.paint_cap(ui, polygon, enabled, highlight, hover, || {
                        format!("{physical_name}  ·  {detail}")
                    });
                hover = hot;
                plate_click |= clicked;
            } else if let Some(at) = anchor
                && group.is_none()
                && enabled
            {
                let cap = hit(ui, Rect::from_center_size(at, Vec2::splat(15.)), ("top", i));
                hover |= cap.hovered();
                plate_click |= cap
                    .on_hover_text(format!("{physical_name}  ·  {detail}"))
                    .clicked();
            }
            hover |= highlighted;
            let col = if blocked {
                Color32::LIGHT_RED
            } else if !enabled {
                EDGE
            } else if highlight || hover {
                GREEN
            } else {
                INK
            };
            if grid {
                if !shaped {
                    ui.painter().rect_filled(
                        r,
                        3,
                        if blocked {
                            Color32::from_rgb(85, 25, 25)
                        } else if highlight {
                            SELECTED
                        } else {
                            PANEL
                        },
                    );
                    border(
                        ui,
                        r,
                        3,
                        if blocked {
                            Color32::LIGHT_RED
                        } else if hover {
                            GREEN
                        } else {
                            EDGE
                        },
                    );
                }
                if !shaped || board.as_ref().is_some_and(boards::Board::labels) {
                    let mut point = point;
                    if fixed_thumb {
                        text(
                            ui,
                            point - vec2(0., 12.),
                            Align2::CENTER_CENTER,
                            (n + 1).to_string(),
                            15.,
                            col,
                        );
                        point.y += 11.;
                    }
                    let galley = keycap_line(
                        ui,
                        &value,
                        r.width(),
                        (!changed).then_some(key.label.as_str()),
                        col,
                    );
                    ui.painter()
                        .with_clip_rect(ui.clip_rect().intersect(r.shrink(1.)))
                        .galley(point - galley.size() * 0.5, galley, col);
                }
            } else {
                if let Some(line) = callout {
                    let ink = if !enabled {
                        Color32::from_gray(47)
                    } else if hover {
                        GREEN
                    } else {
                        EDGE
                    };
                    let view = diagram.unwrap();
                    let first = group.is_none_or(|g| {
                        visible
                            .iter()
                            .find(|(_, b)| view.groups.get(&b.id) == Some(g))
                            .is_some_and(|(index, _)| index == i)
                    });
                    if hover || (first && !view.underlay.contains(&key.id)) {
                        line.draw(ui, top_origin, ink);
                        if group.is_some_and(|g| g == "bottom") {
                            border(ui, rect(top_origin, -43.5, 245., 87., 43.), 8, ink);
                        }
                    }
                } else {
                    let (fill, outline) = customize::keycap_overlay(highlight, hover);
                    ui.painter()
                        .circle(point, 15., PANEL, Stroke::new(1., EDGE));
                    ui.painter().circle(point, 15., fill, outline);
                    let numeral = key
                        .label
                        .strip_prefix("Side button ")
                        .or_else(|| key.label.strip_prefix("Mouse button "))
                        .map(str::to_owned)
                        .unwrap_or_else(|| (n + 1).to_string());
                    text(ui, point, Align2::CENTER_CENTER, numeral, 12., col);
                }
                let align = if side == 0 {
                    Align2::RIGHT_CENTER
                } else {
                    Align2::LEFT_CENTER
                };
                let label = point + vec2(direction * 37., 0.);
                let paint = ui.painter().with_clip_rect(r.intersect(ui.clip_rect()));
                let width = if side == 0 {
                    label.x - r.left()
                } else {
                    r.right() - label.x
                };
                let draw = |dy, title: &str, size, ink| {
                    let line = input_line(ui, title, size, width - 4., ink);
                    let bounds = align.anchor_size(label + vec2(0., dy), line.size());
                    paint.galley(bounds.min, line, ink);
                };
                let subtitle = changed || underside;
                draw(if subtitle { -8. } else { 0. }, &value, 14., col);
                if inactive {
                    draw(
                        10.,
                        &format!("{physical_name} · {}", tr("inactive")),
                        11.,
                        SOFT,
                    );
                } else if subtitle {
                    draw(10., &physical_name, 11., SOFT);
                }
            }
            if plate_click && enabled {
                picked = Some(*i);
            }
        }
        if pick.is_none() {
            if let Some((idx, c)) = drop
                .target
                .or_else(|| picked.zip(self.product.controller.selected))
            {
                self.assign_control(p, idx, c);
            } else if let Some(i) = picked
                && self.product.editing != Some(i)
            {
                self.edit_product_button(i);
            }
        }
        if p.model == NAGA_V2 && views.len() > 1 {
            let (strip, _) = ui.allocate_exact_size(vec2(width, 54.), Sense::hover());
            for (i, &name) in views.iter().enumerate() {
                let center =
                    strip.center() + vec2(60. * (i as f32 - (views.len() - 1) as f32 / 2.), 0.);
                let thumb = Rect::from_center_size(center, Vec2::splat(50.));
                let n = p
                    .layout()
                    .buttons
                    .iter()
                    .filter(|key| key.view == name)
                    .count();
                let side = plates::side_id(p.model, name);
                let resp = hit(ui, thumb, ("side-view", p.model, i));
                if let Some(id) = side {
                    if !self.sides.draw(ui, id, thumb.shrink(3.)) {
                        text(ui, center, Align2::CENTER_CENTER, n, 14., INK);
                    }
                } else {
                    self.artwork.draw(ui, "v2", thumb.shrink2(vec2(9., 3.)));
                }
                plates::thumbnail_border(ui, thumb, current == i || resp.hovered());
                if side.is_some()
                    && self
                        .hardware
                        .plates
                        .get(&p.pid)
                        .is_some_and(|&count| usize::from(count) == n)
                {
                    plates::attached(ui, thumb.right_bottom() - vec2(13., 13.));
                }
                if resp
                    .on_hover_text(if side.is_some() {
                        trf!("{0}-button plate", n)
                    } else {
                        tr(name).to_owned()
                    })
                    .clicked()
                {
                    current = i;
                }
            }
        } else if views.len() > 1 {
            ui.horizontal_wrapped(|ui| {
                ui.add_space(((width - views.len() as f32 * 124.) * 0.5).max(20.));
                for (i, &name) in views.iter().enumerate() {
                    let label = if name.starts_with("Side view") {
                        trf!(
                            "{0} buttons",
                            p.layout()
                                .buttons
                                .iter()
                                .filter(|key| key.view == name)
                                .count()
                        )
                    } else {
                        tr(name).to_owned()
                    };
                    let active = matches!(p.model, 0x67 | 0x8f)
                        && name.starts_with("Side view")
                        && self.hardware.plates.get(&p.pid).is_some_and(|n| {
                            usize::from(*n)
                                == p.layout().buttons.iter().filter(|k| k.view == name).count()
                        });
                    let resp = ui.selectable_label(current == i, label);
                    if active {
                        plates::attached(ui, resp.rect.right_top() + vec2(3., 1.));
                    }
                    if resp.clicked() {
                        current = i;
                    }
                }
            });
        }
        if let Some(s) = pick {
            s.view = current;
        } else {
            self.product.view = current;
        }
        picked
    }
    fn input_layout(&mut self, ui: &mut Ui, p: &Product) {
        let width = ui.available_width();
        crate::ui::hardware::connection_guide(ui, p);
        #[cfg(windows)]
        self.windows_support_row(ui, p);
        if crate::catalog::switchblade::supported(p.pid) {
            self.dynamic_keys(ui, p);
        } else {
            self.product_map(ui, p, None);
        }
        self.local_activation(ui, p);
        if crate::game_keys::mouse_ports::model(p)
            && (crate::game_keys::mouse_ports::dock(p.pid)
                || input_views(p).get(self.product.view)
                    == Some(&crate::game_keys::mouse_ports::SIDE))
        {
            Self::physical_button_notice(ui, p.pid);
        }
        let (s, _) = ui.allocate_exact_size(vec2(width, 46.), Sense::hover());
        let layers = function_row::supported(p.model)
            || p.layout().buttons.iter().any(|b| b.layer_editable(p, true));
        self.controller_button(
            ui,
            p,
            s.center() - vec2(if layers { 188. } else { 48. }, 0.),
        );
        self.desk.buttons.control(
            ui,
            p.pid,
            Rect::from_center_size(
                s.center() - vec2(if layers { 140. } else { 0. }, 0.),
                vec2(38., 27.),
            ),
        );
        if !layers {
            self.product.layer = 0;
        } else {
            segments(
                ui,
                Rect::from_center_size(s.center(), vec2(209., 36.)),
                "button-layers",
                &[tr("Standard"), "Hypershift"],
                &mut self.product.layer,
            );
        }
        if crate::product::keymaps::supported(p.model)
            || controller::available(p)
            || controller::travel_needs_usb(p)
            || (!oled_keyboard(p) && self.playback.contains_key(&p.pid))
        {
            let full = self.settings_page_width(p, "Customize", ui.available_width());
            centered_card_grid(ui, full, |ui| {
                self.map_bar(ui, p);
                self.controller_connection_hint(ui, p);
                if !oled_keyboard(p) && self.playback.contains_key(&p.pid) {
                    self.special_inputs(ui, p);
                }
            });
        }
    }

    fn local_activation(&mut self, ui: &mut Ui, p: &Product) {
        if !buttons::live::Plan::available(p)
            || !self.hardware.connected.contains(&p.pid)
            || self.stopped
        {
            return;
        }
        let Some(set) = self.library.products.get(&p.model) else {
            return;
        };
        // The normal selector activates saved slots. Such profiles cannot
        // resume as local overlays on the next launch.
        if set.onboard.values().any(|name| name == &set.selected)
            || !set
                .entries
                .get(&set.selected)
                .is_some_and(|layers| layers.iter().any(|a| !a.is_empty()))
        {
            return;
        }
        let name = set.selected.clone();
        // Build the exact review only while the menu is open. Ordinary
        // rendering and importing a profile must never activate its inputs.
        ui.vertical_centered(|ui| {
            ui.menu_button(tr("Activate local assignments…"), |ui| {
                ui.set_max_width(396.);
                ui.label(RichText::new(&name).strong());
                let plan = match self.manual_plan(p, &name) {
                    Ok(Some(plan)) if plan.key_count() != 0 => plan,
                    Ok(_) => {
                        caption(ui, tr("No supported assignments for this connection and attached plate."));
                        return;
                    }
                    Err(e) => {
                        caption(ui, notice(format!("{e:#}")));
                        return;
                    }
                };
                caption(ui, if self.activation_unit(&plan).is_some() {
                    tr("Activate these settings and remember them on this computer. You’ll be asked before uploading any missing macros.")
                } else {
                    tr("Use the listed settings on this device and remember them on this computer. Onboard slots stay unchanged. Any macros must already match copies on the device.")
                });
                ScrollArea::vertical().max_height(210.).show(ui, |ui| {
                    for label in plan.review_labels() {
                        ui.label(game_keys::labels::assignment(&label));
                    }
                    if let Some([x, y]) = plan.dpi {
                        ui.label(trf!("DPI   {0} × {1}", x, y));
                    }
                });
                let ready = self.pending.is_none() && !self.assignment_pending() && !self.switching_busy() && !self.foreground_inputs(p.pid);
                if primary(ui, tr("Activate locally"), ready) {
                    ui.close();
                    self.activate_catalog_inputs(plan);
                }
            });
        });
    }

    fn product_profiles(&mut self, ctx: &Context, p: &Product) {
        let m = Modal::new(Id::new("model-profiles-dialog")).show(ctx, |ui| {
            ui.set_width(430.);
            heading(ui, tr("Local profiles"));
            let existing = self.library.products.get(&p.model).cloned().unwrap_or_default();
            ui.label(format!("{}   ·   {}", p.name, existing.selected));
            ui.add(
                TextEdit::singleline(&mut self.product.profile_name)
                    .hint_text(tr("Profile name"))
                    .char_limit(80)
                    .desired_width(416.),
            );
            let name = self.product.profile_name.trim().to_owned();
            let can = !name.is_empty() && !existing.entries.contains_key(&name);
            ui.horizontal(|ui| {
                use profiles::names::Action;
                for (label, action) in [(tr("New"), Action::New), (tr("Duplicate"), Action::Duplicate), (tr("Rename"), Action::Rename)] {
                    if ui.add_enabled(can && self.pending.is_none(),Button::new(label)).clicked() && self.save_profile_edits() {
                        match self.save_profile_name(profiles::Group::Catalog(p.model), action, &existing.selected, &name, Some(p.pid)) {
                            Ok(()) => self.product.manage = false,
                            Err(e) => self.info(format!("{e:#}")),
                        }
                    }
                }
                if self.library.products.contains_key(&p.model) && command(ui, tr("Remove")).clicked() {
                    self.product.manage = false;
                    self.profile_removal = Some((profiles::Group::Catalog(p.model), existing.selected.clone()));
                }
            });
            ui.separator();
            caption(
                ui,
                tr("Button assignments follow this model across connections. Hardware settings are saved per connection."),
            );
            let missing = unavailable_inputs(p, &existing);
            if !missing.is_empty() {
                ui.separator();
                ui.label(tr("Assignments from an older layout"));
                caption(ui, tr("These controls are unavailable. Clearing an assignment keeps the macro and leaves the device unchanged."));
                ScrollArea::vertical().max_height(150.).show(ui, |ui| {
                    for (layer, id, assignment) in missing {
                        let name = if layer == 0 { tr("Standard") } else { "Hypershift" };
                        ui.horizontal_wrapped(|ui| {
                            if ui.button(tr("Clear")).clicked() {
                                let mut next = self.library.clone();
                                if let Some(current) = next.products.get_mut(&p.model)
                                    && let Some(layers) = current.entries.get_mut(&existing.selected)
                                    && layers[layer].get(id) == Some(assignment)
                                {
                                    layers[layer].remove(id);
                                    self.update_library(next);
                                }
                            }
                            ui.label(format!("{name} · {id} → {}", assignment_text(assignment, p)));
                        });
                    }
                });
            }
            ui.horizontal_wrapped(|ui| {
                if self.profile_file_buttons(ui, Some(p.pid)) {
                    self.product.manage = false;
                }
            });
            if crate::synapse::profiles::can_import(p) && command(ui, tr("Import Razer profiles")).clicked() {
                self.product.manage = false;
                self.import_source(imports::Source::Product(p.pid));
            }
            command(ui, tr("Close")).clicked()
        });
        if m.inner || m.should_close() {
            self.product.manage = false;
        }
    }

    fn pulse_input(p: &Product, input: &Input, route: Option<inputs::Route>) -> bool {
        route.is_some_and(inputs::Route::pulse)
            || crate::game_keys::assignments::momentary(p, input)
            || matches!(input.input.as_str(), "ScrollUp" | "ScrollDown")
    }

    fn layer_kinds(
        p: &Product,
        input: &Input,
        route: Option<inputs::Route>,
        shift: bool,
    ) -> Vec<ActionKind> {
        let mut kinds = Self::assignment_kinds(p, input, route);
        if shift
            && (route.is_some()
                || crate::game_keys::assignments::available(p, input)
                || crate::product::keymaps::desktop(p.model))
        {
            kinds.retain(|k| !matches!(k, ActionKind::HyperShift | ActionKind::LocalKeymap));
        }
        kinds
    }

    fn assignment_kinds(
        p: &Product,
        input: &Input,
        route: Option<inputs::Route>,
    ) -> Vec<ActionKind> {
        use ActionKind::*;
        let spec = crate::catalog::onboard::MODELS.get(&p.model);
        let mouse = p.family == "Mouse";
        let host = route.is_none() && crate::game_keys::assignments::available(p, input);
        let stored = |feature: &str| spec.is_none_or(|s| s.feature(feature));
        let local = route.is_some();
        let pulse = Self::pulse_input(p, input, route);
        [
            Shortcut,
            Mouse,
            LocalKeymap,
            Perfect180,
            Controller,
            Dpi,
            DpiClutch,
            ScrollStage,
            WheelMode,
            HyperShift,
            MacroRepeat,
            Profile,
            ProfileSlot,
            Media,
            DoubleClick,
            TurboKey,
            TurboMouse,
            Disabled,
        ]
        .into_iter()
        .filter(|&kind| {
            if kind.is_turbo() && pulse {
                return false;
            }
            if host && !defaults::menu(p.model, &input.id).is_some_and(|menu| menu.offers(kind)) {
                return false;
            }
            if local || host {
                return kind == LocalKeymap && crate::product::keymaps::supported(p.model)
                    || !pulse
                        && kind == HyperShift
                        && (host || route.is_some_and(|r| r.local_modifier(p.model)))
                    || matches!(
                        kind,
                        Shortcut | Mouse | Media | DoubleClick | MacroRepeat | Disabled
                    )
                    || kind.is_turbo();
            }
            if !defaults::menu(p.model, &input.id).is_some_and(|menu| {
                menu.offers(kind)
                    || (menu.has("APP_SPECIFIC") && matches!(kind, Profile | ProfileSlot))
            }) {
                return false;
            }
            match kind {
                Perfect180 => crate::catalog::turn::eligible(p, &input.id, false),
                Controller => defaults::controller_name(p, 32).is_some(),
                Dpi => mouse,
                DpiClutch => {
                    spec.is_some_and(|s| s.feature("DPI_Clutch"))
                        && p.controls
                            .iter()
                            .any(|c| matches!(c, crate::catalog::Control::Dpi { .. }))
                }
                ScrollStage => !defaults::stage_options(p).is_empty(),
                WheelMode => defaults::has_wheel_mode(p),
                Profile => spec.is_some_and(|s| SLOTS.iter().any(|&(v, _)| s.permits(v))),
                ProfileSlot => spec.is_some_and(|s| s.navigation.contains('S')),
                HyperShift => stored("hyperShiftGroup"),
                MacroRepeat => input.offers_macro(p),
                Mouse | TurboMouse | DoubleClick => stored("mouseGroup"),
                Shortcut | TurboKey => {
                    stored("keyboardGroup")
                        && !buttons::exceeds_payload(p, input, &Binding::new(kind))
                }
                Media => stored("multimediaGroup"),
                Disabled => stored("disableGroup"),
                _ => false,
            }
        })
        .collect()
    }
    fn select_output(draft: &mut Assignment, p: &Product, kind: ActionKind) {
        let mut binding = Binding::new(kind);
        if kind == ActionKind::ScrollStage
            && let Some(&(stage, _)) = defaults::stage_options(p).first()
        {
            binding.value = stage;
        }
        if kind == ActionKind::Profile
            && let Some(s) = crate::catalog::onboard::MODELS.get(&p.model)
            && let Some(&(id, _)) = SLOTS.iter().find(|(id, _)| s.permits(*id))
        {
            binding.value = id;
        }
        if kind.is_macro() {
            binding.value = 0;
        }
        *draft = Assignment {
            binding,
            name: None,
        };
    }
    // The catalog, not whether a device is currently connected, decides
    // whether this model needs a software fallback. Never replace native DPI clutch.
    fn software_clutch_model(p: &Product) -> bool {
        p.family == "Mouse"
            && !crate::catalog::onboard::MODELS
                .get(&p.model)
                .is_some_and(|s| s.feature("DPI_Clutch"))
            && Self::software_clutch_default(p.pid).is_some()
    }
    fn software_clutch_available(
        p: &Product,
        input: &Input,
        route: Option<inputs::Route>,
        kinds: &[ActionKind],
    ) -> bool {
        Self::software_clutch_model(p) && Self::held_sensitivity_input(p, input, route, kinds)
    }
    fn held_sensitivity_input(
        p: &Product,
        input: &Input,
        route: Option<inputs::Route>,
        kinds: &[ActionKind],
    ) -> bool {
        input.assignment_allowed(p)
            && input.layer_editable(p, false)
            && route.is_none()
            && !crate::game_keys::assignments::available(p, input)
            && kinds.contains(&ActionKind::Shortcut)
            && !matches!(input.input.as_str(), "ScrollUp" | "ScrollDown")
            && !crate::game_keys::assignments::momentary(p, input)
    }
    fn software_fly_model(p: &Product) -> bool {
        p.family == "Mouse"
            && crate::catalog::sensitivity::Sensor::new(p.pid).is_some_and(|sensor| {
                sensor.model == p.model
                    && sensor.accepts(crate::catalog::sensitivity::Action::OnTheFly)
            })
    }
    fn software_fly_available(
        p: &Product,
        input: &Input,
        route: Option<inputs::Route>,
        kinds: &[ActionKind],
    ) -> bool {
        Self::software_fly_model(p) && Self::held_sensitivity_input(p, input, route, kinds)
    }
    // Desktop shortcuts can move between platforms. Validate a saved
    // mouse trigger without requiring this platform to support capture.
    pub(super) fn wheel_button_input(p: &Product, input: &Input, shift: bool) -> bool {
        let route = inputs::route(p, input);
        let kinds = Self::assignment_kinds(p, input, route);
        input.layer_editable(p, shift) && Self::held_sensitivity_input(p, input, route, &kinds)
    }
    /// Dedicated routes use the same verified sensor and existing binding
    /// menu. The dock product entry is not itself a mouse.
    pub(in crate::ui) fn dedicated_fly_available(pid: u16) -> bool {
        let Some(route) = ROUTES.iter().find(|r| r.id == pid) else {
            return false;
        };
        route.model.wheel
            && crate::catalog::sensitivity::Sensor::new(pid).is_some_and(|sensor| {
                sensor.accepts(crate::catalog::sensitivity::Action::OnTheFly)
                    && PRODUCTS.get(&sensor.model).is_some_and(|p| {
                        p.layout().buttons.iter().any(|b| {
                            crate::catalog::buttons::mouse_id(p, &b.input, &b.view).is_some_and(
                                |key| {
                                    route.model.has_key(key)
                                        && !matches!(key, 1 | 9 | 10)
                                        && assignment::mouse_kind(
                                            u16::from(key),
                                            ActionKind::Shortcut,
                                        )
                                },
                            )
                        })
                    })
            })
    }

    pub(super) fn software_fly_card_available(p: &Product) -> bool {
        if p.dedicated() {
            return p.family == "Mouse" && Self::dedicated_fly_available(p.pid);
        }
        Self::software_fly_model(p)
            && p.layout().buttons.iter().any(|input| {
                let route = inputs::route(p, input);
                let kinds = Self::assignment_kinds(p, input, route);
                Self::software_fly_available(p, input, route, &kinds)
            })
    }
    pub(super) fn software_clutch_card_available(p: &Product) -> bool {
        Self::software_clutch_model(p)
            && p.layout().buttons.iter().any(|input| {
                let route = inputs::route(p, input);
                let kinds = Self::assignment_kinds(p, input, route);
                Self::software_clutch_available(p, input, route, &kinds)
            })
    }
    fn clutch_menu_kinds(kinds: &[ActionKind], software: bool) -> Vec<ActionKind> {
        let mut offered = kinds.to_vec();
        if software && !offered.contains(&ActionKind::DpiClutch) {
            let at = offered
                .iter()
                .position(|&kind| kind == ActionKind::Dpi)
                .map_or(offered.len(), |i| i + 1);
            offered.insert(at, ActionKind::DpiClutch);
        }
        offered
    }
    pub(super) fn catalog_trigger_can_hold(&self) -> bool {
        let Some(p) = self.product.pid.and_then(|pid| PRODUCTS.get(&pid)) else {
            return false;
        };
        self.product
            .editing
            .and_then(|i| p.layout().buttons.get(i))
            .is_some_and(|b| !Self::pulse_input(p, b, inputs::route(p, b)))
    }
    pub(super) fn catalog_key_allowed(&self) -> bool {
        let Some(p) = self.product.pid.and_then(|pid| PRODUCTS.get(&pid)) else {
            return false;
        };
        self.product
            .editing
            .and_then(|i| p.layout().buttons.get(i))
            .is_some_and(|b| {
                Self::assignment_kinds(p, b, inputs::route(p, b)).contains(&ActionKind::Shortcut)
            })
    }

    fn route_catalog_macro(&mut self, p: &Product, input: &Input) {
        let draft = &self.product.draft;
        if draft.binding.kind.is_macro() && input.requires_macro_shortcut(p) {
            let method = crate::bindings::playback::Playback::from_binding(&draft.binding);
            self.select_desktop_macro(draft.name.clone(), method);
        }
    }
    fn catalog_button_controls(
        &mut self,
        ui: &mut Ui,
        p: &Product,
        input: &Input,
        route: Option<inputs::Route>,
        kinds: &[ActionKind],
    ) {
        // The shortcut review already shows the exact key. Editing it as
        // an ordinary keyboard binding would silently drop the scroll action.
        if self.shortcuts.panel() == Some(assignment::Extra::DesktopMacro)
            || p.family == "Mouse" && self.shortcuts.proposed_scroll(&self.product.draft.binding)
        {
            return;
        }
        let previous = self.product.draft.binding.clone();
        self.catalog_binding_editor(ui, p, input, route, kinds);
        if self.product.draft.binding.kind.is_macro() && input.requires_macro_shortcut(p) {
            if !previous.kind.is_macro() {
                self.route_catalog_macro(p, input);
                self.product.draft.binding = previous;
            }
            return;
        }
        if self.product.draft.binding.kind == ActionKind::MacroQueue
            && previous.kind != ActionKind::MacroQueue
            && route.is_none()
            && !crate::game_keys::assignments::available(p, input)
        {
            self.product.draft.binding = previous;
            self.select_desktop_macro(
                self.product.draft.name.clone(),
                crate::bindings::playback::Playback::Queue,
            );
        }
        if self.product.draft.binding.kind.is_macro()
            && self.shortcuts.panel().is_none()
            && ui.link(tr("Configure Macros")).clicked()
        {
            self.configure_macro(self.product.draft.name.clone());
        }
    }
    fn catalog_binding_editor(
        &mut self,
        ui: &mut Ui,
        p: &Product,
        input: &Input,
        route: Option<inputs::Route>,
        kinds: &[ActionKind],
    ) {
        let clutch = Self::software_clutch_available(p, input, route, kinds);
        let fly = Self::software_fly_available(p, input, route, kinds)
            && buttons::physical(p, &input.input, &input.view).is_some();
        let software = SoftwareSensitivity {
            clutch,
            current_clutch: clutch
                && self.software_clutch_binding(p.model, &self.product.draft.binding),
            fly,
            current_fly: fly && self.software_fly_binding(p.model, &self.product.draft.binding),
        };
        if route.is_some()
            || self.shortcuts.panel().is_some()
            || !crate::bindings::combined::supported(p.model)
            || !(kinds.contains(&ActionKind::Shortcut) && kinds.contains(&ActionKind::Mouse))
        {
            let pick = Self::binding_controls(
                ui,
                p,
                input,
                &mut self.product.draft,
                &self.library.macros,
                route,
                (kinds, software),
            );
            match pick {
                BindingPick::SoftwareClutch => self.pick_software_clutch(p),
                BindingPick::KeepClutch | BindingPick::KeepFly => {}
                BindingPick::SoftwareFly => self.pick_software_fly(p),
                BindingPick::Mouse(request) => {
                    if let Some(binding) = self.propose(request.action(p.model)) {
                        self.product.draft = Assignment {
                            binding,
                            name: None,
                        };
                    }
                }
                BindingPick::Ordinary if software.current_clutch || software.current_fly => {
                    self.reset_assignment_link()
                }
                BindingPick::Ordinary => {}
            }
            if kinds.contains(&ActionKind::LocalKeymap) {
                self.local_keymap_choice(ui, p, route.is_some_and(inputs::Route::pulse));
            }
            return;
        }
        let original = self.product.draft.clone();
        let old = self.combo_draft(&original);
        let mut shown = original.clone();
        if let Some(c) = &old {
            shown.binding = c.keyboard.clone();
        }
        if self
            .pending_combo(p.model, &input.id, self.product.layer == 1)
            .is_some()
        {
            caption(
                ui,
                tr("Imported shortcut. Review both actions before saving."),
            );
        }
        match Self::binding_controls(
            ui,
            p,
            input,
            &mut shown,
            &self.library.macros,
            route,
            (kinds, software),
        ) {
            BindingPick::SoftwareClutch => self.pick_software_clutch(p),
            BindingPick::KeepClutch | BindingPick::KeepFly => {}
            BindingPick::SoftwareFly => self.pick_software_fly(p),
            BindingPick::Mouse(request) => {
                if let Some(binding) = self.propose(request.action(p.model)) {
                    self.product.draft = Assignment {
                        binding,
                        name: None,
                    };
                }
            }
            BindingPick::Ordinary => {
                if software.current_clutch || software.current_fly {
                    self.reset_assignment_link();
                }
                self.product.draft = self.combine_mouse(
                    ui,
                    shown,
                    old,
                    original,
                    !Self::pulse_input(p, input, route),
                );
            }
        }
    }
    fn pick_software_clutch(&mut self, p: &Product) {
        if let Some(binding) = self.propose_software_clutch(p) {
            self.product.draft = Assignment {
                binding,
                name: None,
            };
        }
    }
    fn pick_software_fly(&mut self, p: &Product) {
        if let Some(binding) = self.propose_software_fly(p) {
            self.product.draft = Assignment {
                binding,
                name: None,
            };
        }
    }
    fn binding_controls(
        ui: &mut Ui,
        p: &Product,
        input: &Input,
        draft: &mut Assignment,
        macros: &[Sequence],
        route: Option<inputs::Route>,
        (kinds, software): (&[ActionKind], SoftwareSensitivity),
    ) -> BindingPick {
        use ActionKind::*;
        let mut request = None;
        let local = route.is_some() || crate::game_keys::assignments::available(p, input);
        let pulse = Self::pulse_input(p, input, route);
        let action = &mut draft.binding;
        let spec = crate::catalog::onboard::MODELS.get(&p.model);
        let stages = defaults::stage_options(p);
        let controller = input::CONTROLLER
            .iter()
            .filter_map(|&(id, _)| defaults::controller_name(p, id).map(|name| (id, name)))
            .collect::<Vec<_>>();
        let clutch = p
            .controls
            .iter()
            .find_map(|c| {
                if let crate::catalog::Control::Dpi { max, .. } = c {
                    Some(*max)
                } else {
                    None
                }
            })
            .filter(|_| spec.is_some_and(|s| s.feature("DPI_Clutch")));
        let navigation = SLOTS
            .iter()
            .copied()
            .filter(|(v, _)| spec.is_some_and(|s| s.permits(*v)))
            .collect::<Vec<_>>();
        let macro_action = action.kind.is_macro();
        let mut pick = None;
        let mut pick_fly = false;
        ComboBox::from_id_salt("action-type")
            .width(ui.available_width() - 2.)
            .selected_text(if software.current_fly {
                tr("On-the-fly Sensitivity")
            } else if software.current_clutch {
                tr(DpiClutch.label())
            } else if macro_action {
                tr("Macro")
            } else {
                tr(action.kind.label())
            })
            .show_ui(ui, |ui| {
                // A virtual menu entry only: it never reaches Binding::encode.
                // Place it in the existing list, next to the other DPI actions.
                let mut fly_shown = false;
                for kind in Self::clutch_menu_kinds(kinds, software.clutch) {
                    let label = if kind.is_macro() {
                        "Macro"
                    } else {
                        kind.label()
                    };
                    let selected = if software.current_fly {
                        false
                    } else if software.current_clutch {
                        kind == DpiClutch
                    } else {
                        kind == action.kind || kind.is_macro() && macro_action
                    };
                    if ui.selectable_label(selected, tr(label)).clicked() {
                        pick = Some(kind);
                    }
                    if software.fly && kind == Dpi {
                        pick_fly = ui
                            .selectable_label(software.current_fly, tr("On-the-fly Sensitivity"))
                            .clicked();
                        fly_shown = true;
                    }
                }
                if software.fly && !fly_shown {
                    pick_fly = ui
                        .selectable_label(software.current_fly, tr("On-the-fly Sensitivity"))
                        .clicked();
                }
            });
        if pick_fly {
            return if software.current_fly {
                BindingPick::KeepFly
            } else {
                BindingPick::SoftwareFly
            };
        }
        if software.clutch && pick == Some(DpiClutch) {
            return if software.current_clutch {
                BindingPick::KeepClutch
            } else {
                BindingPick::SoftwareClutch
            };
        }
        if let Some(kind) = pick {
            let mut next = Assignment::default();
            Self::select_output(&mut next, p, kind);
            *action = next.binding;
            draft.name = None;
        } else if software.current_fly {
            return BindingPick::KeepFly;
        } else if software.current_clutch {
            return BindingPick::KeepClutch;
        }
        match action.kind {
            Shortcut | TurboKey => {
                keyboard::assignment(ui, action, |key| {
                    !local || crate::catalog::onboard::local::supports_key(key)
                });
            }
            Mouse | TurboMouse | WheelMode | DoubleClick => {
                request = assignment::mouse_output(
                    ui,
                    action,
                    kinds,
                    !local && kinds.contains(&Shortcut) && kinds.contains(&Mouse),
                );
            }
            MacroRepeat | MacroHeld | MacroToggle | MacroQueue => {
                ComboBox::from_id_salt("local-macro")
                    .width(ui.available_width() - 2.)
                    .truncate()
                    .selected_text(draft.name.as_deref().unwrap_or(tr("Choose a local macro")))
                    .show_ui(ui, |ui| {
                        for s in macros {
                            ui.selectable_value(&mut draft.name, Some(s.name.clone()), &s.name);
                        }
                    });
                let standard = !draft
                    .name
                    .as_ref()
                    .and_then(|n| macros.iter().find(|s| &s.name == n))
                    .is_some_and(|m| matches!(m.steps.first(), Some(Step::Part(_))));
                if standard {
                    playback_options_for(
                        ui,
                        action,
                        !pulse,
                        local || (draft.name.is_some() && kinds.contains(&Shortcut)),
                    );
                    if action.kind == MacroQueue && local {
                        caption(
                            ui,
                            tr("Run queued macros in order while local playback is active."),
                        );
                    }
                } else {
                    // Selecting a sequence or phased macro hides the repeat
                    // picker. Do not leave a stale toggle or repeat behind.
                    crate::bindings::playback::Playback::Once.apply(action);
                    caption(
                        ui,
                        tr("This macro uses its own press and release behavior."),
                    );
                    if !local && input.macro_shortcut(p) {
                        caption(ui, tr("Choose Play in UnSynapsed to run this macro."));
                    }
                }
                if standard && !local {
                    caption(
                        ui,
                        tr(
                            "Save reuses an exact onboard copy. You’ll be asked before a new upload.",
                        ),
                    );
                }
            }
            Dpi => choice(ui, "dpi", DPI, &mut action.value),
            DpiClutch if let Some(max) = clutch => {
                ui.add(
                    DragValue::new(&mut action.value)
                        .range(100..=max)
                        .suffix(" DPI"),
                );
            }
            ScrollStage => choice(ui, "scroll-stage", &stages, &mut action.value),
            Perfect180 => (),
            Controller => {
                choice(ui, "gamepad-output", &controller, &mut action.value);
                if p.pid == crate::catalog::onboard::joystick::PID {
                    caption(
                        ui,
                        tr(
                            "The selected keymap stores one controller action per key. Use Controller for custom curves or keyboard passthrough.",
                        ),
                    );
                }
            }
            NativeDefault => caption(ui, tr(label(input::SPECIAL, action.value))),
            Profile if !navigation.is_empty() => {
                choice(ui, "profile", &navigation, &mut action.value)
            }
            ProfileSlot if let Some(s) = spec => {
                ui.add(
                    DragValue::new(&mut action.value)
                        .range(1..=u16::from(s.slots.min(5)))
                        .prefix(format!("{} ", tr("Slot"))),
                );
            }
            Media if local => {
                let available = MEDIA
                    .iter()
                    .copied()
                    .filter(|(code, _)| crate::catalog::onboard::local::supports_media(*code))
                    .collect::<Vec<_>>();
                choice(ui, "media", &available, &mut action.value)
            }
            Media => choice(ui, "media", MEDIA, &mut action.value),
            _ => {}
        }
        if action.kind == TurboKey || action.kind == Shortcut && kinds.contains(&TurboKey) {
            assignment::toggle_turbo(ui, action, Shortcut, TurboKey);
        }
        if !local
            && matches!(action.kind, Shortcut | TurboKey)
            && buttons::exceeds_payload(p, input, &Binding::new(TurboKey))
        {
            caption(ui, assignment::turbo_key_limit());
        }
        assignment::repeat_controls(ui, action, local, pulse);
        request.map_or(BindingPick::Ordinary, BindingPick::Mouse)
    }

    fn edit_input(&mut self, ctx: &Context, p: &Product, input: &Input) {
        if let Some(s) = headset::input(p, &input.id) {
            let dialog = Modal::new(Id::new("headset-function")).show(ctx, |ui| {
                ui.set_width(414.);
                heading(ui, tr(s.group()));
                if p.controls.contains(&crate::catalog::Control::Headset(s)) {
                    if self.hardware.connected.contains(&p.pid)
                        && self.hardware.readings.is_empty()
                        && primary(ui, tr("Read controls"), self.pending.is_none())
                    {
                        self.send(Job::Inspect(p.pid));
                    }
                    ScrollArea::vertical().max_height(420.).show(ui, |ui| {
                        self.product_controls(ui, p.pid, Some((s.tab(), s.group())));
                    });
                } else if s == headset::Setting::Dial {
                    caption(
                        ui,
                        tr("Connect the OLED receiver to configure the control knob."),
                    );
                } else {
                    caption(
                        ui,
                        tr("Connect the headset by USB or its receiver to change this assignment."),
                    );
                }
                command(ui, tr("Close")).clicked()
            });
            if dialog.inner || dialog.should_close() {
                self.product.editing = None;
            }
            return;
        }
        let route = inputs::route(p, input);
        if !input.assignment_allowed(p)
            || self.product.layer != 0 && route.is_some_and(|r| !r.local_layers(p.model))
        {
            self.edit_special(ctx, p, input);
            return;
        }
        let layer = self.product.layer;
        let dynamic = layer == 0
            && (crate::game_keys::depth::editable(p, input)
                || crate::game_keys::depth::stages::available(p, input));
        use crate::game_keys::pad::Port;
        let ports = [Port::Controller, Port::Joystick]
            .map(|port| (layer == 0 && port.editable(p, input)).then_some(port));
        if dynamic && self.product.depth.is_some() {
            self.edit_strokes(ctx, p, input);
            return;
        }
        let target = buttons::physical(p, &input.input, &input.view)
            .filter(|_| route.is_none())
            .map(|id| buttons::Target {
                pid: p.pid,
                id,
                shift: layer == 1,
            });
        let current = self.library.products.get(&p.model).is_some_and(|profiles| {
            profiles.entries[&profiles.selected][layer].contains_key(&input.id)
        });
        let connected =
            self.hardware.selected == Some(p.pid) && self.hardware.connected.contains(&p.pid);
        let inspected = self.hardware.readings.iter().any(|(c, result, _)| {
            matches!(c, crate::catalog::Control::Dpi { .. })
                && matches!(result, Ok(crate::catalog::Value::Dpi(..)))
        });
        let ready = connected && self.pending.is_none();
        let mut read = None;
        if let Some(t) = target
            && ready
        {
            read = self
                .product
                .next_read(t, inspected, self.hardware.readings.is_empty());
        }
        let baseline = self
            .product
            .live
            .filter(|(t, _)| inspected && connected && Some(*t) == target);
        let mut save = None;
        let mut save_draft = None;
        let mut write = None;
        let local_profile = self.live_catalog_profile(p.pid);
        let preview = self.catalog_preview(p.pid) && !local_profile;
        if current || preview || target.is_none() {
            self.product.initial_read = false;
        }
        if let Some((_, report)) = baseline
            && std::mem::take(&mut self.product.initial_read)
            && let Some(binding) = Binding::from_report(&report)
            && !binding.kind.is_macro()
            && defaults::allows_extra(p, &input.id, layer == 1, &binding)
        {
            self.desk.changes = Default::default();
            self.product.draft = Assignment {
                binding,
                name: None,
            };
        }
        let wheel = (layer == 0)
            .then(|| shortcuts::dials::Wheel::detect(p, input))
            .flatten();
        let mut kinds = Self::layer_kinds(p, input, route, layer == 1);
        let protected = crate::game_keys::assignments::protected(p, input);
        // A protected host source can still be remapped by the keyboard.
        // Keep any such editor, and always allow removing an old local edit.
        let reserved = protected
            && crate::game_keys::assignments::board(p)
            && target.is_none()
            && buttons::stored_address(p, input).is_none()
            && !dynamic
            && !ports.iter().any(Option::is_some)
            && wheel.is_none();
        if reserved {
            kinds.clear();
        }
        let mut cancel = false;
        let row = self.function_row(p, None);
        let local_input = route.is_some() || crate::game_keys::assignments::available(p, input);
        let software_clutch = Self::software_clutch_available(p, input, route, &kinds);
        let offered = Self::clutch_menu_kinds(&kinds, software_clutch);
        let display_kind = if software_clutch
            && self.software_clutch_binding(p.model, &self.product.draft.binding)
        {
            ActionKind::DpiClutch
        } else if kinds.contains(&ActionKind::Dpi)
            && Self::software_fly_available(p, input, route, &kinds)
            && self.software_fly_binding(p.model, &self.product.draft.binding)
        {
            ActionKind::Dpi
        } else {
            self.product.draft.binding.kind
        };
        let drawer = assignment::Drawer {
            id: Id::new(("assign-input", p.pid, &input.id, layer)),
            current: self.product.draft.binding.clone(),
            title: &hand::physical(self.mouse_left_handed(p), &p.layout().buttons, input).label,
            display_kind,
            types: &offered,
            pid: p.pid,
            model: p.model,
            local: local_input,
            wheel: wheel.map(|w| w.roller),
            dynamic,
            ports,
            restore: !reserved && route.is_none() && row.factory(p, input, layer == 1).is_some(),
            menu: defaults::menu(p.model, &input.id).filter(|_| !reserved),
        };
        self.desk.changes.begin(
            drawer.id,
            &self.product.draft.binding,
            self.product.draft.name.as_deref(),
        );
        let close = drawer.show(ctx, self, |app, ui, footer, next| {
            use assignment::{Pick, Tab};
            if protected {
                caption(ui,trf!("{0} is reserved during local playback. Choose another key for a desktop shortcut.",crate::i18n::input_caption(&input.label)));
                if reserved {
                    if current {
                        ui.label(assignment_text(&app.product.draft,p));
                        if app.load_error.is_none() && ui.link(tr("Clear local assignment")).clicked() {
                            save = Some(false);
                        }
                    }
                    cancel = command(footer,tr("Close")).clicked();
                    return;
                }
            }
            if next.is_some() {
                app.product.grouped = None;
            }
            if let Some(Pick::Tab(Tab::Pad(port))) = &next
                && ports.contains(&Some(*port))
            {
                app.product.initial_read = false;
                app.product.pad = Some(analog::Editor::new(*port, &app.library, p, input));
            }
            if let Some(ed) = app.product.pad.take() {
                cancel = app.pad_editor(ui, footer, p, input, ed);
                return;
            }
            if let Some(group) = wheel {
                if matches!(next, Some(Pick::Tab(Tab::Wheel(_)))) {
                    app.product.initial_read = false;
                    app.product.grouped = Some(app.wheel_mode(p, group));
                }
                if let Some(mode) = app.product.grouped {
                    cancel = app.wheel_editor(ui, footer, p, group, mode);
                    return;
                }
            }
            let depth = matches!(next, Some(Pick::Tab(Tab::Depth)));
            if let Some(choice) = next {
                app.product.initial_read = false;
                match choice {
                    Pick::Tab(Tab::Output(ActionKind::DpiClutch)) if software_clutch => {
                        app.pick_software_clutch(p);
                    }
                    Pick::Tab(Tab::Output(kind)) => Self::select_output(&mut app.product.draft, p, kind),
                    Pick::Tab(Tab::Original) => {
                        if let Some(default) = row.factory(p, input, layer == 1) {
                            app.product.draft = default;
                        }
                    }
                    Pick::Set(binding, name) => app.product.draft = Assignment { binding, name },
                    _ => {}
                }
                app.route_catalog_macro(p, input);
            }
            if layer == 1 {
                overline(ui, "Hypershift");
            }
            let before = app.product.draft.clone();
            if dynamic {
                let saved = strokes::existing(&app.library, p, input);
                let edit = if saved.and_then(crate::game_keys::depth::Action::stages).is_some() || !crate::game_keys::depth::available(p,input) {
                    tr(crate::game_keys::depth::stages::TITLE)
                } else if saved.is_some() {
                    tr("Edit Dynamic Keystroke")
                } else {
                    tr(crate::game_keys::depth::TITLE)
                };
                if depth || command(ui, edit).clicked() {
                    app.product.depth = Some(strokes::Editor::new(p, input, saved));
                    app.reset_assignment_link();
                    app.product.initial_read = false;
                    return;
                }
                if let Some(rule) = saved {
                    ui.colored_label(GREEN, crate::ui::game_keys::labels::summary(rule));
                    caption(ui, tr("Saving another assignment here will replace this local action."));
                }
                ui.separator();
            }
            if route.is_none()
                && let Some(original) = row.factory(p, input, layer == 1)
                && small(ui, trf!("Default · {0}", assignment_text(&original, p)))
                    .on_hover_text(tr("Restore the factory action on Save"))
                    .clicked()
            {
                app.reset_assignment_link();
                app.product.initial_read = false;
                app.product.draft = original;
            }
            let choice = app.assignment_actions(
                ui, local_input, profiles::Group::Catalog(p.model).editor_pid(),
                &app.product.draft.binding.clone(), software_clutch,
            );
            if let Some(b) = choice {
                app.product.draft.binding = b;
                app.product.draft.name = None;
            }
            app.catalog_button_controls(ui, p, input, route, &kinds);
            let turn_valid = app.turn_controls(ui, p, input, layer);
            let overlay = app.live_button_owner(p.pid).map(str::to_owned);
            let draft = &mut app.product.draft;
            if *draft != before || app.shortcuts.unfinished() {
                app.product.initial_read = false;
            }
            let local = if route.is_none() && crate::game_keys::assignments::available(p, input) {
                crate::game_keys::assignments::validate(p, input, layer == 1, draft, &app.library.macros).map(Some)
            } else {
                route.map(|r| crate::catalog::onboard::local::validate_layer(p, r, layer == 1, draft, &app.library.macros)).transpose()
            };
            if let Err(e) = &local {
                caption(ui, notice(format!("{e:#}")));
            }
            let action = &draft.binding;
            let sequence = draft.name.as_ref().and_then(|n| app.library.macros.iter().find(|s| &s.name == n));
            let valid = if action.kind == ActionKind::MacroQueue {
                sequence.is_some() && (route.is_some_and(inputs::Route::local) || crate::game_keys::assignments::available(p, input))
            } else if action.kind == ActionKind::LocalKeymap {
                layer == 0 && kinds.contains(&ActionKind::LocalKeymap) && crate::bindings::keymaps::Action::from_binding(action).is_some()
            } else if action.kind.is_macro() {
                sequence.is_some() && !input.requires_macro_shortcut(p)
            } else {
                !(action.kind.is_turbo() && Self::pulse_input(p, input, route))
                    && action.encode().is_ok() && defaults::allows_extra(p, &input.id, layer == 1, action)
            };
            let playback = sequence.map(|s| s.playable_on(p.pid, &app.library.macros)).transpose();
            let needs_trigger = input.requires_macro_shortcut(p);
            let inactive = if needs_trigger && app.load_error.is_none() {
                app.shortcuts.unapproved_macro(action)
            } else {
                None
            };
            let live = baseline.filter(|(_, old)| !preview && playback.is_ok()
                && inactive.is_none() && !(needs_trigger && action.kind.is_macro())
                && (!local_profile || old[0] != 22 && action.kind != ActionKind::Perfect180));
            let busy = connected && target.is_some() && (app.pending.is_some() || read.is_some());
            let needs_button = app.shortcuts.wait_for_scroll_button(action,
                p.family == "Mouse" && (live.is_none() || app.hardware.arrival(p.pid).is_none()));
            let blocked = app.load_error.as_deref()
                .or_else(|| (!local_input && buttons::exceeds_payload(p, input, action)).then(assignment::turbo_key_limit))
                .or_else(|| app.shortcuts.blocker())
                .or_else(|| busy.then_some(tr("Waiting for the device. Try again when the current operation finishes.")))
                .or_else(|| (!turn_valid).then_some(tr("Finish setting up the game for this turn.")))
                .or_else(|| local.is_err().then_some(tr("Check the local action above.")))
                .or_else(|| (!valid).then_some(if needs_trigger && action.kind.is_macro() {
                    tr("Choose Play in UnSynapsed and then Use macro to create the shortcut.")
                } else if action.kind.is_macro() {
                    tr("Choose a local macro first.")
                } else {
                    tr("Choose a valid action for this input.")
                }));
            footer.horizontal(|ui| {
                let label = if live.is_some() { tr("SAVE") } else { tr("SAVE LOCALLY") };
                if ui.add_sized([84., 26.], Button::new(tr("CANCEL"))).clicked() {
                    cancel = true;
                }
                let enabled = blocked.is_none();
                let changed_game = action.kind == ActionKind::Perfect180
                    && app.product.turn.as_ref().is_some_and(|g| {
                        *g != app
                            .library
                            .products
                            .get(&p.model)
                            .and_then(|s| crate::catalog::turn::Game::saved(s, &input.id, layer == 1))
                            .cloned()
                            .unwrap_or_default()
                    });
                app.desk
                    .changes
                    .note(action, draft.name.as_deref(), app.shortcuts.proposed() || changed_game, enabled);
                if let Some(local_macro) = inactive.as_ref() {
                    if ui.push_id("save-inactive", |ui| {
                        ui.add_sized([121., 26.], Button::new(tr("SAVE DRAFT")))
                            .on_hover_text(tr("Keep the macro in the local profile. Reopen the button to approve playback. The device stays unchanged."))
                            .clicked()
                    }).inner {
                        save_draft = Some(local_macro.clone());
                        save = Some(true);
                    }
                    return;
                }
                let save_button = ui.push_id(label, |ui| {
                    ui.add_enabled(
                        enabled,
                        Button::new(RichText::new(label).color(if enabled { BLACK } else { SOFT }))
                            .min_size(vec2(121., 26.))
                            .fill(if enabled { GREEN } else { TILE }),
                    )
                }).inner;
                let save_button = if let Some(reason) = blocked {
                    save_button.on_disabled_hover_text(reason)
                } else {
                    save_button
                };
                if app.desk.changes.requested(
                    save_button.clicked(),
                    enabled,
                    layer == 0 && action.kind == ActionKind::HyperShift,
                ) {
                    save = Some(true);
                    if let Some((t, old)) = live {
                        write = Some(Job::Button(
                            t,
                            Some(buttons::Edit {
                                old,
                                upload: None,
                                profile: app.library.products.get(&p.model).map_or_else(|| "Default".into(), |s| s.selected.clone()),
                                overlay,
                                binding: draft.binding.clone(),
                                sequence: playback.as_ref().ok().and_then(|s| s.as_deref().cloned()),
                            }),
                            None,
                        ));
                    }
                }
            });
            if inactive.is_some() {
                caption(ui, tr("Save Draft keeps this macro in your local profile. Reopen the button and approve playback to activate it."));
            } else if let Some(reason) = blocked
                && (app.load_error.is_some() || busy || needs_button || !valid && local.is_ok() && !app.shortcuts.unfinished())
            {
                caption(ui, notice(reason));
            }
            if current && !busy && ui.link(tr("Clear local assignment")).clicked() {
                save = Some(false);
            }
            if let Some(t) = target {
                ui.separator();
                overline(ui, tr("On device"));
                if let Err(e) = &playback {
                    caption(ui, trf!("Local only · {0}", notice(format!("{e:#}"))));
                }
                if let Some((_, bytes)) = baseline {
                    ui.label(trf!("Current  ·  {0}", action_text(&bytes, |n| trf!("Onboard slot {0}", n))));
                }
                if inactive.is_some() {
                    caption(ui, tr("The current mouse button will stay unchanged."));
                } else if live.is_some() {
                    caption(ui, tr("Save updates this profile and assigns the button on the mouse."));
                } else if preview && !needs_button {
                    caption(ui, tr("Save Locally keeps this edit on your computer. Select the active profile to update the mouse."));
                } else if !needs_button && !busy && baseline.is_none() {
                    caption(ui, if connected {
                        tr("Save Locally leaves the mouse unchanged. Read the button first to enable Save.")
                    } else {
                        tr("Save Locally leaves the mouse unchanged. Connect the mouse to assign this button.")
                    });
                }
                if !inspected {
                    if primary(ui, tr("Read controls"), ready && !busy) {
                        app.product.button_read = ButtonRead::Assignment;
                        read = Some(Job::Inspect(p.pid));
                    }
                } else if primary(ui, tr("Read button"), ready && !busy) {
                    app.product.button_read = ButtonRead::Idle;
                    read = Some(Job::Button(t, None, None));
                }
                if !app.hardware.message.is_empty() {
                    caption(ui, notice(&app.hardware.message));
                }
                if (preview || needs_button) && linked_wheel(t) && !app.hardware.message.contains(WHEEL_LINK) {
                    caption(ui, tr(WHEEL_LINK));
                }
            } else if let Some(route) = route {
                let native = route.native_volume(&draft.binding);
                caption(ui, tr(route.description()));
                if layer == 1 {
                    caption(ui, tr(app.keypad_shift_hint(p)));
                }
                caption(
                    ui,
                    if native {
                        tr("Save clears this local override and leaves volume to the keyboard.")
                    } else if preview {
                        tr("Preview only. Select the active profile before saving to enable local playback.")
                    } else if app.hardware.radios.contains_key(&p.pid) {
                        tr("For custom playback, connect the device by USB or use its original receiver.")
                    } else {
                        tr("Save starts local playback for this control while UnSynapsed runs. Release the control before saving.")
                    },
                );
                if !native && !app.hardware.radios.contains_key(&p.pid) {
                    app.hardware.windows_filter_hint(ui, route, p.pid);
                    #[cfg(windows)]
                    if route.windows_filter(p.pid) {
                        app.windows_support_button(ui, p.pid);
                    }
                }
                if crate::game_keys::assignments::available(p, input) {
                    caption(
                        ui,
                        tr("Local button playback can also remap the matching keyboard key in one game without a device filter."),
                    );
                }
            } else if crate::game_keys::mouse_ports::physical_only(p,input) {
                Self::physical_button_notice(ui, p.pid);
                caption(ui,tr("Open Buttons on this mouse in Customize."));
            } else if crate::game_keys::assignments::available(p, input) {
                if crate::game_keys::assignments::legacy_macro_key(p.model, &input.id).is_some() {
                    caption(ui, tr(game_keys::LEGACY_MACRO_HINT));
                }
                caption(
                    ui,
                    if p.family == "Mouse" {
                        tr("Save here, then enable Local button playback in Customize for the selected game.")
                    } else {
                        tr("Save here, then enable Local key playback in Customize for the selected game.")
                    },
                );
                if layer == 1 {
                    caption(ui, tr("Hold a Standard key mapped to Hypershift to use this layer."));
                }
            } else if buttons::stored_address(p, input).is_some() {
                caption(ui, tr("Save locally, then use Onboard profiles to review and store this assignment."));
            } else {
                caption(ui, tr("Local profile only. This input has no verified hardware mapping."));
            }
        });
        if let Some(set) = save {
            let inactive = save_draft.is_some();
            let draft = save_draft.as_ref().unwrap_or(&self.product.draft);
            let set = set && !route.is_some_and(|r| r.native_volume(&draft.binding));
            let mut next = self.library.clone();
            let profiles = next.products.entry(p.model).or_default();
            if dynamic || ports.iter().any(Option::is_some) {
                strokes::replace(profiles, &input.id, None);
            }
            let game = if set && draft.binding.kind == ActionKind::Perfect180 {
                self.product.turn.take().map(|mut g| {
                    g.approved_for = None;
                    g
                })
            } else {
                None
            };
            if p.model == crate::product::boss::MODEL
                && layer == 1
                && let Some(prefs) = profiles.preferences.get_mut(&profiles.selected)
            {
                prefs.remove(&crate::product::boss::marker(&input.id));
            }
            shortcuts::combined::forget(profiles, &input.id, layer == 1);
            crate::catalog::turn::Game::save(profiles, &input.id, layer == 1, game);
            let assignments = &mut profiles.entries.get_mut(&profiles.selected).unwrap()[layer];
            if set {
                assignments.insert(input.id.clone(), draft.clone());
                if let Some(inputs::Route::Stick(eight)) = route {
                    inputs::set_stick_preference(profiles, eight);
                }
            } else {
                assignments.remove(&input.id);
            }
            let stored = set.then(|| draft.binding.clone());
            let revision = match &write {
                Some(Job::Button(t, Some(_), ..)) => self.active_revision(p, &next, Some(*t)),
                _ => None,
            };
            let scroll = p.family == "Mouse"
                && stored
                    .as_ref()
                    .is_some_and(|b| self.shortcuts.proposed_scroll(b));
            let saved = if scroll {
                self.start_scroll_save(write.take(), next, &input.id)
            } else {
                self.commit_button_link(stored.as_ref(), Some(next))
            };
            if saved {
                self.desk.changes.saved = true;
                self.product.editing = None;
                if scroll {
                    self.product.live = None;
                    self.resume.revision = revision;
                } else if let Some(job) = write {
                    self.product.live = None;
                    let pending = if let Job::Button(t, Some(edit), ..) = &job
                        && edit.binding.kind == ActionKind::Perfect180
                    {
                        self.library
                            .products
                            .get(&p.model)
                            .and_then(|s| crate::catalog::turn::Pending::stage(*t, &input.id, s))
                    } else {
                        None
                    };
                    let idle = self.pending.is_none();
                    self.send_catalog_button(job);
                    if idle && self.pending.is_some() {
                        self.pending_turn = pending;
                        self.resume.revision = revision;
                    }
                } else if inactive {
                    self.hardware.message = "Draft saved. Reopen the button and approve the shortcut to start playback.".into();
                } else if route.is_some_and(inputs::Route::local) {
                    self.saved_input_layer(p, &[&input.id], layer == 1);
                } else {
                    self.hardware.message = "Local profile saved. Device unchanged.".into();
                }
            }
        } else if let Some(job) = read {
            self.product.live = None;
            self.send_catalog_button(job);
        }
        if cancel
            || (close && !self.defer_assignment(assignment::Leave::Close))
            || self.product.editing.is_none()
        {
            self.product.close_assignment();
            self.reset_assignment_link();
        }
    }
}

impl App {
    pub(super) fn current_button_store(&self, plan: &buttons::SlotEdit) -> bool {
        let t = plan.target();
        self.page == Screen::Product
            && self.product.opened(t.pid)
            && self.hardware.selected == Some(t.pid)
            && self.hardware.connected.contains(&t.pid)
            && !self.catalog_preview(t.pid)
            && self.linked_catalog_slot(t.pid) == Some(plan.slot())
            && self.pending.is_none()
            && !self.closing
            && !self.product.assigning()
            && !self.product.memory_busy()
            && !self.pair.busy()
            && !self.switching_busy()
            && !self.writes.in_progress()
            && self.product.live.is_some_and(|(target, report)| {
                target == t
                    && plan.binding().encode().is_ok_and(|action| {
                        crate::bindings::key_action(report) == crate::bindings::key_action(action)
                    })
            })
            && plan.matches(&self.library)
    }

    pub(super) fn stored_button_message(&self, plan: &buttons::SlotEdit) -> String {
        let t = plan.target();
        let p = &PRODUCTS[&t.pid];
        let input = p
            .layout()
            .buttons
            .iter()
            .find(|b| b.id == plan.input_id())
            .map_or_else(
                || trf!("Button {0}", t.id),
                |b| {
                    hand::caption(
                        p,
                        hand::physical(self.mouse_left_handed(p), &p.layout().buttons, b),
                    )
                },
            );
        let layer = if t.shift {
            "Hypershift"
        } else {
            tr("Standard")
        };
        let action = |bytes: [u8; 7]| action_text(&bytes, |id| trf!("Macro {0}", id));
        let from = action(plan.previous());
        let to = plan
            .binding()
            .encode()
            .map_or_else(|_| tr("Unknown").into(), action);
        trf!(
            "{0} accepted your live change, but its active onboard profile still has a different assignment. Save this button to the mouse too?\n\nProfile · {1}\nSlot {2} · {3}\n{4} · {5}\n{6} → {7}\n\nCancel leaves the stored slot unchanged and keeps your local edit.",
            p.name,
            plan.profile(),
            plan.slot(),
            plan.slot_name(),
            layer,
            input,
            from,
            to
        )
    }

    pub(super) fn current_button_upload(&self, t: buttons::Target, edit: &buttons::Edit) -> bool {
        let Some(p) = PRODUCTS.get(&t.pid) else {
            return false;
        };
        let Some(saved) = self.library.products.get(&p.model) else {
            return false;
        };
        if !self.product.opened(t.pid)
            || self.hardware.selected != Some(t.pid)
            || !self.hardware.connected.contains(&t.pid)
            || saved.selected != edit.profile
            || self.live_button_owner(t.pid) != edit.overlay.as_deref()
        {
            return false;
        }
        let Some(a) = saved.entries.get(&saved.selected).and_then(|layers| {
            p.layout()
                .buttons
                .iter()
                .find(|i| i.enabled && buttons::physical(p, &i.input, &i.view) == Some(t.id))
                .and_then(|button| layers[usize::from(t.shift)].get(&button.id))
        }) else {
            return false;
        };
        let Some(seq) = edit.sequence.as_ref() else {
            return false;
        };
        a.binding == edit.binding
            && a.name.as_ref() == Some(&seq.name)
            && self
                .library
                .macros
                .iter()
                .find(|m| m.name == seq.name)
                .is_some_and(|m| {
                    m.playable_on(p.pid, &self.library.macros)
                        .is_ok_and(|v| v.as_ref() == seq)
                })
    }
}

fn assignment_draft(
    p: &Product,
    input: &Input,
    shift: bool,
    layer: Option<&std::collections::BTreeMap<String, Assignment>>,
    row: FunctionRow,
) -> Assignment {
    layer
        .and_then(|m| m.get(&input.id))
        .cloned()
        .or_else(|| {
            if inputs::route(p, input).is_none() {
                row.factory(p, input, shift)
            } else {
                None
            }
        })
        .unwrap_or_default()
}

// Physical key IDs, not the current assignment or translated caption.
fn gaming_map_blocked(id: &str, keys: crate::game_input::blocking::Keys) -> bool {
    match id {
        "KEY_WINDOWS" | "KEY_LEFT_WINDOWS" | "KEY_RIGHT_WINDOWS" | "KEY_LEFT_GUI"
        | "KEY_RIGHT_GUI" => keys.meta,
        "KEY_LEFT_ALT" | "KEY_RIGHT_ALT" => keys.tab || keys.close || keys.space,
        "KEY_TAB" => keys.tab,
        "KEY_F4" => keys.close,
        "KEY_SPACEBAR" => keys.space,
        "KEY_APPLICATION" => keys.menu,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_modifiers_are_available_only_on_standard() {
        use crate::game_keys::assignments;
        let mut checked = std::collections::BTreeSet::new();
        for p in PRODUCTS.values().filter(|p| assignments::supported(p)) {
            for b in &p.layout().buttons {
                if !assignments::available(p, b) || !b.layer_editable(p, true) {
                    continue;
                }
                let route = inputs::route(p, b);
                let standard = App::layer_kinds(p, b, route, false);
                let shifted = App::layer_kinds(p, b, route, true);
                if standard.contains(&ActionKind::HyperShift) {
                    checked.insert((p.pid, b.id.as_str()));
                    if route.is_none() {
                        let draft = Assignment {
                            binding: Binding::new(ActionKind::HyperShift),
                            name: None,
                        };
                        assert!(assignments::validate(p, b, false, &draft, &[]).is_ok());
                        assert!(assignments::validate(p, b, true, &draft, &[]).is_err());
                    }
                }
                for kind in [ActionKind::HyperShift, ActionKind::LocalKeymap] {
                    assert!(!shifted.contains(&kind), "{:04X} {} {kind:?}", p.pid, b.id);
                }
                assert_eq!(
                    shifted.contains(&ActionKind::Shortcut),
                    standard.contains(&ActionKind::Shortcut)
                );
            }
        }
        for target in [(0x003e, "KEY_1"), (0x003f, "KEY_1"), (0x003f, "RightClick")] {
            assert!(checked.contains(&target), "{target:?}");
        }
    }

    #[test]
    fn read_only_connections_distinguish_reports_from_separate_actions() {
        let ctx = Context::default();
        configure(&ctx);
        let mut app = App::workspace(&ctx);
        let mut checked = Vec::new();
        for p in PRODUCTS
            .values()
            .filter(|p| p.has_hardware() && !p.can_write())
        {
            app.product.select(p);
            let frame = crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
                app.product_support(ui, p);
            });
            let labels = frame
                .shapes
                .iter()
                .filter_map(|s| match &s.shape {
                    Shape::Text(t) => Some(t.galley.text()),
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join(" ");
            assert!(
                !labels.contains("Live controls update the device"),
                "{:04X} {labels}",
                p.pid
            );
            if p.separate_actions().is_empty() {
                assert!(labels.contains("(read only)"), "{:04X} {labels}", p.pid);
            } else {
                for action in p.separate_actions() {
                    assert!(labels.contains(action), "{:04X} {labels}", p.pid);
                }
            }
            checked.push(p.pid);
        }
        for pid in [0x278, 0x566, 0x5aa, 0xf1b, 0xf3c] {
            assert!(checked.contains(&pid), "{pid:04X}");
        }
    }

    fn wheel_editor(ctx: &Context, pid: u16, readable: bool, choose_trigger: bool) -> App {
        let mut app = App::workspace(ctx);
        let p = &PRODUCTS[&pid];
        let (index, input) = p
            .layout()
            .buttons
            .iter()
            .enumerate()
            .find(|(_, b)| b.input == "ScrollUp")
            .unwrap();
        let kinds = App::assignment_kinds(p, input, None);
        assert!(kinds.contains(&ActionKind::Mouse) && kinds.contains(&ActionKind::Shortcut));
        app.page = Screen::Product;
        app.product.select(p);
        app.hardware.select(pid);
        app.hardware.connected.push(pid);
        app.hardware
            .arrivals
            .insert(pid, crate::catalog::units::Unit::new(pid, b"mouse", 1));
        let dpi = *p
            .controls
            .iter()
            .find(|c| matches!(c, crate::catalog::Control::Dpi { .. }))
            .unwrap();
        app.hardware
            .readings
            .push((dpi, Ok(crate::catalog::Value::Dpi(800, 800)), None));
        app.edit_product_button(index);
        app.product.button_read = ButtonRead::Idle;
        app.product.initial_read = false;
        let target = buttons::Target {
            pid,
            id: 9,
            shift: false,
        };
        let report = if readable {
            Ok(Binding {
                value: 9,
                ..Binding::new(ActionKind::Mouse)
            }
            .encode()
            .unwrap())
        } else {
            Err(
                "Cannot distinguish Standard and HyperShift on input 9 with a fixed layer echo"
                    .into(),
            )
        };
        app.receive_catalog_button(target, report, false, None);
        app.product.draft.binding = if choose_trigger {
            app.propose(assignment::LocalMouse::Scroll(false).action(p.model))
                .unwrap()
        } else {
            Binding {
                value: 104,
                ..Binding::new(ActionKind::Mouse)
            }
        };
        app
    }

    #[test]
    fn desktop_layers_show_inherited_actions_and_explicit_native_overrides() {
        use crate::bindings::keymaps::Action;
        for (pid, id) in [(0x0207, "KEY_Q"), (0x003f, "RightClick"), (0x003e, "KEY_1")] {
            let p = &PRODUCTS[&pid];
            let key = p.layout().buttons.iter().find(|b| b.id == id).unwrap();
            let mut app = App::workspace(&Context::default());
            app.product.select(p);
            let standard = Assignment {
                binding: if pid == 0x0207 {
                    Action::Hold(4).binding()
                } else {
                    Binding {
                        value: 9,
                        ..Binding::new(ActionKind::Shortcut)
                    }
                },
                name: None,
            };
            let native = Assignment {
                binding: crate::product::defaults::binding(pid, id, false).unwrap(),
                name: None,
            };
            app.library
                .products
                .entry(pid)
                .or_default()
                .entries
                .get_mut("Default")
                .unwrap()[0]
                .insert(id.into(), standard);
            let (name, changed, kind) = app.action_at(p, key, false, None);
            assert!(changed);
            assert_eq!(app.action_at(p, key, true, None), (name, false, kind));
            app.library
                .products
                .get_mut(&pid)
                .unwrap()
                .entries
                .get_mut("Default")
                .unwrap()[1]
                .insert(id.into(), native.clone());
            let (name, changed, _) = app.action_at(p, key, true, None);
            assert_eq!(name, assignment_text(&native, p));
            assert!(changed);
            assert!(app.pending.is_none() && app.playback.is_empty());
        }
    }

    #[test]
    fn mouse_button_sessions_show_each_fixed_thumb_switch_without_a_firmware_route() {
        use crate::game_keys::mouse_ports::{self, SIDE};
        let ctx = Context::default();
        configure(&ctx);
        for pid in [0x15, 0x1f, 0x2e, 0x36, 0x3e, 0x3f, 0x40] {
            let buttons = if pid == 0x36 { 6 } else { 12 };
            let p = &PRODUCTS[&pid];
            let mut app = App::workspace(&ctx);
            app.page = Screen::Product;
            app.product.select(p);
            app.hardware.select(pid);
            assert_eq!(input_views(p), ["Top view", SIDE]);
            app.product.view = 1;
            let frame = crate::ui::offscreen_frame(
                &ctx,
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(680., 820.))),
                    ..Default::default()
                },
                |ui| app.input_layout(ui, p),
            );
            let text: Vec<_> = frame
                .shapes
                .into_iter()
                .filter_map(|s| match s.shape {
                    Shape::Text(t) => Some(t.galley.text().to_owned()),
                    _ => None,
                })
                .collect();
            for i in 1..=buttons {
                assert!(text.contains(&i.to_string()), "{pid:04X} {text:?}");
            }
            let mut edited = 0;
            for (index, b) in p.layout().buttons.iter().enumerate() {
                if !b.editable(p) {
                    continue;
                }
                assert!(inputs::route(p, b).is_none());
                let kinds = App::assignment_kinds(p, b, None);
                assert!(
                    kinds.contains(&ActionKind::Shortcut)
                        && kinds.contains(&ActionKind::MacroRepeat)
                );
                assert_eq!(
                    kinds.contains(&ActionKind::Disabled),
                    !mouse_ports::dock(pid) && b.view != SIDE
                );
                assert!(buttons::physical(p, &b.input, &b.view).is_none());
                app.edit_product_button(index);
                assert_eq!(app.product.editing, Some(index));
                edited += 1;
            }
            assert_eq!(edited, buttons + 6);
            assert!(
                app.pending.is_none() && app.playback.is_empty() && !app.foreground_inputs(pid)
            );
        }
    }

    #[cfg(windows)]
    #[test]
    fn epic_mouse_extra_actions_require_a_distinct_translated_opt_in() -> anyhow::Result<()> {
        use crate::{catalog::units::Unit, game_keys::mouse_ports::EPIC_DOCK as DOCK, games::Game};
        let dir = tempfile::tempdir()?;
        let ctx = Context::default();
        configure(&ctx);
        let mut app = App::workspace(&ctx);
        app.test_desktop(&dir);
        let path = dir.path().join("viewer.exe");
        std::fs::write(&path, [])?;
        assert!(
            app.save_game_links(
                [(
                    "viewer.exe".into(),
                    Game {
                        program: Some(path),
                        ..Game::new_link()
                    }
                )]
                .into()
            )
        );
        let p = &PRODUCTS[&DOCK];
        app.page = Screen::Product;
        app.product.select(p);
        app.hardware.select(DOCK);
        app.hardware.connected = vec![DOCK];
        app.hardware.inventory_current = true;
        app.hardware
            .arrivals
            .insert(DOCK, Unit::new(DOCK, b"mouse_ports", 1));
        app.library
            .products
            .entry(DOCK)
            .or_default()
            .entries
            .get_mut("Default")
            .unwrap()[0]
            .insert(
                "KEY_1".into(),
                Assignment {
                    binding: Binding {
                        value: 6,
                        ..Binding::new(ActionKind::Shortcut)
                    },
                    name: None,
                },
            );
        for &language in Language::ALL {
            language.activate();
            let frame = crate::ui::offscreen_frame(
                &ctx,
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(522., 1100.))),
                    ..Default::default()
                },
                |ui| app.key_session_card(ui, p),
            );
            let text: Vec<_> = frame
                .shapes
                .into_iter()
                .filter_map(|s| match s.shape {
                    Shape::Text(t) => {
                        if t.galley.text() == tr("Enable extra actions for this session") {
                            assert!(!t.galley.elided && t.visual_bounding_rect().right() <= 522.);
                        }
                        Some(t.galley.text().to_owned())
                    }
                    _ => None,
                })
                .collect();
            for phrase in [
                "Enable extra actions for this session",
                "Windows keeps the original click, scroll or keystroke. Only this mouse triggers the extra action while the selected program has focus.",
            ] {
                assert!(
                    text.iter().any(|t| t == tr(phrase)),
                    "{language:?} {text:?}"
                );
            }
            assert!(
                !app.foreground_inputs(DOCK) && app.pending.is_none() && app.playback.is_empty()
            );
        }
        Language::English.activate();
        Ok(())
    }

    #[test]
    fn tartarus_editors_keep_the_layer_across_assignment_and_thumbstick_views() {
        let ctx = Context::default();
        configure(&ctx);
        for pid in [0x22b, 0x244] {
            let p = &PRODUCTS[&pid];
            let mut app = App::workspace(&ctx);
            app.page = Screen::Product;
            app.product.select(p);
            app.hardware.select(pid);
            app.hardware.connected.push(pid);
            app.hardware
                .arrivals
                .insert(pid, crate::catalog::units::Unit::new(pid, b"keypad", 1));
            let profiles = app.library.products.entry(p.model).or_default();
            profiles.entries.get_mut(&profiles.selected).unwrap()[0].insert(
                "KEY_SPACEBAR".into(),
                Assignment {
                    binding: Binding::new(ActionKind::HyperShift),
                    name: None,
                },
            );
            app.product.layer = 1;
            let index = |id: &str| p.layout().buttons.iter().position(|b| b.id == id).unwrap();
            app.edit_product_button(index("KEY_SPACEBAR"));
            assert!(app.product.editing.is_none());
            let key = index("KEY_2");
            app.edit_product_button(key);
            assert_eq!(app.product.editing, Some(key));
            assert!(app.product.drawer_open(p));
            assert_eq!(app.product.layer, 1);
            let input = &p.layout().buttons[key];
            app.product.draft.binding = Binding {
                value: 8,
                ..Binding::new(ActionKind::Shortcut)
            };
            let mut labels = Vec::new();
            for _ in 0..3 {
                labels = crate::ui::offscreen_frame(
                    &ctx,
                    RawInput {
                        screen_rect: Some(rect(Pos2::ZERO, 0., 0., 1280., 1024.)),
                        ..Default::default()
                    },
                    |_| app.edit_input(&ctx, p, input),
                )
                .shapes
                .into_iter()
                .filter_map(|s| match s.shape {
                    Shape::Text(t) => Some(t.galley.text().to_owned()),
                    _ => None,
                })
                .collect();
            }
            assert!(
                labels.iter().any(|l| l == "SAVE LOCALLY"),
                "{pid:04X} {labels:?}"
            );
            assert!(
                !labels.iter().any(|l| matches!(
                    l.as_str(),
                    "Switch Keymap" | "HyperShift" | "Joystick" | "Dynamic Keystroke"
                )),
                "{pid:04X} {labels:?}"
            );
            assert!(app.pending.is_none());
            let row = app.function_row(p, None);
            if pid == 0x244 {
                let stick = &p.layout().buttons[index("Joystick")];
                assert!(App::opens_input(p, row, stick, true));
            }
            for direction in ["KEY_UP_ARROW", "KEY_UP_LEFT_ARROW"] {
                let b = &p.layout().buttons[index(direction)];
                assert!(App::opens_input(p, row, b, true));
            }
        }
    }

    #[test]
    fn scroll_drawer_distinguishes_a_mouse_trigger_from_a_local_wheel_output() {
        let ctx = Context::default();
        configure(&ctx);
        for (pid, readable, trigger) in [
            (0x8f, true, true),
            (0x90, false, true),
            (0x90, false, false),
        ] {
            let mut app = wheel_editor(&ctx, pid, readable, trigger);
            let p = &PRODUCTS[&pid];
            let input = &p.layout().buttons[app.product.editing.unwrap()];
            let mut labels = Vec::new();
            for _ in 0..3 {
                let frame = crate::ui::offscreen_frame(
                    &ctx,
                    RawInput {
                        screen_rect: Some(rect(Pos2::ZERO, 0., 0., 1000., 800.)),
                        ..Default::default()
                    },
                    |_| app.edit_input(&ctx, p, input),
                );
                labels = frame
                    .shapes
                    .into_iter()
                    .filter_map(|s| match s.shape {
                        Shape::Text(t) => Some(t.galley.text().to_owned()),
                        _ => None,
                    })
                    .collect();
            }
            let text = labels.join("\n");
            if trigger {
                assert!(
                    text.contains("F13") && !text.contains("Key Recording"),
                    "{text}"
                );
            }
            assert_eq!(
                text.contains("Read the button on the active mouse"),
                !readable && trigger,
                "{text}"
            );
            assert!(
                labels
                    .iter()
                    .any(|s| s == if readable { "SAVE" } else { "SAVE LOCALLY" }),
                "{text}"
            );
            assert_eq!(
                app.shortcuts.proposed_scroll(&app.product.draft.binding),
                trigger
            );
            assert!(app.global_links().is_empty() && app.pending.is_none());
        }
    }

    #[test]
    fn gaming_map_only_marks_selected_shortcuts() {
        use crate::game_input::blocking::Keys;
        let keys = Keys {
            meta: true,
            tab: true,
            ..Default::default()
        };
        for id in [
            "KEY_WINDOWS",
            "KEY_LEFT_WINDOWS",
            "KEY_RIGHT_WINDOWS",
            "KEY_LEFT_ALT",
            "KEY_RIGHT_ALT",
            "KEY_TAB",
        ] {
            assert!(gaming_map_blocked(id, keys), "{id}");
            assert!(!gaming_map_blocked(id, Keys::default()), "{id}");
        }
        for id in ["KEY_F4", "KEY_SPACEBAR", "KEY_APPLICATION", "KEY_A"] {
            assert!(!gaming_map_blocked(id, keys), "{id}");
        }
    }

    #[test]
    fn gaming_map_recognizes_catalog_gui_aliases_without_matching_other_keys() {
        use crate::game_input::blocking::Keys;
        let meta = Keys {
            meta: true,
            ..Default::default()
        };
        for id in ["KEY_WINDOWS", "KEY_LEFT_GUI", "KEY_RIGHT_GUI"] {
            assert!(gaming_map_blocked(id, meta), "{id}");
        }
        for id in [
            "KEY_AFTER_SPACE",
            "KEY_BEFORE_BACKSPACE",
            "KEY_LEFT_ALT",
            "KEY_RIGHT_ALT",
            "KEY_APPLICATION",
            "KEY_TAB",
            "KEY_F4",
        ] {
            assert!(!gaming_map_blocked(id, meta), "{id}");
        }
        let close = Keys {
            close: true,
            ..Default::default()
        };
        for id in ["KEY_LEFT_ALT", "KEY_RIGHT_ALT", "KEY_F4"] {
            assert!(gaming_map_blocked(id, close), "{id}");
        }
        assert!(!gaming_map_blocked("KEY_TAB", close));
    }

    #[test]
    fn wheel_steps_have_no_turbo_but_tilt_and_middle_buttons_stay_holdable() {
        use ActionKind::*;
        for p in PRODUCTS
            .values()
            .filter(|p| p.family == "Mouse" || p.family == "Keyboard")
        {
            for b in p
                .layout()
                .buttons
                .iter()
                .filter(|b| matches!(b.input.as_str(), "ScrollUp" | "ScrollDown"))
            {
                let kinds = App::assignment_kinds(p, b, inputs::route(p, b));
                assert!(
                    !kinds.iter().any(|k| k.is_turbo()),
                    "{:04X} {}",
                    p.pid,
                    b.id
                );
            }
        }
        for (pid, value) in [(0x008f, 9), (0x00a7, 104), (0x00e7, 104)] {
            let p = &PRODUCTS[&pid];
            for id in ["ScrollButton", "RepeatScrollLeft", "RepeatScrollRight"] {
                let b = p.layout().buttons.iter().find(|b| b.id == id).unwrap();
                let kinds = App::assignment_kinds(p, b, inputs::route(p, b));
                assert!(
                    kinds.contains(&TurboMouse) && kinds.contains(&TurboKey),
                    "{pid:04X} {id}"
                );
            }
            let tilt = defaults::binding(pid, "RepeatScrollLeft", false).unwrap();
            assert_eq!((tilt.kind, tilt.value, tilt.count), (TurboMouse, value, 50));
        }
    }

    #[test]
    fn turbo_choices_fit_the_selected_keyboard_report_on_both_layers() {
        use ActionKind::*;
        for pid in [0x0266, 0x0282, 0x02a6] {
            let p = &PRODUCTS[&pid];
            let b = p.layout().buttons.iter().find(|b| b.id == "KEY_A").unwrap();
            let kinds = App::assignment_kinds(p, b, inputs::route(p, b));
            for kind in [Shortcut, Mouse, TurboMouse, TurboKey] {
                let fits = pid == 0x02a6 || kind != TurboKey;
                assert_eq!(kinds.contains(&kind), fits, "{pid:04X} {kind:?}");
                let mut draft = Assignment::default();
                App::select_output(&mut draft, p, kind);
                for i in 0..=1 {
                    if !b.layer_editable(p, i == 1) {
                        continue;
                    }
                    let mut layers = crate::product::Layers::default();
                    layers[i].insert(b.id.clone(), draft.clone());
                    let result = buttons::validate_stored(pid, &layers);
                    assert_eq!(result.is_ok(), fits, "{pid:04X} {i} {kind:?} {result:?}");
                }
            }
        }
    }

    #[test]
    fn software_clutch_uses_capabilities_not_connection_state() {
        for (pid, id) in [(0x67, "DKM_M_01"), (0x91, "DKM_SB_03")] {
            let p = &PRODUCTS[&pid];
            let input = p.layout().buttons.iter().find(|b| b.id == id).unwrap();
            let route = inputs::route(p, input);
            let kinds = App::assignment_kinds(p, input, route);
            assert!(App::software_clutch_card_available(p));
            assert!(App::software_clutch_available(p, input, route, &kinds));
            assert!(!kinds.contains(&ActionKind::DpiClutch));
            let offered = App::clutch_menu_kinds(&kinds, true);
            assert_eq!(
                offered
                    .iter()
                    .filter(|&&kind| kind == ActionKind::DpiClutch)
                    .count(),
                1
            );
            let wheel = p
                .layout()
                .buttons
                .iter()
                .find(|b| b.id == "ScrollUp")
                .unwrap();
            let route = inputs::route(p, wheel);
            let kinds = App::assignment_kinds(p, wheel, route);
            assert!(!App::software_clutch_available(p, wheel, route, &kinds));
        }
    }

    #[test]
    fn software_fly_is_available_only_for_supported_held_mouse_inputs() {
        let p = &PRODUCTS[&0x67];
        let button = p
            .layout()
            .buttons
            .iter()
            .find(|b| b.id == "DKM_M_01")
            .unwrap();
        let route = inputs::route(p, button);
        let kinds = App::assignment_kinds(p, button, route);
        assert!(App::software_fly_available(p, button, route, &kinds));
        assert!(App::software_fly_card_available(p));
        let wheel = p
            .layout()
            .buttons
            .iter()
            .find(|b| b.id == "ScrollUp")
            .unwrap();
        let route = inputs::route(p, wheel);
        let kinds = App::assignment_kinds(p, wheel, route);
        assert!(!App::software_fly_available(p, wheel, route, &kinds));
        assert!(!App::software_fly_card_available(&PRODUCTS[&0x2b3]));
    }

    #[test]
    fn native_clutch_never_gets_the_software_fallback() {
        let p = &PRODUCTS[&0x62];
        assert!(crate::catalog::onboard::MODELS[&p.model].feature("DPI_Clutch"));
        assert!(!App::software_clutch_model(p));
        assert!(!App::software_clutch_card_available(p));
        let original = [ActionKind::Shortcut, ActionKind::Dpi, ActionKind::DpiClutch];
        assert_eq!(App::clutch_menu_kinds(&original, false), original);
        let keyboard = &PRODUCTS[&0x2b3];
        assert!(!App::software_clutch_card_available(keyboard));
    }

    #[test]
    fn keyboard_extra_rows_are_centered() {
        for width in [650., 1220., 1800.] {
            let b = Rect::from_min_size(pos2(20., 30.), vec2(width, 600.));
            for extras in 1_usize..=20 {
                for first in (0..extras).step_by(8) {
                    let last = (first + 7).min(extras - 1);
                    let left = keyboard_extra_rect(b, 406., extras, first);
                    let right = keyboard_extra_rect(b, 406., extras, last);
                    assert!(((left.left() + right.right()) / 2. - b.center().x).abs() < 0.001);
                    assert_eq!(left.height(), 38.);
                    assert_eq!(left.top(), b.top() + 406. + (first / 8) as f32 * 44.);
                    assert!(left.left() >= b.left() && right.right() <= b.right());
                }
            }
        }
    }

    #[test]
    fn fixed_layer_wheel_error_explains_the_focused_profile_without_a_mouse_write() {
        let linked = true;
        for pid in [0x8f, 0x90] {
            let mut page = Page::default();
            page.select(&PRODUCTS[&pid]);
            for (id, shift, write) in [
                (9, false, true),
                (10, false, false),
                (9, true, true),
                (52, false, false),
            ] {
                let target = buttons::Target { pid, id, shift };
                let error = format!(
                    "Cannot distinguish Standard and HyperShift on input {id} with a fixed layer echo"
                );
                let message = page.received(target, Err(error.clone()), write);
                let guide = linked && !shift && id != 52;
                assert_eq!(message.contains(WHEEL_LINK), guide);
                for &language in Language::ALL {
                    language.activate();
                    let display = notice(&message);
                    assert_eq!(display.contains(tr(WHEEL_LINK)), guide, "{display}");
                    if language != Language::English {
                        assert!(
                            !display.contains(WHEEL_LINK) && !display.contains(&error),
                            "{display}"
                        );
                    }
                }
                Language::English.activate();
                assert_eq!(
                    page.received(target, Err("timeout".into()), false),
                    "timeout"
                );
                assert!(page.live.is_none());
            }
        }
    }

    #[test]
    fn translated_assignments_distinguish_physical_keys_from_actions_and_macro_names() {
        Language::Japanese.activate();
        let p = &PRODUCTS[&0xd3];
        let show = |kind, value, name: Option<&str>| {
            let mut binding = Binding::new(kind);
            binding.value = value;
            assignment_text(
                &Assignment {
                    binding,
                    name: name.map(str::to_owned),
                },
                p,
            )
        };
        assert_eq!(show(ActionKind::Shortcut, 76, None), "Delete");
        assert_eq!(
            show(ActionKind::MacroRepeat, 1, None),
            format!("{} × 1", tr("Macro"))
        );
        assert_eq!(
            show(ActionKind::MacroRepeat, 1, Some("Settings")),
            "Settings"
        );
        assert_eq!(show(ActionKind::Disabled, 0, None), tr("Disabled"));
        Language::English.activate();
    }

    #[test]
    fn quote_and_iso_backslash_open_ordinary_drawers_without_unlocking_system_inputs() {
        use crate::game_keys::assignments;
        let mut covered = std::collections::BTreeSet::new();
        for p in PRODUCTS
            .values()
            .filter(|p| p.model == p.pid && assignments::board(p))
        {
            for b in p
                .layout()
                .buttons
                .iter()
                .filter(|b| b.layer_editable(p, false))
            {
                if assignments::protected(p, b) {
                    assert!(!assignments::available(p, b), "{:04X} {}", p.pid, b.id);
                }
                if matches!(b.id.as_str(), "KEY_QUOTE" | "KEY_NON_US_BACKSLASH") {
                    covered.insert(p.model);
                    let kinds = App::assignment_kinds(p, b, inputs::route(p, b));
                    for k in [
                        ActionKind::MacroRepeat,
                        ActionKind::Shortcut,
                        ActionKind::Mouse,
                        ActionKind::Media,
                        ActionKind::Disabled,
                    ] {
                        assert!(kinds.contains(&k), "{:04X} {} {k:?}", p.pid, b.id);
                    }
                }
            }
        }
        for pid in [0x203, 0x24f, 0x24a, 0x24b, 0x256, 0x26a, 0x28c] {
            assert!(covered.contains(&pid));
        }
        for u in [
            41, 57, 70, 71, 72, 83, 101, 224, 225, 226, 227, 228, 229, 230, 231,
        ] {
            assert!(!assignments::ordinary_key(u));
        }
        for pid in [0x203, 0x269] {
            let p = &PRODUCTS[&pid];
            let key = p
                .layout()
                .buttons
                .iter()
                .find(|key| key.id == "KEY_CAPS_LOCK")
                .unwrap();
            assert!(assignments::protected(p, key));
            assert_eq!(buttons::stored_address(p, key).is_some(), pid == 0x269);
        }
    }
    #[test]
    fn basilisk_mobile_third_side_button_accepts_an_extended_key_without_modifiers() {
        for pid in [0xd3, 0xd4] {
            let p = &PRODUCTS[&pid];
            let input = p
                .layout()
                .buttons
                .iter()
                .find(|b| b.id == "DKM_SB_210")
                .unwrap();
            assert!(input.layer_editable(p, false) && input.assignment_allowed(p));
            let route = inputs::route(p, input);
            assert!(route.is_none() && !crate::game_keys::assignments::available(p, input));
            let kinds = App::assignment_kinds(p, input, route);
            assert!(kinds.contains(&ActionKind::Mouse) && kinds.contains(&ActionKind::Shortcut));
            let binding = crate::hotkeys::Chord {
                usage: 104,
                mods: 0,
            }
            .binding();
            assert!(defaults::allows_extra(p, &input.id, false, &binding));
            let mut layers = crate::product::Layers::default();
            layers[0].insert(
                input.id.clone(),
                Assignment {
                    binding,
                    name: None,
                },
            );
            buttons::validate_stored(pid, &layers).unwrap();
        }
    }

    #[test]
    fn phased_macro_clears_hidden_repeat_mode_in_local_customize() {
        let (p, input, route) = PRODUCTS
            .values()
            .find_map(|p| {
                p.layout().buttons.iter().find_map(|b| {
                    let route = inputs::route(p, b)?;
                    (route.local() && !route.pulse() && b.accepts_macro(p, false))
                        .then_some((p, b, route))
                })
            })
            .unwrap();
        let library = [
            crate::catalog::onboard::local::desktop::held_chord(&Sequence {
                name: "Hold".into(),
                steps: vec![Step::Down(4)],
            })
            .unwrap(),
        ];
        let mut draft = Assignment {
            binding: Binding::new(ActionKind::MacroToggle),
            name: Some(library[0].name.clone()),
        };
        let kinds = App::assignment_kinds(p, input, Some(route));
        let _ = crate::ui::offscreen_frame(&Context::default(), Default::default(), |ui| {
            App::binding_controls(
                ui,
                p,
                input,
                &mut draft,
                &library,
                Some(route),
                (
                    &kinds,
                    SoftwareSensitivity {
                        clutch: false,
                        current_clutch: false,
                        fly: false,
                        current_fly: false,
                    },
                ),
            );
        });
        assert_eq!(draft.binding.kind, ActionKind::MacroRepeat);
        assert_eq!(draft.binding.count, 1);
        crate::catalog::onboard::local::validate(route, &draft, &library).unwrap();
    }

    #[test]
    fn software_macro_inputs_can_store_the_trigger_but_never_a_macro() {
        let mut models = std::collections::BTreeSet::new();
        for p in PRODUCTS.values() {
            for b in &p.layout().buttons {
                if !crate::catalog::onboard::MODELS
                    .get(&p.model)
                    .is_some_and(|s| {
                        s.slots > 0
                            && (!s.feature("macroGroup") || s.feature("noMacros"))
                            && s.feature("keyboardGroup")
                    })
                    || !defaults::menu(p.model, &b.id)
                        .is_some_and(|m| m.has("MACRO") && m.has("KEYBOARD_FUNCTION"))
                    || inputs::route(p, b).is_some()
                    || !b.layer_editable(p, false)
                    || !b.assignment_allowed(p)
                {
                    continue;
                }
                assert!(b.requires_macro_shortcut(p));
                models.insert(p.model);
                let kinds = App::assignment_kinds(p, b, inputs::route(p, b));
                assert!(b.accepts_macro(p, false));
                assert!(
                    kinds.contains(&ActionKind::MacroRepeat)
                        && kinds.contains(&ActionKind::Shortcut)
                );
                if crate::catalog::onboard::spec(p.pid).is_some() {
                    let mut layers = crate::product::Layers::default();
                    let key = crate::hotkeys::Chord {
                        usage: 104,
                        mods: 0,
                    };
                    layers[0].insert(
                        b.id.clone(),
                        Assignment {
                            binding: key.binding(),
                            name: None,
                        },
                    );
                    buttons::validate_stored(p.pid, &layers)
                        .unwrap_or_else(|e| panic!("{} {} {e:#}", p.name, b.id));
                    layers[0].get_mut(&b.id).unwrap().binding =
                        Binding::new(ActionKind::MacroRepeat);
                    assert!(buttons::validate_stored(p.pid, &layers).is_err());
                }
            }
        }
        assert!(models.contains(&0xc0) && models.contains(&0xde));
    }

    #[test]
    fn single_key_choice_only_edits_the_draft_on_viper_v3_pro() {
        for pid in [0xc0, 0xc1] {
            let ctx = Context::default();
            let mut app = App::workspace(&ctx);
            let p = &PRODUCTS[&pid];
            app.hardware.select(pid);
            app.product.select(p);
            app.page = Screen::Product;
            app.product.editing = p.layout().buttons.iter().position(|b| b.input == "Button4");
            let seq = crate::bindings::Sequence {
                name: "Example".into(),
                steps: vec![Step::Down(4), Step::Delay(10), Step::Up(4)],
            };
            app.library.macros = vec![seq.clone()];
            app.macro_library_changed();
            app.select_desktop_macro(
                Some(seq.name.clone()),
                crate::bindings::playback::Playback::Once,
            );
            let current = Binding::new(ActionKind::MacroRepeat);
            let mut draw = |events| {
                let mut draft = None;
                let frame = crate::ui::offscreen_frame(
                    &ctx,
                    RawInput {
                        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(400., 900.))),
                        events,
                        ..Default::default()
                    },
                    |ui| {
                        draft = app.assignment_actions(
                            ui,
                            false,
                            profiles::Group::Catalog(p.model).editor_pid(),
                            &current,
                            false,
                        );
                    },
                );
                (frame, draft)
            };
            let (frame, draft) = draw(Vec::new());
            assert!(draft.is_none());
            let pos = frame
                .shapes
                .into_iter()
                .find_map(|s| match s.shape {
                    Shape::Text(t) if t.galley.text().contains("Use keyboard function") => {
                        Some(t.visual_bounding_rect().center())
                    }
                    _ => None,
                })
                .expect("simple tap should offer a keyboard assignment");
            let click = |pressed| Event::PointerButton {
                pos,
                pressed,
                button: PointerButton::Primary,
                modifiers: Modifiers::NONE,
            };
            assert!(
                draw(vec![Event::PointerMoved(pos), click(true)])
                    .1
                    .is_none()
            );
            let key = draw(vec![click(false)]).1.unwrap();
            assert_eq!(key.encode().unwrap(), [2, 2, 0, 4, 0, 0, 0]);
            assert_eq!(app.library.macros, [seq]);
            assert!(app.shortcuts.panel().is_none());
            assert!(app.global_links().is_empty());
            assert!(app.pending.is_none());
        }
    }

    #[test]
    fn customize_routes_a_viper_search_result_to_review_without_uploading() {
        let mut app = App::workspace(&Context::default());
        let p = &PRODUCTS[&0xc1];
        let button = p
            .layout()
            .buttons
            .iter()
            .find(|b| b.input == "Button5")
            .unwrap();
        let left = p
            .layout()
            .buttons
            .iter()
            .find(|b| b.input == "LeftClick")
            .unwrap();
        assert!(!left.accepts_macro(p, false));
        app.product.draft = Assignment {
            binding: Binding::new(ActionKind::MacroRepeat),
            name: Some("Example".into()),
        };
        app.route_catalog_macro(p, button);
        assert_eq!(app.shortcuts.panel(), Some(assignment::Extra::DesktopMacro));
        assert!(app.shortcuts.unfinished());
        assert!(app.global_links().is_empty());
        assert!(app.pending.is_none());
    }

    #[test]
    fn imported_mouse_assignments_offer_review_without_activating_on_open() {
        let ctx = Context::default();
        configure(&ctx);
        let mut app = App::workspace(&ctx);
        let p = &PRODUCTS[&0xa7];
        app.hardware.connected.push(p.pid);
        app.hardware.plates.insert(p.pid, 6);
        let profiles = app.library.products.entry(p.model).or_default();
        profiles.entries.get_mut(&profiles.selected).unwrap()[0].insert(
            "side-2-KEY_2".into(),
            Assignment {
                binding: Binding::new(ActionKind::Disabled),
                name: None,
            },
        );
        let frame = crate::ui::offscreen_frame(
            &ctx,
            RawInput {
                screen_rect: Some(rect(Pos2::ZERO, 0., 0., 420., 320.)),
                ..Default::default()
            },
            |ui| app.local_activation(ui, p),
        );
        assert!(frame.shapes.iter().any(|shape| matches!(&shape.shape,Shape::Text(t) if t.galley.text().starts_with("Activate local assignments"))));
        assert!(app.pending.is_none() && !app.live_catalog_profile(p.pid));
        let set = app.library.products.get_mut(&p.model).unwrap();
        set.onboard.insert(1, set.selected.clone());
        let frame =
            crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| app.local_activation(ui, p));
        assert!(!frame.shapes.iter().any(|shape| matches!(&shape.shape,Shape::Text(t) if t.galley.text().starts_with("Activate local assignments"))));
    }

    #[test]
    fn local_profile_macro_review_is_one_selection_only_and_can_be_previewed() {
        use crate::{
            bindings::{Sequence, Step},
            catalog::{buttons::live::Activation, units::Unit},
        };
        let mut app = App::workspace(&Context::default());
        let p = &PRODUCTS[&0x85];
        let unit = Unit::new(p.pid, b"basilisk", 1);
        app.product.select(p);
        app.hardware.connected.push(p.pid);
        app.hardware.arrivals.insert(p.pid, unit);
        let set = app.library.products.entry(p.model).or_default();
        let mut layers = crate::product::Layers::default();
        layers[0].insert(
            "Button4".into(),
            Assignment {
                binding: Binding::new(ActionKind::MacroRepeat),
                name: Some("Spell".into()),
            },
        );
        set.entries.insert("Imported".into(), layers);
        set.selected = "Imported".into();
        app.library.macros.push(Sequence {
            name: "Spell".into(),
            steps: vec![Step::Down(4), Step::Up(4)],
        });
        let plan = app.manual_plan(p, "Imported").unwrap().unwrap();
        let request = || Box::new(Activation::new(plan.clone(), unit, "Imported".into()));
        assert!(app.current_catalog_activation(&request()));
        app.confirmation = Some(Job::ActivateButtons(request()));
        app.resolve_confirmation(false);
        assert!(app.pending.is_none() && app.confirmation.is_none());
        app.preview_catalog_profile(p, "Imported");
        assert!(app.catalog_preview(p.pid));
        assert!(!app.live_catalog_profile(p.pid));
        assert!(app.current_catalog_activation(&request()));

        app.hardware
            .arrivals
            .insert(p.pid, Unit::new(p.pid, b"basilisk", 2));
        assert!(!app.current_catalog_activation(&request()));
        app.hardware.arrivals.insert(p.pid, unit);
        app.hardware.radios.insert(p.pid, 0xa4);
        assert!(!app.current_catalog_activation(&request()));
        app.hardware.radios.clear();
        app.library.products.get_mut(&p.model).unwrap().selected = "Default".into();
        assert!(!app.current_catalog_activation(&request()));
        let set = app.library.products.get_mut(&p.model).unwrap();
        set.selected = "Imported".into();
        set.onboard.insert(1, "Imported".into());
        assert!(!app.current_catalog_activation(&request()));
        app.library
            .products
            .get_mut(&p.model)
            .unwrap()
            .onboard
            .clear();
        assert!(app.current_catalog_activation(&request()));
        app.library.macros.last_mut().unwrap().steps = vec![Step::Down(5), Step::Up(5)];
        assert!(!app.current_catalog_activation(&request()));
        app.confirmation = Some(Job::ActivateButtons(request()));
        app.resolve_confirmation(true);
        assert!(app.pending.is_none() && app.confirmation.is_none());
        assert_eq!(
            app.desk.message.as_deref(),
            Some("The profile changed. Select it again to review macro uploads.")
        );
    }

    #[test]
    fn local_profile_activation_rejects_a_late_plate_swap() {
        let mut app = App::workspace(&Context::default());
        let p = &PRODUCTS[&0xa7];
        app.hardware.connected.push(p.pid);
        app.hardware.plates.insert(p.pid, 6);
        app.product.select(p);
        let profiles = app.library.products.entry(p.model).or_default();
        let previous = profiles.selected.clone();
        let mut keys = crate::product::Layers::default();
        keys[0].insert(
            "side-2-KEY_2".into(),
            crate::product::Assignment {
                binding: Binding::from_report(&[2, 2, 0, 33, 0, 0, 0]).unwrap(),
                name: None,
            },
        );
        profiles.entries.insert("Game".into(), keys);
        let request = crate::catalog::buttons::live::Request {
            plan: crate::catalog::buttons::live::Plan::manual(
                p,
                profiles,
                "Game",
                Some(6),
                None,
                &[],
                false,
            )
            .unwrap()
            .unwrap(),
            focus: None,
        };
        assert!(request.focus.is_none());
        assert_eq!(request.plan.selection(), Some("Game"));
        assert_eq!(request.plan.key_count(), 1);
        assert_eq!(app.library.products[&p.model].selected, previous);
        let pending = request.plan.clone();
        app.hardware.plates.insert(p.pid, 12);
        app.activate_catalog_inputs(request.plan);
        assert!(app.pending.is_none());
        assert!(app.desk.message.is_some());
        assert_eq!(app.library.products[&p.model].selected, previous);
        app.hardware.plates.insert(p.pid, 6);
        app.library
            .products
            .get_mut(&p.model)
            .unwrap()
            .entries
            .get_mut("Game")
            .unwrap()[0]
            .clear();
        app.desk.message = None;
        app.live_buttons_applied(pending);
        assert!(app.desk.message.is_some());
        assert_eq!(app.library.products[&p.model].selected, previous);
        assert!(!app.live_catalog_profile(p.pid));
    }
    #[test]
    fn explicit_local_editing_does_not_require_saving_any_slots() {
        let mut app = App::workspace(&Context::default());
        for pid in [0xa7, 0x203] {
            let p = &PRODUCTS[&pid];
            app.hardware.connected.push(pid);
            app.product.select(p);
            let set = app.library.products.entry(p.model).or_default();
            let name = set.selected.clone();
            assert!(set.onboard.is_empty());
            app.preview_catalog_profile(p, &name);
            assert!(app.catalog_preview(pid));
            assert!(!app.catalog_inactive(pid, false));
            app.select_catalog_profile(p, &name);
            assert!(!app.catalog_preview(pid));
            assert!(app.library.products[&p.model].onboard.is_empty());
        }
    }
    #[test]
    fn desktop_macro_drafts_reopen_for_approval_without_arming_a_trigger() {
        let mut app = App::workspace(&Context::default());
        for pid in [0xc0, 0xc1, 0xde, 0xdf] {
            let p = &PRODUCTS[&pid];
            let (i, input) = p
                .layout()
                .buttons
                .iter()
                .enumerate()
                .find(|(_, b)| b.input == "Button4")
                .unwrap();
            assert!(input.requires_macro_shortcut(p));
            app.product.select(p);
            app.hardware.select(pid);
            app.page = Screen::Product;
            let binding = Binding {
                kind: ActionKind::MacroRepeat,
                count: 3,
                value: 0,
                ..Default::default()
            };
            let mut profiles = Profiles::default();
            profiles.entries.get_mut(&profiles.selected).unwrap()[0].insert(
                input.id.clone(),
                Assignment {
                    binding,
                    name: Some("Example".into()),
                },
            );
            assert!(profiles.validate());
            let bytes = serde_json::to_vec(&profiles).unwrap();
            app.library
                .products
                .insert(p.model, serde_json::from_slice(&bytes).unwrap());
            let (label, active, _) = app.input_details(p, input);
            assert!(label.starts_with("Draft") && label.contains("Example"));
            assert!(!active);
            app.edit_product_button(i);
            assert_eq!(app.shortcuts.panel(), Some(assignment::Extra::DesktopMacro));
            assert!(!app.assignment_pending());
            assert!(!app.shortcuts.proposed());
            assert!(app.global_links().is_empty() && app.pending.is_none());
            app.product.close_assignment();
            app.reset_assignment_link();
        }
    }
    #[test]
    fn stored_button_followup_needs_a_live_save_and_fresh_active_slot() {
        let review = || {
            let mut app = App::workspace(&Context::default());
            let (library, plan) = crate::catalog::onboard::button_slot_sample().unwrap();
            let t = plan.target();
            let action = plan.binding().encode().unwrap();
            let p = &PRODUCTS[&t.pid];
            let key = library.products[&p.model].stored_slots[&plan.slot()].clone();
            app.page = Screen::Product;
            app.library = library;
            app.hardware.connected.push(t.pid);
            app.hardware.select(t.pid);
            app.product.select(p);
            app.catalog_slot(t.pid, key.id, Some(key.clone()));
            (app, t, action, key, plan)
        };
        let (mut app, t, action, _, plan) = review();
        app.receive_catalog_button(t, Ok(action), false, Some(plan));
        assert!(
            app.confirmation.is_none(),
            "a read must never offer a write"
        );
        let (mut app, t, _, _, plan) = review();
        app.receive_catalog_button(t, Err("timeout".into()), true, Some(plan));
        assert!(app.confirmation.is_none());
        let (mut app, t, action, _, plan) = review();
        let p = &PRODUCTS[&t.pid];
        app.receive_catalog_button(t, Ok(action), true, Some(plan));
        let Some(Job::StoreButton(ticket)) = &app.confirmation else {
            panic!("missing linked slot review");
        };
        assert!(!ticket.approved());
        let prompt = app.stored_button_message(ticket);
        for detail in [
            p.name,
            "Slot 2",
            "Stored",
            "Default",
            "Standard",
            "Wheel up → Scroll left",
        ] {
            assert!(prompt.contains(detail), "{detail} missing from {prompt}");
        }
        app.resolve_confirmation(false);
        assert!(app.confirmation.is_none() && app.pending.is_none());
        assert_eq!(app.product.live, Some((t, action)));
        assert_eq!(
            app.library.products[&p.model].entries["Default"][0]["ScrollUp"]
                .binding
                .encode()
                .unwrap(),
            action
        );
        let (mut app, t, action, _, plan) = review();
        app.receive_catalog_button(t, Ok(action), true, Some(plan));
        assert!(app.confirmation.is_some());
        app.product.preview = true;
        app.resolve_confirmation(true);
        assert!(app.pending.is_none() && app.desk.message.is_some());
        let (mut app, t, action, _, plan) = review();
        app.receive_catalog_button(t, Ok(action), true, Some(plan));
        assert!(app.confirmation.is_some());
        app.hardware.plates.insert(t.pid, 6);
        app.recheck_device_context();
        assert!(app.confirmation.is_none() && app.pending.is_none());
        assert!(app.product.live.is_none());
        let (mut app, t, action, mut other, plan) = review();
        app.receive_catalog_button(t, Ok(action), true, Some(plan));
        assert!(app.confirmation.is_some());
        other.identity = Some([19; 16]);
        app.catalog_slot(t.pid, other.id, Some(other));
        app.resolve_confirmation(true);
        assert!(app.pending.is_none() && app.desk.message.is_some());
        app.receive_catalog_button(
            t,
            Ok(action),
            true,
            Some(crate::catalog::onboard::button_slot_sample().unwrap().1),
        );
        assert!(app.confirmation.is_none());
        assert!(
            app.hardware.message.contains("slot 2") && app.hardware.message.contains("Review save")
        );
    }
    #[test]
    fn same_name_in_a_different_onboard_profile_remains_a_preview() {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        let pid = 0xcc;
        let p = &PRODUCTS[&pid];
        app.hardware.connected.push(pid);
        app.hardware.select(pid);
        app.product.select(p);
        let set = app.library.products.entry(p.model).or_default();
        set.onboard.insert(2, set.selected.clone());
        let mut key = Slot {
            id: 2,
            label: "Stored".into(),
            identity: Some([5; 16]),
        };
        set.stored_slots.insert(2, key.clone());
        assert!(app.catalog_preview(pid));
        app.catalog_slot(pid, 2, Some(key.clone()));
        assert!(!app.catalog_preview(pid));
        app.product.preview = true;
        assert!(app.catalog_preview(pid));
        assert!(!app.catalog_inactive(pid, false));
        app.product.select(&PRODUCTS[&0xa7]);
        assert!(app.catalog_preview(pid));
        assert!(!app.catalog_inactive(pid, false));
        app.product.select(p);
        app.product.preview = false;
        key.identity = Some([6; 16]);
        app.catalog_slot(pid, 2, Some(key));
        assert!(app.catalog_preview(pid));
        assert!(app.catalog_inactive(pid, false));
        assert_eq!(app.linked_catalog_slot(pid), None);
        assert_eq!(app.active_catalog_slot(pid), Some(2));
    }
    #[test]
    fn opening_a_catalog_binding_only_requests_reads_and_never_retries_automatically() {
        let mut page = Page::default();
        let target = buttons::Target {
            pid: 0xa7,
            id: 65,
            shift: true,
        };
        page.start_assignment(1);
        assert!(matches!(
            page.next_read(target, false, true),
            Some(Job::Inspect(0xa7))
        ));
        assert!(
            matches!(page.next_read(target, true, false), Some(Job::Button(t, None, None)) if t == target)
        );
        page.received(target, Err("No reply".into()), false);
        assert!(page.next_read(target, true, false).is_none());
        page.start_assignment(1);
        assert!(matches!(
            page.next_read(target, false, true),
            Some(Job::Inspect(_))
        ));
        assert!(page.next_read(target, false, true).is_none());
        assert!(page.next_read(target, true, false).is_none());
    }
    #[test]
    fn tiny_thumb_switches_keep_distinct_legends_and_leave_assignment_names_alone() {
        let ctx = Context::default();
        configure(&ctx);
        let _ = crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
            for (name, initial) in [("Cycle keymap", "M"), ("Cycle profile", "P")] {
                let tiny = keycap_line(ui, name, 16., Some(name), INK);
                assert!(!tiny.elided);
                assert_eq!(tiny.text(), initial);
                assert_eq!(
                    keycap_line(ui, name, 32., Some(name), INK).text(),
                    short_label(name)
                );
                assert_eq!(keycap_line(ui, name, 16., None, INK).text(), name);
            }
        });
    }

    #[test]
    fn catalog_tabs_and_keycaps_fit_at_the_workspace_width() {
        let ctx = Context::default();
        configure(&ctx);
        let mut app = App::workspace(&ctx);
        for p in PRODUCTS.values().filter(|p| {
            p.variant == "Main"
                || crate::product::legacy_keyboard_layout(p.model).is_some()
                || crate::game_keys::assignments::mouse(p)
        }) {
            let input = RawInput {
                screen_rect: Some(rect(Pos2::ZERO, 0., 0., 1280., 910.)),
                ..Default::default()
            };
            let frame = crate::ui::offscreen_frame(&ctx, input, |ui| {
                app.product_header(ui, Pos2::ZERO, p);
                if p.family == "Mouse" {
                    return;
                }
                let keys = p.layout().buttons.iter().enumerate().collect::<Vec<_>>();
                let board = boards::Board::new(
                    ui,
                    p.model,
                    rect(Pos2::ZERO, 60., 184., 1160., 336.),
                    &keys,
                );
                for (i, key) in keys {
                    if boards::group(p.model, &key.id).map_or(key.x.is_none(), |g| g.multi()) {
                        continue;
                    }
                    let bounds = board.bounds(i);
                    let line = keycap_line(ui, &key.label, bounds.width(), Some(&key.label), INK);
                    assert!(
                        !line.elided
                            && line.size().x <= bounds.width() - 3.
                            && line.size().y <= bounds.height() - 1.,
                        "{} · {} · {:?} inside {bounds:?}",
                        p.name,
                        key.label,
                        line.size()
                    );
                }
            });
            let current = frame
                .shapes
                .iter()
                .find_map(|s| match &s.shape {
                    Shape::Rect(r) if r.fill == GREEN => Some(r.rect),
                    _ => None,
                })
                .unwrap();
            let tabs = p.tabs();
            assert!(
                frame.shapes.iter().any(
                    |s| matches!(&s.shape,Shape::Text(t) if t.galley.text()=="?" && t.pos.x>1120.)
                ),
                "Missing Overview shortcut on {}",
                p.name
            );
            for (i, tab) in tabs[..(tabs.len() - 1).max(1)].iter().enumerate() {
                let name = tab.to_uppercase();
                let label = frame
                    .shapes
                    .iter()
                    .find_map(|s| match &s.shape {
                        Shape::Text(t) if t.galley.text() == name => {
                            Some(Rect::from_min_size(t.pos, t.galley.size()))
                        }
                        _ => None,
                    })
                    .unwrap_or_else(|| panic!("Missing {tab} on {}", p.name));
                assert!(
                    label.left() > 310. && label.right() < 1120.,
                    "{} · {tab}",
                    p.name
                );
                if i == 0 {
                    assert!(
                        current.shrink2(vec2(9., 3.)).contains_rect(label),
                        "{} · {tab}",
                        p.name
                    );
                }
            }
        }
    }

    #[test]
    fn outlines_exclude_the_empty_area_around_a_tilted_button() {
        let mut cap = [pos2(3., 1.), pos2(6., 0.), pos2(5., 3.), pos2(1., 4.)];
        for _ in 0..2 {
            assert!(plates::inside_cap(&cap, pos2(3., 2.)));
            assert!(!plates::inside_cap(&cap, pos2(1., 1.)));
            cap.reverse();
        }
    }
    #[test]
    fn shared_controller_templates_do_not_create_phantom_buttons() {
        let p = &PRODUCTS[&0x1013];
        assert!(!p.can_assign());
        assert!(p.tabs().contains(&"Customize"));
        let mut profiles = Profiles::default();
        let layers = profiles.entries.get_mut(&profiles.selected).unwrap();
        layers[1].insert("BUTTON_M1".into(), Assignment::default());
        let missing = unavailable_inputs(p, &profiles);
        assert_eq!(missing.len(), 1);
        assert_eq!((missing[0].0, missing[0].1), (1, "BUTTON_M1"));
    }

    #[test]
    fn room_tabs_open_their_actual_controls() {
        for pid in [780, 781, 782, 783, 784, 790, 791] {
            let tabs = PRODUCTS[&pid].tabs();
            assert!(tabs.contains(&"Lighting"), "{pid} {tabs:?}");
            assert_eq!(
                tabs.contains(&"Customized"),
                pid == crate::catalog::room_lights::STRIP
            );
        }
        assert_eq!(PRODUCTS[&0x301].tabs().first(), Some(&"Home"));
        assert_eq!(
            PRODUCTS[&crate::pairing::DOCK_PRO].tabs().first(),
            Some(&"Customize")
        );
    }

    #[test]
    fn every_editable_control_has_a_reachable_section() {
        for p in PRODUCTS.values() {
            let mut page = Page::default();
            page.select(p);
            let tabs = p.tabs();
            assert_eq!(page.section, 0);
            assert_eq!(tabs.last(), Some(&"Overview"));
            for tab in &tabs[..tabs.len() - 1] {
                assert!(
                    (*tab == "Customize" && p.can_assign())
                        || crate::game_keys::section(p) == Some(*tab)
                        || (*tab == "Customize" && crate::catalog::gaming::software(p))
                        || DevicePanel::resolve(p, tab).is_some()
                        || (*tab == "Demo"
                            && crate::catalog::levels::surround::demo(p.pid).is_some())
                        || p.controls.iter().any(|c| c.tab_for(p.pid) == *tab)
                        || crate::panels::for_tab(p.model, tab)
                            .iter()
                            .any(|g| !g.fields.is_empty()
                                || crate::catalog::system::screen::handles(p.pid, &g.title)),
                    "{:04X} {tab}",
                    p.pid
                );
            }
            for c in &p.controls {
                assert!(tabs.contains(&c.tab_for(p.pid)));
            }
            if !p.layout().buttons.is_empty() {
                assert!(tabs.contains(&"Customize"));
            }
        }
    }
}
