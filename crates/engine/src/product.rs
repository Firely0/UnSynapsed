//! Product-specific input inventories are data only. A layout can never opt a
//! connection into a HID command. Profiles follow the model across transports.
use crate::{
    bindings::{Binding, describe},
    catalog::Product,
};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, sync::LazyLock};

pub mod defaults;
pub mod function_row;
mod imported;
pub(crate) mod legacy;
mod portable;
pub use portable::aspect as portable_aspect;

/// Reuse standard key positions and desktop events, never another model's
/// firmware protocol, profile storage, artwork or lighting.
pub fn legacy_keyboard_layout(model: u16) -> Option<u16> {
    match model {
        0x011a | 0x011b => Some(0x0203),
        0x0019 | 0x0023 | 0x002b | 0x011c | 0x021a | 0x021b => Some(0x0209),
        0x0102 | 0x0105 | 0x0106 | 0x0109 | 0x010b | 0x010d | 0x010e | 0x010f | 0x0110 | 0x0118
        | 0x0119 | 0x011f | 0x0200 | 0x0202 | 0x0204 | 0x020d | 0x020e | 0x0214 | 0x0217
        | 0x0219 | 0x021f => Some(0x0216),
        _ => portable::template(model),
    }
}

#[derive(Clone, Debug, Deserialize)]
pub struct Input {
    pub id: String,
    pub input: String,
    pub label: String,
    pub side: String,
    pub enabled: bool,
    pub view: String,
    pub x: Option<f32>,
    pub y: Option<f32>,
    pub w: Option<f32>,
    pub h: Option<f32>,
}

impl Input {
    pub fn assignment_allowed(&self, product: &Product) -> bool {
        self.editable(product)
            && crate::catalog::headset::input(product, &self.id).is_none()
            && crate::catalog::onboard::inputs::route(product, self).is_none_or(|r| r.local())
    }

    pub fn layer_editable(&self, p: &Product, shift: bool) -> bool {
        if !self.editable(p) {
            return false;
        }
        if let Some(route) = crate::catalog::onboard::inputs::route(p, self) {
            return !shift || route.local_layers(p.model);
        }
        if crate::catalog::headset::input(p, &self.id).is_some() {
            return !shift;
        }
        defaults::menu(p.model, &self.id).is_some_and(|menu| {
            !menu.fixed() && (!shift || (!menu.locked && p.family != "Gamepad"))
        })
    }
    /// A model may store a keyboard trigger without having a macro bank.
    /// The captured per-switch menu still decides which actions are allowed.
    pub fn macro_shortcut(&self, p: &Product) -> bool {
        crate::catalog::onboard::inputs::route(p, self).is_none()
            && defaults::menu(p.model, &self.id)
                .is_some_and(|m| m.has("MACRO") && m.offers(crate::bindings::ActionKind::Shortcut))
            && crate::catalog::onboard::MODELS
                .get(&p.model)
                .is_none_or(|s| s.feature("keyboardGroup"))
    }
    pub fn requires_macro_shortcut(&self, p: &Product) -> bool {
        crate::catalog::onboard::MODELS
            .get(&p.model)
            .is_some_and(|s| s.slots > 0 && !s.allows_macro_bindings())
            && !crate::game_keys::assignments::available(p, self)
            && self.macro_shortcut(p)
    }
    pub fn offers_macro(&self, p: &Product) -> bool {
        if let Some(r) = crate::catalog::onboard::inputs::route(p, self) {
            return r.local();
        }
        defaults::menu(p.model, &self.id).is_some_and(|menu| menu.has("MACRO"))
            && (crate::game_keys::assignments::available(p, self)
                || crate::catalog::onboard::MODELS
                    .get(&p.model)
                    .is_none_or(|s| s.allows_macro_bindings())
                || self.requires_macro_shortcut(p))
    }
    pub fn accepts_macro(&self, p: &Product, shift: bool) -> bool {
        self.assignment_allowed(p) && self.layer_editable(p, shift) && self.offers_macro(p)
    }

    pub fn editable(&self, product: &Product) -> bool {
        self.enabled
            && !product.controller_mode_only()
            && !(product.family == "Mouse" && self.input == "LeftClick")
            && (legacy_keyboard_layout(product.model).is_none()
                || crate::game_keys::assignments::keyboard_input(product.model, &self.id).is_some())
    }
}

#[derive(Default, Debug, Deserialize)]
pub struct Layout {
    pub tabs: Vec<String>,
    pub buttons: Vec<Input>,
}

/// Decode a build-time table once, then discard the temporary JSON buffer.
pub fn embedded_json<T: serde::de::DeserializeOwned>(packed: &'static [u8]) -> T {
    let raw = snap::raw::Decoder::new()
        .decompress_vec(packed)
        .expect("Invalid compressed product table");
    serde_json::from_slice(&raw).expect("Invalid product table")
}

pub static LAYOUTS: LazyLock<BTreeMap<u16, Layout>> = LazyLock::new(|| {
    embedded_json(include_bytes!(concat!(
        env!("OUT_DIR"),
        "/layouts.json.snap"
    )))
});
static EMPTY: LazyLock<Layout> = LazyLock::new(Layout::default);

impl Product {
    pub fn can_assign(&self) -> bool {
        self.layout().buttons.iter().any(|b| b.editable(self))
    }

    /// Build the lowercase text once per connection. Do not deserialize or allocate
    /// hundreds of setting lists on every search frame.
    pub fn matches_setting(&self, query: &str) -> bool {
        use crate::catalog::Control;
        static INDEX: LazyLock<BTreeMap<u16, String>> = LazyLock::new(|| {
            crate::catalog::PRODUCTS
                .values()
                .map(|p| {
                    let mut names = Vec::new();
                    if (p.dedicated() && p.family == "Mouse")
                        || p.controls.iter().any(|c| {
                            matches!(
                                c,
                                Control::Surface | Control::SurfaceTracking | Control::Tracking
                            )
                        })
                    {
                        names.extend([
                            "LOD",
                            "lift-off distance",
                            "lift off distance",
                            "liftoff distance",
                            "lift-off range",
                        ]);
                    }
                    if crate::catalog::system::screen::laptop_rate(p.pid).is_some() {
                        names.push(crate::catalog::system::screen::RATE);
                    }
                    if p.pid == crate::catalog::kraken::INLINE {
                        // Windows identifies the bundled adapter by its USB
                        // product string, without the retail headset name.
                        names.extend([
                            "Razer Kraken TE",
                            "RZ04-02051000",
                            "Razer USB Audio Controller - Game",
                            "Razer USB Audio Controller - Chat",
                            "Game/Chat balance",
                        ]);
                    }
                    for tab in p.tabs() {
                        names.push(tab);
                        if tab == "Demo"
                            && let Some(title) = crate::catalog::levels::surround::demo(p.pid)
                        {
                            names.push(title);
                        }
                        for panel in crate::panels::for_tab(p.model, tab) {
                            if p.panel_unavailable(&panel.title) {
                                continue;
                            }
                            if panel.title == "Effects"
                                && let Some(mask) = p.bluetooth_presets()
                            {
                                names.extend(["Effects", "Quick Effect"]);
                                names.extend(crate::catalog::presets::names(mask));
                                continue;
                            }
                            if p.family == "Gamepad"
                                && p.variant == "Receiver"
                                && panel.title == "Wired Polling Rate"
                            {
                                names.push("Polling Rate");
                                for field in &panel.fields {
                                    names.extend(
                                        field
                                            .options
                                            .iter()
                                            .filter(|value| {
                                                value.parse().is_ok_and(|hz| {
                                                    p.controls
                                                        .iter()
                                                        .any(|c| c.rates_for(p.pid).contains(&hz))
                                                })
                                            })
                                            .map(String::as_str),
                                    );
                                }
                                continue;
                            }
                            if panel.fields.is_empty()
                                && !crate::catalog::system::screen::handles(p.pid, &panel.title)
                            {
                                continue;
                            }
                            names.push(&panel.title);
                            for f in &panel.fields {
                                names.push(&f.label);
                                names.extend(f.options.iter().map(String::as_str));
                            }
                        }
                    }
                    (p.pid, names.join("\n").to_lowercase())
                })
                .collect()
        });
        INDEX.get(&self.pid).is_some_and(|s| s.contains(query))
    }
    pub fn layout(&self) -> &'static Layout {
        if self.controller_mode_only() {
            return &EMPTY;
        }
        if crate::catalog::switchblade::supported(self.model) {
            return &crate::catalog::switchblade::LAYOUT;
        }
        if let Some(layout) = legacy::layout(self.model) {
            // The original Orochi and the RGB model have separate
            // Bluetooth IDs. Their desktop bindings are proven on USB.
            return if self.bluetooth { &EMPTY } else { layout };
        }
        let model = legacy_keyboard_layout(self.model).unwrap_or(self.model);
        LAYOUTS.get(&model).unwrap_or(&EMPTY)
    }
    pub fn tabs(&self) -> Vec<&'static str> {
        // The wireless controller's USB port editor is never available on
        // Bluetooth. A port can still have its own built-in lighting preset.
        if self.bluetooth && crate::catalog::strips::spec(self.model).is_some() {
            return if self.controls.iter().any(|c| c.device_lighting()) {
                vec!["Lighting", "Overview"]
            } else {
                vec!["Overview"]
            };
        }
        // The Emote's original layout describes the whole kit. The volume
        // controls live on a separate USB Audio adapter (0524).
        if self.pid == crate::catalog::emote::PID {
            return vec!["Lighting", "Overview"];
        }
        // Layouts also document informational pages from the source software.
        // Retain their order, but only expose sections with a working editor.
        let mut tabs = vec![];
        let can_assign = self.can_assign();
        for t in &self.layout().tabs {
            let usable = (self.pid == crate::pairing::DOCK_PRO && t == "Customize")
                || (self.pid == 0x301 && t == "Home")
                || (crate::catalog::room_lights::supported(self.pid)
                    && (t == "Lighting"
                        || (self.pid == crate::catalog::room_lights::STRIP && t == "Customized")))
                || (t == "Customize"
                    && (can_assign || self.pid == crate::catalog::onboard::local::StandInput::PID))
                || (t == "Calibration"
                    && crate::catalog::gamepad::calibration::spec(self.pid).is_some())
                || (t == "Calibration"
                    && crate::catalog::onboard::actuation::magnetic::kind(self.pid).is_some())
                || (t == "Demo" && crate::catalog::levels::surround::demo(self.pid).is_some())
                || self.controls.iter().any(|c| c.tab_for(self.pid) == t)
                || crate::panels::for_tab(self.model, t).iter().any(|g| {
                    !self.panel_unavailable(&g.title)
                        && (!g.fields.is_empty()
                            || crate::catalog::system::screen::handles(self.pid, &g.title))
                });
            if usable && !matches!(t.as_str(), "Help" | "Overview") && !tabs.contains(&t.as_str()) {
                tabs.push(t.as_str());
            }
        }
        if (can_assign || crate::game_keys::software_keyboard(self)) && !tabs.contains(&"Customize")
        {
            tabs.insert(0, "Customize")
        }
        if crate::catalog::switchblade::supported(self.pid) {
            tabs.push("Display");
        }
        for c in &self.controls {
            if !tabs.contains(&c.tab_for(self.pid)) {
                tabs.push(c.tab_for(self.pid));
            }
        }
        if crate::catalog::levels::standalone(self.pid) {
            tabs.push(crate::catalog::levels::SYSTEM_AUDIO);
        }
        tabs.push("Overview");
        tabs
    }
}
/// Linked Games includes the original label in its approval digest. Keep its
/// serialized form intact and translate only the display copy. A macro name
/// or key legend can look exactly like a built-in command.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct AssignmentLabel {
    pub text: String,
    #[serde(skip)]
    pub literal: bool,
}

#[derive(Default, Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Assignment {
    pub binding: Binding,
    pub name: Option<String>,
}
impl Assignment {
    pub fn for_product(&self, p: &Product) -> String {
        if self.binding.kind == crate::bindings::ActionKind::Controller
            && let Some(name) = defaults::controller_name(p, self.binding.value)
        {
            return name.to_owned();
        }
        self.label()
    }

    pub fn label(&self) -> String {
        if let Some(action) = crate::bindings::keymaps::Action::from_binding(&self.binding) {
            return action.label();
        }
        if let Some(name) = &self.name {
            return name.clone();
        }
        self.binding.encode().map_or_else(
            |_| "Invalid assignment".into(),
            |bytes| describe(&bytes, |_| "Macro".into()),
        )
    }
}
/// Profile-only options are deliberately separate from hardware Value.
/// Choices use their stable names, so a reordered menu keeps the same selection.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum Preference {
    Toggle(bool),
    Choice(String),
    Number(i32),
    Color([u8; 3]),
    Wheel(Box<crate::wheel::Wheel>),
    Actuation(Box<crate::catalog::onboard::actuation::Tuning>),
    KeyPairs(crate::game_keys::Pairs),
    Strokes(crate::game_keys::depth::Mappings),
    LocalSwitches(crate::game_keys::response::Settings),
    LocalInterrupt(crate::catalog::onboard::actuation::behavior::Interrupt),
    Turn(crate::catalog::turn::Game),
    SystemLighting(Box<crate::catalog::system::banks::Banks>),
    Cooling(Box<crate::catalog::system::cooling::profile::Plan>),
    Fans(Box<crate::catalog::vent::Plans>),
    Surfaces(Box<crate::catalog::calibration::surfaces::Bank>),
    Wiring(Box<crate::catalog::strips::Wiring>),
    BoardLayout(Box<crate::catalog::board_ports::Layout>),
    Emote(crate::catalog::emote::Animation),
    Switchblade(Box<crate::catalog::switchblade::Screens>),
    CameraViews(Box<crate::catalog::camera::Views>),
    Parametric(Box<crate::catalog::dsp::Presets>),
    AudioMixer(Box<crate::catalog::levels::surround::broadcast::console::Console>),
    // A pending imported combination has no registered host shortcut.
    Combined(crate::bindings::combined::Combined),
    Keymap(keymaps::Member),
    SpeakerPair(crate::catalog::levels::outputs::Pair),
    BossKey(Binding),
    // Inert suggestions only. Active stand rules are kept on this computer.
    StandReview(stand::Review),
}

impl Preference {
    /// Copies keep the game selection. Only a verified assignment on this
    /// device and profile can arm a foreground rule.
    pub fn clear_hardware_approval(&mut self) {
        if let Self::Turn(game) = self {
            game.approved_for = None;
        }
    }
}

pub fn preference_key(section: &str, title: &str, label: &str) -> String {
    // Keep the serialized key stable across the rebrand, including backups.
    let title = match title {
        "UnSynapsed Override" => "Synapse Override",
        other => other,
    };
    format!("{section}\u{1f}{title}\u{1f}{label}")
}

pub type Preferences = BTreeMap<String, Preference>;
pub mod boss;
pub mod hue;
pub mod keymaps;
pub mod stand;
pub type Layers = [BTreeMap<String, Assignment>; 2];
// The hardware table cannot represent hidden stages or equal but unlinked axes.
#[derive(Default, Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct StageOptions {
    /// On single-level sensors the app chooses a row and sends just that DPI.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub local: Vec<[u16; 2]>,
    /// UI draft only. Both transports share the profile's Mode preference.
    #[serde(skip)]
    pub basic: Option<bool>,
    pub disabled: Vec<[u16; 2]>,
    pub active: usize,
    pub split: Vec<bool>,
}

impl StageOptions {
    pub fn local_table(&self, pid: u16) -> Option<(usize, &[[u16; 2]])> {
        (crate::catalog::local_stages(pid)
            && self.active < self.local.len()
            && self.local.len() <= 5
            && self.disabled.is_empty()
            && self
                .local
                .iter()
                .all(|pair| crate::catalog::valid_stage(pid, *pair)))
        .then_some((self.active, self.local.as_slice()))
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Profiles {
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub stored_slots: BTreeMap<u8, crate::model::Slot>,
    /// Editor hints only. The device supplies occupancy and the active slot.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub onboard: BTreeMap<u8, String>,
    /// A keypad can retain multiple assignment sets in one profile slot.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub keymaps: BTreeMap<u8, BTreeMap<u8, String>>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub stage_options: BTreeMap<String, BTreeMap<u16, StageOptions>>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub settings: BTreeMap<String, BTreeMap<u16, BTreeMap<String, crate::catalog::Value>>>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub preferences: BTreeMap<String, Preferences>,
    pub selected: String,
    pub entries: BTreeMap<String, Layers>,
}
impl Default for Profiles {
    fn default() -> Self {
        Self {
            stage_options: BTreeMap::new(),
            onboard: BTreeMap::new(),
            stored_slots: BTreeMap::new(),
            keymaps: BTreeMap::new(),
            settings: BTreeMap::new(),
            preferences: BTreeMap::new(),
            selected: "Default".into(),
            entries: BTreeMap::from([("Default".into(), Layers::default())]),
        }
    }
}
impl Profiles {
    pub fn link_slot(&mut self, slot: u8, map: Option<u8>, name: String) {
        if let Some(id) = map {
            self.keymaps
                .entry(slot)
                .or_default()
                .insert(id, name.clone());
        }
        self.onboard.insert(slot, name);
    }

    /// A switch cannot make the last map's local profile represent a
    /// different firmware map. An unknown map leaves the editor alone.
    pub fn follow_keymap(&mut self, slot: u8, id: u8) -> bool {
        if let Some(name) = self.keymaps.get(&slot).and_then(|maps| maps.get(&id)) {
            self.selected.clone_from(name);
            self.onboard.insert(slot, name.clone());
            true
        } else {
            self.onboard.remove(&slot);
            false
        }
    }

    pub fn copy_active(&mut self, name: String, rename: bool) {
        let original = &self.selected;
        // A no-op rename must not remove the metadata that it just copied.
        if &name == original {
            return;
        }
        let copy = if rename {
            self.entries
                .remove(original)
                .expect("active profile exists")
        } else {
            self.entries[original].clone()
        };
        self.entries.insert(name.clone(), copy);
        if let Some(options) = self.stage_options.get(original).cloned() {
            self.stage_options.insert(name.clone(), options);
        }
        if let Some(settings) = self.settings.get(original).cloned() {
            self.settings.insert(name.clone(), settings);
        }
        if let Some(mut local) = self.preferences.get(original).cloned() {
            if !rename {
                local.remove(keymaps::FIELD);
                for setting in local.values_mut() {
                    setting.clear_hardware_approval();
                }
            }
            self.preferences.insert(name.clone(), local);
        }
        if rename {
            for (&id, local) in &mut self.onboard {
                if local == original {
                    self.stored_slots.entry(id).or_insert_with(|| {
                        crate::model::Slot::named(id, if id == 1 { "Default" } else { original })
                    });
                    local.clone_from(&name);
                }
            }
            for local in self
                .keymaps
                .values_mut()
                .flat_map(|m| m.values_mut())
                .filter(|n| *n == original)
            {
                local.clone_from(&name);
            }
            self.stage_options.remove(original);
            self.settings.remove(original);
            self.preferences.remove(original);
        }
        self.selected = name;
    }
    pub fn assignments(&self) -> impl Iterator<Item = &Assignment> {
        self.entries
            .values()
            .flatten()
            .flat_map(|layer| layer.values())
    }
    pub fn rename_macro(&mut self, old: &str, new: &str) {
        for a in self
            .entries
            .values_mut()
            .flatten()
            .flat_map(|layer| layer.values_mut())
        {
            if a.name.as_deref() == Some(old) {
                a.name = Some(new.to_owned());
            }
        }
    }
    pub fn validate(&self) -> bool {
        self.entries.contains_key(&self.selected)
            && self.keymaps.iter().all(|(slot, maps)| {
                (1..=8).contains(slot)
                    && maps.iter().all(|(map, name)| {
                        (1..=254).contains(map) && self.entries.contains_key(name)
                    })
            })
            && self
                .onboard
                .iter()
                .all(|(slot, name)| (1..=8).contains(slot) && self.entries.contains_key(name))
            && self.assignments().all(|a| {
                if a.binding.kind.is_macro() {
                    a.binding.value == 0
                        && a.binding.count > 0
                        && a.name.as_ref().is_some_and(|n| !n.is_empty())
                } else {
                    a.name.is_none()
                        && (a.binding.encode().is_ok()
                            || crate::bindings::keymaps::Action::from_binding(&a.binding).is_some())
                }
            })
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::PRODUCTS;
    #[test]
    fn argb_tabs_follow_connection_capabilities_not_model_panels() {
        use crate::catalog::{Control, strips};
        for pid in [strips::USB, strips::WIRELESS] {
            let p = &PRODUCTS[&pid];
            assert!(p.controls.contains(&Control::Ports));
            assert!(p.tabs().contains(&"Customize"));
            assert!(p.tabs().contains(&"Lighting"));
        }
        let p = &PRODUCTS[&0x0f2d];
        assert_eq!(p.model, strips::WIRELESS);
        assert!(p.bluetooth && p.controls.iter().all(|c| c.device_lighting()));
        assert!(strips::spec(p.pid).is_none());
        assert_eq!(p.tabs(), vec!["Lighting", "Overview"]);
    }

    #[test]
    fn copying_or_renaming_a_profile_to_itself_preserves_all_metadata() {
        let mut p = Profiles::default();
        p.preferences
            .entry("Default".into())
            .or_default()
            .insert("Power/Idle/Delay".into(), Preference::Number(5));
        p.settings
            .entry("Default".into())
            .or_default()
            .entry(1)
            .or_default()
            .insert("DPI".into(), crate::catalog::Value::Dpi(800, 800));
        p.stage_options.entry("Default".into()).or_default();
        p.link_slot(1, Some(2), "Default".into());
        let before = p.clone();
        for rename in [true, false] {
            p.copy_active("Default".into(), rename);
            assert_eq!(p, before);
        }
    }

    #[test]
    fn local_preferences_migrate_duplicate_and_rename_without_sharing_edits() {
        let mut p: Profiles =
            serde_json::from_str(r#"{"selected":"Default","entries":{"Default":[{},{}]}}"#)
                .unwrap();
        let key = "Power/Idle/Delay".to_owned();
        p.preferences
            .entry("Default".into())
            .or_default()
            .insert(key.clone(), Preference::Number(5));
        p.settings
            .entry("Default".into())
            .or_default()
            .entry(1)
            .or_default()
            .insert("DPI".into(), crate::catalog::Value::Dpi(800, 800));
        p.copy_active("A".into(), false);
        p.preferences
            .get_mut("A")
            .unwrap()
            .insert(key.clone(), Preference::Number(10));
        p.copy_active("B".into(), true);
        let restored: Profiles = serde_json::from_slice(&serde_json::to_vec(&p).unwrap()).unwrap();
        assert!(restored.validate());
        assert_eq!(restored.preferences["Default"][&key], Preference::Number(5));
        assert_eq!(restored.preferences["B"][&key], Preference::Number(10));
        assert_eq!(restored.selected, "B");
        assert_eq!(restored.settings["Default"], restored.settings["B"]);
        assert!(!restored.preferences.contains_key("A") && !restored.settings.contains_key("A"));
    }
    #[test]
    fn all_layouts_have_distinct_inputs_and_valid_models() {
        assert!(LAYOUTS.len() > 300);
        for (&model, layout) in &*LAYOUTS {
            assert_eq!(PRODUCTS[&model].variant, "Main");
            let mut ids = std::collections::BTreeSet::new();
            for button in &layout.buttons {
                assert!(ids.insert(&button.id), "{model}: {}", button.id);
                assert!(!button.label.is_empty() && (!button.enabled || !button.input.is_empty()));
                for value in [button.x, button.y, button.w, button.h]
                    .into_iter()
                    .flatten()
                {
                    assert!((0.0..=1.0).contains(&value), "{model}: {value}");
                }
            }
        }
    }
    #[test]
    fn profile_serialization_preserves_names_and_both_layers() {
        let mut p = Profiles::default();
        let layers = p.entries.get_mut("Default").unwrap();
        layers[0].insert("Button4".into(), Assignment::default());
        layers[1].insert(
            "Button4".into(),
            Assignment {
                binding: Binding {
                    kind: crate::bindings::ActionKind::MacroRepeat,
                    value: 0,
                    ..Binding::default()
                },
                name: Some("A named macro".into()),
            },
        );
        p.rename_macro("A named macro", "Renamed");
        let json = serde_json::to_string(&p).unwrap();
        let q: Profiles = serde_json::from_str(&json).unwrap();
        assert!(q.validate());
        assert_eq!(q.entries["Default"][0]["Button4"].label(), "A");
        assert_eq!(q.entries["Default"][1]["Button4"].label(), "Renamed");
    }
}
