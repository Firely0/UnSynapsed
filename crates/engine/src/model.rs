//! Compile-time device registry. Unknown PIDs never get configuration reports.
use crate::storage::{persist_checked, read_optional};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, fs, path::Path};

pub mod folders;
pub mod recovery;
pub mod reuse;
pub mod switches;

pub use crate::routes::{Connection, ROUTES, default_route, route};
pub use naga_v3_pro::{DOCK, DONGLE, WIRED};
pub const DOCK_ZONE: u8 = 15;
pub const NAGA_V2: u16 = 0xa7;
pub const MOUSE: u8 = 0x1f;
pub const BASE: u8 = 0xff;

pub struct Model {
    pub key: &'static str,
    pub name: &'static str,
    pub max_dpi: u16,
    pub buttons: &'static [(u8, &'static str)],
    pub zones: &'static [(u8, &'static str)],
    pub plates: &'static [(u8, u8)], // first ID and number of keys
    pub wheel: bool,
    pub wireless: bool,
    pub macros: bool,
}
#[derive(Clone, Copy)]
pub struct Route {
    /// Logical ID. Shared receivers can have one ID for each paired model.
    pub id: u16,
    pub pid: u16,
    pub interface: i32,
    /// HID usage page and usage when the OS omits the USB interface number.
    pub usage: (u16, u16),
    pub name: &'static str,
    pub rates: &'static [u16],
    pub connection: Connection,
    pub model: &'static Model,
}
#[path = "../../../devices/naga_v3_pro.rs"]
pub mod naga_v3_pro;
impl Model {
    pub fn has_key(&self, k: u8) -> bool {
        self.buttons.iter().any(|b| b.0 == k)
            || self.plates.iter().any(|&(a, n)| (a..a + n).contains(&k))
    }
}
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub struct Light {
    #[serde(default)]
    pub disabled: bool,
    #[serde(default)]
    pub random: bool,
    pub effect: u8,
    pub rgb: [u8; 3],
    pub alt: [u8; 3],
    pub level: u8,
    pub speed: u8,
    pub reverse: bool,
    /// Studio playback only. Omit defaults to keep saved profiles and shortcut revisions stable.
    #[serde(default, skip_serializing_if = "crate::studio::Playback::is_default")]
    pub playback: crate::studio::Playback,
}
impl Light {
    pub fn live(self) -> bool {
        matches!(self.effect, 7..=10)
    }
    pub fn available(effect: u8, dock: bool) -> bool {
        match effect {
            0..=3 | 6 => true,
            4 | 7..=9 => dock,
            5 => !dock,
            10 => crate::meter::AVAILABLE,
            _ => false,
        }
    }
    pub fn for_zone(zone: u8) -> Self {
        Self {
            level: if zone == DOCK_ZONE { 100 } else { 33 },
            ..Self::default()
        }
    }
    pub fn brightness(&self) -> u8 {
        if self.disabled { 0 } else { self.level }
    }
    pub fn matches_device(&self, actual: &Self) -> bool {
        if self.live() {
            return self == actual;
        }
        self.brightness() == actual.brightness() && self.matches_effect(actual)
    }
    pub fn matches_effect(&self, actual: &Self) -> bool {
        self.effect == actual.effect
            && (self.effect != 2 || self.random == actual.random)
            && (!matches!(self.effect, 1 | 2 | 5 | 6)
                || (self.effect == 2 && self.random)
                || self.rgb == actual.rgb)
            && (self.effect != 6 || self.alt == actual.alt)
            && (!matches!(self.effect, 4 | 5) || self.speed == actual.speed)
            && (self.effect != 4 || self.reverse == actual.reverse)
    }
}
impl Default for Light {
    fn default() -> Self {
        Self {
            disabled: false,
            random: false,
            effect: 3,
            rgb: [76, 231, 190],
            alt: [91, 115, 255],
            level: 33,
            speed: 2,
            reverse: false,
            playback: Default::default(),
        }
    }
}

#[derive(Clone, Copy, Serialize, Deserialize, Debug, PartialEq, Eq, PartialOrd, Ord, Default)]
pub enum Target {
    #[default]
    Mouse,
    Dock,
    V2,
}

#[derive(Clone, Serialize, Deserialize, Debug, PartialEq, Eq, Default)]
#[serde(default)]
pub struct LightOptions {
    pub display: bool,
    // Default-off must also preserve the serialized form of existing profiles.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub sleep_off: bool,
    pub idle: bool,
    pub minutes: u8,
    pub dim: bool,
    pub percent: usize,
}
#[derive(Clone, Serialize, Deserialize, Debug, PartialEq, Eq)]
pub struct Tracking {
    pub asymmetric: bool,
    pub lift: u8,
    pub land: u8,
}
impl Default for Tracking {
    fn default() -> Self {
        Self {
            asymmetric: false,
            lift: 50,
            land: 0,
        }
    }
}

#[derive(Clone, Serialize, Deserialize, Debug, PartialEq, Eq)]
pub struct Profile {
    #[serde(default)]
    pub tracking: Tracking,
    /// A legacy profile with no calibration must never reset the sensor.
    #[serde(default)]
    pub has_tracking: bool,
    #[serde(default)]
    pub tracking_asym: Option<[u8; 2]>,
    #[serde(default)]
    pub tracking_standard: Option<u8>,
    /// Desktop / in-game USB rates. hz and game_hz hold the wireless pair.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wired_rates: Option<[u16; 2]>,
    #[serde(default)]
    pub target: Target,
    #[serde(default)]
    pub options: LightOptions,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub disabled_stages: Vec<[u16; 2]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disabled_active: Option<usize>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub split_xy: Vec<bool>,
    pub name: String,
    pub stages: Vec<[u16; 2]>,
    pub active: usize,
    pub hz: u16,
    pub smart: bool,
    pub game_hz: u16,
    pub games: String,
    pub mode: u8,
    pub enabled: u8,
    pub reel: bool,
    pub sensitivity: u8,
    pub accel: bool,
    pub speed: u8,
    pub sleep: u16,
    pub low: u8,
    pub eco: bool,
    pub eco_hz: u16,
    pub lights: BTreeMap<u8, Light>,
    pub maps: BTreeMap<u16, crate::bindings::Binding>,
    /// Saved by physical button/layer. A receiver can reuse an old macro ID.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub macro_names: BTreeMap<u16, String>,
}
impl Default for Profile {
    fn default() -> Self {
        Self {
            target: Target::Mouse,
            options: LightOptions {
                minutes: 1,
                dim: true,
                percent: 1,
                ..Default::default()
            },
            has_tracking: false,
            tracking_asym: None,
            tracking_standard: None,
            wired_rates: None,
            tracking: Tracking::default(),
            disabled_stages: vec![],
            disabled_active: None,
            split_xy: vec![],
            name: "Desktop".into(),
            stages: vec![[400; 2], [800; 2], [1600; 2], [3200; 2], [6400; 2]],
            active: 2,
            hz: 1000,
            smart: false,
            game_hz: 4000,
            games: String::new(),
            mode: 0,
            enabled: 7,
            reel: false,
            sensitivity: 2,
            accel: false,
            speed: 2,
            sleep: 300,
            low: 5,
            eco: false,
            eco_hz: 125,
            lights: BTreeMap::new(),
            maps: BTreeMap::new(),
            macro_names: BTreeMap::new(),
        }
    }
}
impl Profile {
    // These labels select the live editor. An imported profile must never
    // turn a local selection into a write to the active hardware slot.
    pub fn reserved_name(name: &str) -> bool {
        ["On mouse", "On dock"]
            .iter()
            .any(|label| name.trim().eq_ignore_ascii_case(label))
    }

    pub fn disambiguate_import(&mut self) {
        if Self::reserved_name(&self.name) {
            self.name = format!("{} (imported)", self.name.trim());
        }
    }

    pub fn rates(&self, pid: u16) -> [u16; 2] {
        if route(pid).connection == Connection::Cable {
            self.wired_rates.unwrap_or_else(|| {
                [self.hz, self.game_hz].map(|hz| {
                    if route(pid).rates.contains(&hz) {
                        hz
                    } else {
                        route(pid).fallback_rate()
                    }
                })
            })
        } else {
            [self.hz, self.game_hz]
        }
    }
    pub fn edit_rate(&mut self, pid: u16, game: bool) -> &mut u16 {
        if route(pid).connection == Connection::Cable {
            let pair = self.rates(pid);
            &mut self.wired_rates.get_or_insert(pair)[usize::from(game)]
        } else if game {
            &mut self.game_hz
        } else {
            &mut self.hz
        }
    }
    pub fn local_assignments(&self) -> impl Iterator<Item = (u16, &String)> {
        self.macro_names.iter().filter_map(|(&key, name)| {
            self.maps
                .get(&key)
                .is_some_and(|b| b.kind.is_macro() && b.value == 0)
                .then_some((key, name))
        })
    }
    pub fn local_names(&self) -> impl Iterator<Item = &String> {
        self.local_assignments().map(|(_, name)| name)
    }
    pub fn rename_local(&mut self, old: &str, new: &str) {
        for (key, name) in &mut self.macro_names {
            if name == old
                && self
                    .maps
                    .get(key)
                    .is_some_and(|b| b.kind.is_macro() && b.value == 0)
            {
                *name = new.into();
            }
        }
    }
    // An imported desktop action can be reviewed and relinked locally.
    // Reject it before allocating macros or changing any onboard settings.
    pub fn device_keys_ready(&self) -> Result<()> {
        if let Some((key, _)) = self
            .maps
            .iter()
            .find(|(_, b)| b.kind == crate::bindings::ActionKind::MacroQueue)
        {
            let name = self
                .macro_names
                .get(key)
                .map_or("Queued macro", String::as_str);
            anyhow::bail!(
                "“{name}” uses Queue. Review the shortcut for button {} in Customize before writing this profile.",
                key & 255
            );
        }
        Ok(())
    }
    pub fn validate(&self, r: &Route) -> Result<()> {
        ensure!(
            (1..=5).contains(&self.stages.len())
                && self.active < self.stages.len()
                && self.disabled_stages.len() <= 5
                && self
                    .disabled_active
                    .is_none_or(|i| i < self.disabled_stages.len())
                && self.split_xy.len() <= 5
                && self.options.percent <= 2
                && self.tracking.lift <= 100
                && self.tracking.land <= 100
                && self
                    .tracking_asym
                    .is_none_or(|[lift, land]| lift <= 100 && land <= lift)
                && self
                    .tracking_standard
                    .is_none_or(|n| matches!(n, 0 | 50 | 100))
                && self
                    .disabled_stages
                    .iter()
                    .flatten()
                    .all(|x| (100..=r.model.max_dpi).contains(x))
                && self
                    .stages
                    .iter()
                    .flatten()
                    .all(|x| (100..=r.model.max_dpi).contains(x)),
            "Check stage count and DPI"
        );
        let [base, game] = self.rates(r.id);
        ensure!(
            self.wired_rates.is_none_or(|pair| r
                .model
                .cable()
                .is_some_and(|c| pair.iter().all(|hz| c.rates.contains(hz))))
                && r.rates.contains(&base)
                && (!self.smart || r.rates.contains(&game))
                && (!self.eco || r.rates.contains(&self.eco_hz)),
            "Unsupported polling rate on this connection"
        );
        ensure!(
            self.mode < 3
                && self.enabled <= 7
                && self.enabled & (1 << self.mode) != 0
                && self.sensitivity <= 4
                && self.speed <= 4,
            "Invalid scroll settings"
        );
        ensure!(
            (60..=900).contains(&self.sleep) && (5..=100).contains(&self.low),
            "Power setting out of range"
        );
        for (&led, l) in &self.lights {
            ensure!(
                (r.model.zones.iter().any(|z| z.0 == led) || led == DOCK_ZONE)
                    && l.valid_scene()
                    && l.playback.is_default()
                    && (!matches!(l.effect, 7..=9) || led == DOCK_ZONE),
                "Invalid lighting"
            );
        }
        for (&key, b) in &self.maps {
            ensure!(
                key <= 511 && r.model.has_key(key as u8) && key != 1,
                "Invalid assignment or protected primary click"
            );
            ensure!(
                !matches!(
                    b.kind,
                    crate::bindings::ActionKind::Controller
                        | crate::bindings::ActionKind::NativeDefault
                        | crate::bindings::ActionKind::Perfect180
                        | crate::bindings::ActionKind::LocalKeymap
                ),
                "Invalid mouse output"
            );
            ensure!(
                b.kind != crate::bindings::ActionKind::ScrollStage || matches!(b.value, 4 | 5),
                "Invalid wheel stage output"
            );
            if b.kind == crate::bindings::ActionKind::MacroQueue {
                ensure!(
                    b.count == 1 && b.mods == 0 && b.value == 0,
                    "Invalid queue shortcut"
                );
            }
            if b.kind.is_macro() && b.value == 0 {
                ensure!(
                    b.count > 0
                        && self
                            .macro_names
                            .get(&key)
                            .is_some_and(|n| !n.trim().is_empty()),
                    "Missing local macro reference"
                );
            } else {
                b.encode()?;
            }
        }
        Ok(())
    }
    pub fn desired(
        &self,
        battery: Option<u8>,
        charging: crate::catalog::Charge,
        full: bool,
        game: &str,
    ) -> Option<u16> {
        // Keep the confirmed rate while a low reading is missing its
        // charge report. Neither applying nor lifting the cap is justified.
        if self.eco && battery.is_some_and(|n| n <= self.low) && !charging.active()? {
            return Some(self.eco_hz.min(self.hz));
        }
        let filter = self.games.trim();
        if self.smart
            && full
            && (filter.is_empty()
                || filter
                    .split(',')
                    .any(|s| !game.is_empty() && s.trim().eq_ignore_ascii_case(game)))
        {
            Some(self.game_hz)
        } else {
            Some(self.hz)
        }
    }
}
/// A local label can change independently of a slot's firmware name.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Slot {
    pub id: u8,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identity: Option<[u8; 16]>,
}
impl Slot {
    pub fn named(id: u8, label: &str) -> Self {
        Self {
            id,
            label: label.to_owned(),
            identity: None,
        }
    }
    /// The first bank can be a built-in default without a UUID. Number
    /// and label alone cannot pin a replaceable named bank for later writes.
    pub fn identifies_bank(&self) -> bool {
        self.id == 1 || self.stable_identity().is_some()
    }
    pub fn stable_identity(&self) -> Option<[u8; 16]> {
        self.identity
            .filter(|&id| self.id != 0 && id != [0; 16] && id != [u8::MAX; 16])
    }
    pub fn matches(&self, actual: &Self) -> bool {
        self.id == actual.id
            && self.label == actual.label
            && (self.identity.is_none() || self.identity == actual.identity)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
pub struct Library {
    /// References imported for review only. Never a hardware mapping or a
    /// shortcut grant, and never included in portable shares or backups.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pending_switches: Vec<switches::Hint>,
    #[serde(default, skip_serializing_if = "folders::Folders::is_empty")]
    pub folders: folders::Folders,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub stored_slots: BTreeMap<u8, Slot>,
    /// Last confirmed mouse profile per persistent slot. The default slot
    /// has no editable name on the device.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub onboard: BTreeMap<u8, String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub products: BTreeMap<u16, crate::product::Profiles>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub selected: BTreeMap<Target, String>,
    pub profiles: Vec<Profile>,
    pub macros: Vec<crate::bindings::Sequence>,
}
impl Library {
    pub fn mouse_slot(&self, id: u8) -> Option<Slot> {
        let name = self.onboard.get(&id)?;
        Some(
            self.stored_slots
                .get(&id)
                .filter(|s| s.id == id)
                .cloned()
                .unwrap_or_else(|| Slot::named(id, if id == 1 { "Default" } else { name })),
        )
    }
    pub fn remember_slot(&mut self, slot: u8, profile: Profile) -> Result<()> {
        ensure!(
            (1..=5).contains(&slot) && profile.target == Target::Mouse,
            "Invalid mouse slot"
        );
        let saved = self
            .profiles
            .iter_mut()
            .find(|p| p.target == Target::Mouse && p.name == profile.name)
            .ok_or_else(|| anyhow::anyhow!("Local profile is no longer available"))?;
        if self.onboard.get(&slot) != Some(&profile.name) {
            self.stored_slots.remove(&slot);
        }
        self.onboard.insert(slot, profile.name.clone());
        *saved = profile;
        Ok(())
    }
    /// Remove one model's local profile and its connection-specific data.
    /// The caller commits the result together with the new selection.
    pub fn remove_product_profile(&mut self, model: u16, name: &str) -> bool {
        if self
            .products
            .get(&model)
            .and_then(|set| crate::product::keymaps::in_use(set, name))
            .is_some()
        {
            return false;
        }
        let mut removed = false;
        if let Some(set) = self.products.get_mut(&model)
            && set.entries.remove(name).is_some()
        {
            removed = true;
            set.settings.remove(name);
            set.onboard.retain(|_, local| local != name);
            set.stored_slots.retain(|k, _| set.onboard.contains_key(k));
            set.keymaps.retain(|_, maps| {
                maps.retain(|_, local| local != name);
                !maps.is_empty()
            });
            set.stage_options.remove(name);
            set.preferences.remove(name);
            if set.entries.is_empty() {
                // A stored group must always point to an existing entry.
                self.products.remove(&model);
            } else if set.selected == name {
                set.selected = if set.entries.contains_key("Default") {
                    "Default".to_owned()
                } else {
                    set.entries.keys().next().unwrap().clone()
                };
            }
        }
        // Older imports kept V2 previews separately. Leaving a preview
        // behind also leaves its macro references in the library.
        if model == NAGA_V2 {
            let count = self.profiles.len();
            self.profiles
                .retain(|p| p.target != Target::V2 || p.name != name);
            removed |= self.profiles.len() != count;
            if removed && self.selected.get(&Target::V2).is_some_and(|s| s == name) {
                self.selected.remove(&Target::V2);
            }
        }
        removed
    }

    // Older installations already have profiles and macros under a model
    // name. Keep using that file in place so upgrades never split a library.
    pub fn path_in(dir: &Path, model: &Model) -> Result<std::path::PathBuf> {
        let legacy = dir.join(format!("{}.json", model.key));
        if legacy.try_exists()? {
            return Ok(legacy);
        }
        Ok(dir.join("library.json"))
    }

    pub fn path(model: &Model) -> Result<std::path::PathBuf> {
        Self::path_in(&crate::catalog::units::directory()?, model)
    }
    pub fn load(model: &Model) -> Result<Self> {
        let path = Self::path(model)?;
        let data = read_optional(&path)?;
        if data.is_none() && crate::catalog::units::selected().is_some() {
            // Copy local drafts once. Onboard slot numbers and verification
            // records are evidence about an individual device, never a model.
            let source = Self::path_in(&crate::catalog::units::library_root()?, model)?;
            let mut lib = Self::decode(model, read_optional(&source)?.as_deref())?;
            lib.clear_hardware_history();
            lib.save_at(&path, model, &Self::default())?;
            return Ok(lib);
        }
        Self::decode(model, data.as_deref())
    }
    fn clear_hardware_history(&mut self) {
        self.pending_switches.clear();
        crate::bindings::switch::clear_local_approvals(&mut self.macros);
        self.onboard.clear();
        self.stored_slots.clear();
        for book in self.products.values_mut() {
            book.onboard.clear();
            book.stored_slots.clear();
            book.keymaps.clear();
            for preferences in book.preferences.values_mut() {
                for setting in preferences.values_mut() {
                    setting.clear_hardware_approval();
                }
            }
        }
    }

    fn decode(model: &Model, data: Option<&[u8]>) -> Result<Self> {
        let Some(data) = data else {
            return Ok(Self::default());
        };
        let lib: Self = serde_json::from_slice(data)?;
        lib.validate(model)?;
        Ok(lib)
    }

    pub fn validate(&self, model: &Model) -> Result<()> {
        use anyhow::Context as _;
        switches::validate(&self.pending_switches)?;
        self.folders.validate(&self.macros)?;
        for (i, seq) in self.macros.iter().enumerate() {
            seq.validate_structure()
                .with_context(|| format!("Macro {}", i + 1))?;
        }
        ensure!(
            self.products
                .values()
                .all(crate::product::Profiles::validate),
            "Invalid catalog profile"
        );
        for p in &self.profiles {
            ensure!(
                supported_profile(model, p),
                "Profile has invalid or unsupported settings"
            );
        }
        Ok(())
    }

    pub fn save(&self, model: &Model, previous: &Self) -> Result<()> {
        self.save_at(&Self::path(model)?, model, previous)
    }

    fn save_at(&self, path: &Path, model: &Model, previous: &Self) -> Result<()> {
        self.validate(model)?;
        let _lock = crate::storage::lock_workspace_file(path)?;
        let original = read_optional(path)?;
        ensure!(
            &Self::decode(model, original.as_deref())? == previous,
            "The library changed in another window. Reopen the app before saving"
        );
        persist_checked(path, original.as_deref(), self)
    }
}

fn supported_profile(model: &Model, p: &Profile) -> bool {
    ROUTES
        .iter()
        .any(|r| r.model.key == model.key && p.validate(r).is_ok())
}

impl Library {
    pub fn drafts(path: &std::path::Path) -> Result<Vec<crate::bindings::Sequence>> {
        ensure!(
            path.is_file() && std::fs::metadata(path)?.len() < 8 * 1024 * 1024,
            "Expected a small local JSON file"
        );
        let source: Self = serde_json::from_slice(&std::fs::read(path)?)?;
        ensure!(!source.macros.is_empty(), "No macro drafts in this file");
        for m in &source.macros {
            m.encode_in(&source.macros)?;
        }
        Ok(source.macros)
    }
    pub fn named_editor_mut(&mut self, target: Target, name: &str) -> anyhow::Result<&mut Profile> {
        let mut profiles = self
            .profiles
            .iter_mut()
            .filter(|p| p.target == target && p.name == name);
        let saved = profiles
            .next()
            .ok_or_else(|| anyhow::anyhow!("Reload the profile before saving."))?;
        anyhow::ensure!(
            profiles.next().is_none(),
            "More than one profile for this device has the same name."
        );
        Ok(saved)
    }
    #[cfg(any(test, feature = "test-support"))]
    pub fn merge(&mut self, drafts: Vec<crate::bindings::Sequence>) -> Result<usize> {
        let original = self.macros.len();
        self.merge_group(&drafts, &Default::default())?;
        Ok(self.macros.len() - original)
    }

    /// Check the full graph before touching the library, then rewrite calls
    /// using their targets' final, collision-safe names. Never bind an
    /// omitted dependency to an unrelated, same-named local draft.
    pub fn merge_group<'a>(
        &mut self,
        drafts: &'a [crate::bindings::Sequence],
        choices: &reuse::Choices,
    ) -> Result<BTreeMap<&'a str, String>> {
        let first = self.macros.len();
        let mut session = reuse::Session::new(choices, first);
        let names = self.merge_session(drafts, &mut session)?;
        if let Err(e) = session.verify() {
            self.macros.truncate(first);
            return Err(e);
        }
        Ok(names)
    }
    pub fn merge_session<'a>(
        &mut self,
        drafts: &'a [crate::bindings::Sequence],
        session: &mut reuse::Session,
    ) -> Result<BTreeMap<&'a str, String>> {
        let mut names = BTreeMap::new();
        let mut resolver = reuse::Resolver::for_group(drafts);
        let start = self.macros.len();
        let checkpoint = session.checkpoint();
        for source in crate::bindings::Sequence::dependency_order(drafts, drafts)? {
            let index = match session.merge(self, source, &names, &mut resolver) {
                Ok(index) => index,
                Err(e) => {
                    self.macros.truncate(start);
                    session.rollback(checkpoint);
                    return Err(e);
                }
            };
            names.insert(source.name.as_str(), self.macros[index].name.clone());
        }
        Ok(names)
    }
    pub fn merge_one(&mut self, seq: crate::bindings::Sequence) -> usize {
        let reserved = self.missing_macro_targets(Default::default());
        reuse::Resolver::default().insert(self, seq, &reserved, |_| true)
    }
}
impl Library {
    /// Keep verified onboard labels separately from editable profiles and
    /// exports. Never overwrite an unreadable cache. No macro events here.
    pub fn remember_labels(
        model: &Model,
        names: &BTreeMap<u16, String>,
    ) -> Result<BTreeMap<u16, String>> {
        // Onboard slot numbers are scoped to a hardware model.
        let path = crate::catalog::units::directory()?.join(format!("{}.labels.json", model.key));
        Self::remember_labels_at(&path, names)
    }

    fn remember_labels_at(
        path: &Path,
        names: &BTreeMap<u16, String>,
    ) -> Result<BTreeMap<u16, String>> {
        let _lock = crate::storage::lock(path)?;
        if path.try_exists()? {
            ensure!(
                fs::metadata(path)?.len() < 4 * 1024 * 1024,
                "Oversize label file"
            );
        }
        let original = read_optional(path)?;
        let mut history: BTreeMap<u16, String> = original
            .as_deref()
            .map(serde_json::from_slice)
            .transpose()?
            .unwrap_or_default();
        if names.iter().any(|(id, name)| history.get(id) != Some(name)) {
            history.extend(names.iter().map(|(id, name)| (*id, name.clone())));
            persist_checked(path, original.as_deref(), &history)?;
        }
        Ok(history)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_new_unit_needs_fresh_review_of_local_switches() {
        use crate::bindings::{
            Sequence, Step,
            switch::{Action, Local},
        };
        let local = Local {
            model: WIRED,
            name: "Desk".into(),
            program: [1; 32],
            approval: [2; 32],
            scene: None,
        };
        let expected = local.unapproved(Some("Desk"));
        let mut lib = Library::default();
        lib.macros.push(Sequence {
            name: "Switch".into(),
            steps: vec![Step::Switch(Box::new(Action::Local(Box::new(local))))],
        });
        lib.pending_switches.push(switches::Hint {
            source: switches::Local {
                model: WIRED,
                name: "Office".into(),
            },
            source_id: Some("office".into()),
            button: switches::Button::Mouse(3),
            target: switches::Reference {
                model: WIRED,
                id: "desk".into(),
                lighting: None,
            },
            suggestion: None,
        });
        let mut copy = lib.clone();
        copy.clear_hardware_history();
        assert!(copy.pending_switches.is_empty());
        assert_eq!(copy.macros[0].steps, [Step::Switch(Box::new(expected))]);
        assert_eq!(lib.pending_switches.len(), 1);
        assert_ne!(copy.macros, lib.macros);
    }

    #[test]
    fn separate_libraries_keep_drafts_but_drop_hardware_slot_claims() {
        use crate::catalog::turn::Game;

        let mut original = Library::default();
        original.onboard.insert(1, "Desk".into());
        original.stored_slots.insert(1, Slot::named(1, "Desk"));
        let book = original.products.entry(0xc4).or_default();
        book.selected = "Desk".into();
        book.entries.insert("Desk".into(), Default::default());
        book.onboard.clone_from(&original.onboard);
        book.stored_slots.clone_from(&original.stored_slots);
        book.keymaps.entry(1).or_default().insert(2, "Desk".into());
        let game = Game {
            approved_for: Some(235),
            ..Game::default()
        };
        let mouse = original.products.entry(235).or_default();
        Game::save(mouse, "Button4", false, Some(game.clone()));
        mouse.copy_active("Desk".into(), false);
        let mut copy = original.clone();
        copy.clear_hardware_history();
        assert!(copy.onboard.is_empty() && copy.stored_slots.is_empty());
        let new = &copy.products[&0xc4];
        assert!(new.onboard.is_empty() && new.stored_slots.is_empty() && new.keymaps.is_empty());
        assert_eq!(new.selected, "Desk");
        assert!(new.entries.contains_key("Desk"));
        assert!(original.products[&0xc4].onboard.contains_key(&1));
        let mouse = copy.products.get_mut(&235).unwrap();
        mouse.selected = "Default".into();
        assert_eq!(Game::saved(mouse, "Button4", false), Some(&Game::default()));
        let source = original.products.get_mut(&235).unwrap();
        source.selected = "Default".into();
        assert_eq!(Game::saved(source, "Button4", false), Some(&game));
    }

    #[test]
    fn new_library_uses_a_neutral_name_and_existing_libraries_stay_in_place() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let model = default_route().model;
        let old = dir.path().join(format!("{}.json", model.key));
        let new = dir.path().join("library.json");
        assert_eq!(Library::path_in(dir.path(), model)?, new);
        assert!(!new.exists() && !old.exists());
        fs::write(&old, b"unreadable")?;
        assert_eq!(Library::path_in(dir.path(), model)?, old);
        assert!(!new.exists());
        Ok(())
    }

    #[test]
    fn profile_removal_is_local_to_one_model_and_survives_reloading() -> Result<()> {
        let mut lib = Library::default();
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("library.json");
        let model = default_route().model;
        for target in [Target::Mouse, Target::Dock, Target::V2] {
            lib.profiles.push(Profile {
                target,
                name: "Game".into(),
                ..Default::default()
            });
            lib.selected.insert(target, "Game".into());
        }
        lib.macros.push(crate::bindings::Sequence::default());
        let set = lib.products.entry(NAGA_V2).or_default();
        set.copy_active("Alternate".into(), false);
        set.copy_active("Game".into(), false);
        for layer in set.entries.get_mut("Game").unwrap() {
            layer.insert("key".into(), Default::default());
        }
        set.preferences.insert("Game".into(), Default::default());
        for pid in [NAGA_V2, 0xa8] {
            set.settings
                .entry("Game".into())
                .or_default()
                .entry(pid)
                .or_default();
            set.stage_options
                .entry("Game".into())
                .or_default()
                .entry(pid)
                .or_default();
        }
        let keyboard = 0x010d;
        lib.products
            .entry(keyboard)
            .or_default()
            .copy_active("Game".into(), false);
        lib.save_at(&path, model, &Library::default())?;
        let before = lib.clone();
        assert!(!lib.remove_product_profile(NAGA_V2, "Missing"));
        assert_eq!(lib, before);
        assert!(lib.remove_product_profile(NAGA_V2, "Game"));
        assert!(!lib.selected.contains_key(&Target::V2));
        assert_eq!(lib.profiles, before.profiles[..2]);
        assert_eq!(lib.products[&keyboard], before.products[&keyboard]);
        assert_eq!(lib.macros, before.macros);
        let set = &lib.products[&NAGA_V2];
        assert_eq!(set.selected, "Default");
        assert!(!set.entries.contains_key("Game"));
        assert!(
            set.settings.is_empty() && set.stage_options.is_empty() && set.preferences.is_empty()
        );
        assert!(lib.remove_product_profile(NAGA_V2, "Default"));
        assert_eq!(lib.products[&NAGA_V2].selected, "Alternate");
        assert!(lib.remove_product_profile(NAGA_V2, "Alternate"));
        assert!(!lib.products.contains_key(&NAGA_V2));
        assert!(lib.remove_product_profile(keyboard, "Default"));
        assert_eq!(lib.products[&keyboard].selected, "Game");
        lib.save_at(&path, model, &before)?;
        assert_eq!(Library::decode(model, Some(&fs::read(path)?))?, lib);
        Ok(())
    }

    #[test]
    fn local_loop_drafts_round_trip_without_flattening_or_overwriting_on_error() -> Result<()> {
        use crate::bindings::{Sequence, Step::*};
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("test.json");
        let model = default_route().model;
        let mut draft = Library::default();
        draft.macros.push(Sequence {
            name: "Unfinished loop".into(),
            steps: vec![LoopStart(99_999), LoopEnd],
        });
        draft.save_at(&path, model, &Library::default())?;
        let bytes = fs::read(&path)?;
        assert_eq!(Library::decode(model, Some(&bytes))?, draft);
        let mut invalid = draft.clone();
        invalid.macros[0].steps.pop();
        assert!(invalid.save_at(&path, model, &draft).is_err());
        assert!(Library::decode(model, Some(&serde_json::to_vec(&invalid)?)).is_err());
        assert_eq!(fs::read(path)?, bytes);
        Ok(())
    }
    #[test]
    fn registry_is_unambiguous() {
        for r in ROUTES {
            assert_eq!(ROUTES.iter().filter(|o| o.id == r.id).count(), 1);
            assert_eq!(
                ROUTES
                    .iter()
                    .filter(|o| (o.pid, o.paired()) == (r.pid, r.paired()))
                    .count(),
                1
            );
            assert!(
                r.model
                    .key
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-')
            );
            assert!(!r.rates.is_empty());
        }
    }
    #[test]
    fn limit_connection_and_protect_left() {
        let mut p = Profile {
            hz: 8000,
            ..Profile::default()
        };
        assert!(p.validate(route(DOCK)).is_ok());
        assert!(p.validate(route(DONGLE)).is_err());
        p.maps.insert(1, crate::bindings::Binding::default());
        assert!(p.validate(route(DOCK)).is_err());
    }
    #[test]
    fn merge_does_not_overwrite() {
        let mut lib = Library::default();
        let mut m = crate::bindings::Sequence::default();
        assert_eq!(lib.merge(vec![m.clone(), m.clone()]).unwrap(), 1);
        m.steps.push(crate::bindings::Step::Delay(1));
        assert_eq!(lib.merge(vec![m.clone()]).unwrap(), 1);
        assert_eq!(lib.merge(vec![m]).unwrap(), 0);
        assert_ne!(lib.macros[0].name, lib.macros[1].name);
    }
}
