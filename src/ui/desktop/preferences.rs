//! User-controlled desktop settings. No listeners or services outside the app.
use super::*;
use crate::catalog::levels::surround::broadcast::Bank as MixerBank;
use crate::ui::games::ImportedLink;
use crate::ui::studio::{RoomEffects, Startup};
use crate::ui::units::{LightingPreference, WindowOptions};
mod backup;
mod draft;
mod lighting;
mod migration;
mod scene_options;
mod set_aside;
mod timeline;
mod workspace;
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
#[cfg(any(not(windows), test))]
use std::fs;
use std::{collections::BTreeMap, io, path::Path};
pub(crate) use workspace::ImportTarget;
pub(in crate::ui) use workspace::{WorkspaceRepair, WorkspaceSave};

// The first nine entries also define the default keyboard shortcuts.
const DESTINATIONS: &[(Screen, &str)] = &[
    (Screen::Dashboard, "Dashboard"),
    (Screen::Devices, "Devices & Modules"),
    (Screen::Macro, "Macro"),
    (Screen::Games, "Linked Games"),
    (Screen::Settings, "Settings"),
    (Screen::GamerRoom, "Chroma Studio"),
    (Screen::Profiles, "Profiles"),
    (Screen::Customize, "Mouse buttons"),
    (Screen::Lighting, "Mouse lighting"),
    (Screen::DockLighting, "Dock lighting"),
    (Screen::Performance, "Performance"),
    (Screen::Power, "Power"),
    (Screen::Shortcuts, "App shortcuts"),
    (Screen::General, "Connection status"),
    (Screen::LightingSettings, "Device lighting"),
    (Screen::Integrations, "Local API"),
    (Screen::AboutSettings, "About"),
    (Screen::WifiLights, "Wi-Fi lights"),
    (Screen::LightingScenes, "Lighting scenes"),
    (Screen::SyncLighting, "Sync lighting"),
    (Screen::StartupLighting, "Startup lighting"),
    (Screen::AudioSettings, "System audio"),
];

fn shortcut_screen(id: usize) -> Option<Screen> {
    DESTINATIONS
        .iter()
        .find_map(|&(page, _)| (page as usize == id).then_some(page))
}

// Keep the original product shortcut ID working. New destinations encode
// the model so swapping receivers never redirects a saved shortcut.
const PRODUCT_BASE: usize = 1 << 16;
fn product_shortcut(model: u16) -> usize {
    if model == NAGA_V2 {
        Screen::Product as usize
    } else {
        PRODUCT_BASE + usize::from(model)
    }
}
fn shortcut_model(id: usize) -> Option<u16> {
    if id == Screen::Product as usize {
        Some(NAGA_V2)
    } else {
        let model = u16::try_from(id.checked_sub(PRODUCT_BASE)?).ok()?;
        // A Bluetooth variant may use the catalog even if its wired
        // sibling has a dedicated editor.
        PRODUCTS
            .values()
            .any(|p| p.model == model && p.variant != "Shared" && !p.dedicated())
            .then_some(model)
    }
}

fn known_destination(id: usize) -> bool {
    shortcut_screen(id).is_some() || shortcut_model(id).is_some()
}

fn unavailable_destination(id: usize) -> String {
    let name = shortcut_model(id)
        .and_then(|model| PRODUCTS.get(&model).map(|p| p.name))
        .or_else(|| {
            DESTINATIONS
                .iter()
                .find_map(|&(page, name)| (page as usize == id).then(|| tr(name)))
        })
        .unwrap_or(tr("Choose device"));
    trf!("{0} · Unavailable", name)
}

const KEYS: [Key; 9] = [
    Key::Num1,
    Key::Num2,
    Key::Num3,
    Key::Num4,
    Key::Num5,
    Key::Num6,
    Key::Num7,
    Key::Num8,
    Key::Num9,
];
const CMD: &str = if cfg!(target_os = "macos") {
    "Cmd"
} else {
    "Ctrl"
};

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
struct Preferences {
    // Compatible additions survive round trips through this version.
    schema_version: u32,
    #[serde(skip_serializing_if = "crate::catalog::levels::outputs::automatic::Settings::empty")]
    automatic_audio: crate::catalog::levels::outputs::automatic::Settings,
    #[serde(skip_serializing_if = "Option::is_none")]
    hybrid_startup: Option<crate::ui::game_keys::HybridStartup>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    hybrid_profile_startups: Vec<crate::ui::game_keys::HybridStartup>,
    #[serde(skip_serializing_if = "std::collections::BTreeSet::is_empty")]
    gaming_fullscreen_exceptions: std::collections::BTreeSet<String>,
    #[serde(skip_serializing_if = "std::collections::BTreeSet::is_empty")]
    gaming_fullscreen_folders: std::collections::BTreeSet<String>,
    gaming_return_on_focus_loss: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    local_api: Option<crate::local_api::Config>,
    #[serde(flatten)]
    extensions: BTreeMap<String, serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    language: Option<String>,
    welcome_complete: bool,
    show_changelog_after_updates: bool,
    changelog_devices_expanded: bool,
    last_changelog_version: Option<String>,
    manage_lighting: bool,
    #[serde(skip_serializing_if = "std::collections::BTreeSet::is_empty")]
    lighting_excluded: std::collections::BTreeSet<String>,
    game_lighting: bool,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    game_lighting_rules: crate::chroma::Rules,
    #[serde(skip_serializing_if = "Option::is_none")]
    system_audio: Option<crate::ui::audio_route::Preferences>,
    #[serde(skip_serializing_if = "std::collections::BTreeSet::is_empty")]
    closed_tabs: std::collections::BTreeSet<String>,
    #[serde(skip_serializing_if = "tabs::Layout::is_empty")]
    tab_layout: tabs::Layout,
    #[serde(skip_serializing_if = "dashboard::Layout::is_empty")]
    dashboard: dashboard::Layout,
    #[serde(skip_serializing_if = "macros::RecordSettings::is_default")]
    record: macros::RecordSettings,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    tutorials: Vec<String>,
    start_in_tray: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    reopen_last_tab: bool,
    #[cfg(windows)]
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    desktop_composition: bool,
    hide_notices: bool,
    desktop_notices: notifications::Options,
    #[cfg(any(test, target_os = "macos"))]
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    menu_temperatures: bool,
    shortcuts: bool,
    key_navigation: bool,
    pages: [usize; 9],
    #[serde(skip_serializing_if = "matcher::Book::empty")]
    calibrations: matcher::Book,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    room: BTreeMap<String, crate::wifi::room::Options>,
    #[serde(skip_serializing_if = "crate::ui::wireless::HueSettings::empty")]
    hue: crate::ui::wireless::HueSettings,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    tested_switches: BTreeMap<String, std::collections::BTreeSet<u8>>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    local_playback: BTreeMap<u16, crate::catalog::onboard::local::Automatic>,
    // An imported profile can describe the Fn layout. Only a choice made
    // on this computer may reserve desktop F keys.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    media_rows: BTreeMap<u16, std::collections::BTreeSet<String>>,
    #[serde(alias = "headset_restore", skip_serializing_if = "BTreeMap::is_empty")]
    device_restore: crate::catalog::restore::Book,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    active_profiles: crate::ui::resume::Book,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    mouse_settings: crate::ui::automatic::remember::Book,
    scenes: BTreeMap<String, Light>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    games: crate::games::Games,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    hidden_discoveries: crate::games::installed::HiddenGames,
    // These drafts must never enter the process watcher before review.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    imported_games: Vec<ImportedLink>,
    pause_linked_inputs: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    global: Vec<shortcuts::Link>,
    #[serde(skip_serializing_if = "MixerBank::pristine")]
    mixer: MixerBank,
    #[serde(skip_serializing_if = "std::collections::BTreeSet::is_empty")]
    speaker_pairs: std::collections::BTreeSet<crate::catalog::levels::outputs::Pair>,
    #[serde(skip_serializing_if = "shortcuts::stand::Book::is_empty")]
    stand: shortcuts::stand::Book,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    timelines: BTreeMap<String, crate::studio::Timeline>,
    // Explicit grants live here, never in imported profiles or timelines.
    #[serde(
        deserialize_with = "startup_grants",
        skip_serializing_if = "BTreeMap::is_empty"
    )]
    startup_lighting: BTreeMap<crate::studio::Output, Startup>,
    // Saved color chips from the Studio color picker. Additive: older
    // files load with no swatches and default files omit the key.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    color_swatches: Vec<crate::studio::Rgb>,
    /// Studio edits reach the devices without Apply.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    studio_auto_apply: bool,
    /// Height of the Studio effects list. None fits every effect.
    #[serde(skip_serializing_if = "Option::is_none")]
    studio_effects_height: Option<u16>,
}
// Early development builds saved only a scene name. That is not a device
// authorization. Keep unrelated desktop settings readable without arming it.
fn startup_grants<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> std::result::Result<BTreeMap<crate::studio::Output, Startup>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Entry {
        Scoped(Startup),
        Unbound(String),
    }
    Ok(BTreeMap::deserialize(d)?
        .into_iter()
        .filter_map(|(t, entry)| match entry {
            Entry::Scoped(approval) => Some((t, approval)),
            Entry::Unbound(_name) => None,
        })
        .collect())
}
impl Default for Preferences {
    fn default() -> Self {
        Self {
            schema_version: 1,
            automatic_audio: Default::default(),
            hybrid_startup: None,
            hybrid_profile_startups: Vec::new(),
            gaming_fullscreen_exceptions: Default::default(),
            gaming_fullscreen_folders: Default::default(),
            gaming_return_on_focus_loss: false,
            local_api: None,
            extensions: Default::default(),
            language: None,
            welcome_complete: false,
            show_changelog_after_updates: true,
            changelog_devices_expanded: true,
            last_changelog_version: None,
            manage_lighting: true,
            lighting_excluded: Default::default(),
            game_lighting: false,
            game_lighting_rules: Default::default(),
            system_audio: None,
            closed_tabs: Default::default(),
            tab_layout: Default::default(),
            dashboard: Default::default(),
            record: Default::default(),
            tutorials: Vec::new(),
            start_in_tray: false,
            reopen_last_tab: false,
            #[cfg(windows)]
            desktop_composition: false,
            hide_notices: false,
            desktop_notices: Default::default(),
            #[cfg(any(test, target_os = "macos"))]
            menu_temperatures: false,
            shortcuts: true,
            key_navigation: true,
            pages: std::array::from_fn(|index| DESTINATIONS[index].0 as usize),
            calibrations: Default::default(),
            room: Default::default(),
            hue: Default::default(),
            tested_switches: Default::default(),
            local_playback: Default::default(),
            media_rows: Default::default(),
            device_restore: Default::default(),
            active_profiles: Default::default(),
            mouse_settings: Default::default(),
            scenes: BTreeMap::new(),
            games: Default::default(),
            hidden_discoveries: Default::default(),
            imported_games: Default::default(),
            pause_linked_inputs: false,
            global: Vec::new(),
            mixer: MixerBank::default(),
            speaker_pairs: Default::default(),
            stand: Default::default(),
            timelines: Default::default(),
            startup_lighting: Default::default(),
            color_swatches: Default::default(),
            studio_auto_apply: false,
            studio_effects_height: None,
        }
    }
}

#[cfg(test)]
impl App {
    pub(in crate::ui) fn save_test_timeline(
        &mut self,
        name: &str,
        timeline: crate::studio::Timeline,
    ) {
        let mut next = self.desk.prefs.data.clone();
        next.timelines.insert(name.into(), timeline);
        assert!(self.store_preferences(next));
    }
}
impl Preferences {
    fn macro_links(&self) -> std::collections::BTreeSet<String> {
        self.global
            .iter()
            .filter_map(|link| link.macro_name())
            .chain(self.stand.macro_names())
            .map(str::to_owned)
            .collect()
    }

    // Stale links can survive an older build or a partial restore. A
    // newly created or imported effect must never inherit those triggers.
    fn scene_name_taken(&self, name: &str) -> bool {
        self.scene_saved_or_linked(name)
            || self.suggested_scene(name)
            || self.scenes_aside().contains(name)
    }

    fn scene_saved_or_linked(&self, name: &str) -> bool {
        self.scenes.contains_key(name)
            || self.timelines.contains_key(name)
            || self.scene_linked(name)
    }

    fn suggested_scene(&self, name: &str) -> bool {
        self.imported_games
            .iter()
            .any(|g| g.scenes.iter().any(|n| n == name))
    }

    fn scene_linked(&self, name: &str) -> bool {
        self.games
            .values()
            .any(|g| g.scenes.values().any(|n| n == name))
            || self.global.iter().any(|link| link.uses_scene(name))
            || self.stand.uses_scene(name)
            || self.hue.uses_scene(name)
            || self.startup_lighting.values().any(|s| s.name == name)
    }

    fn read(path: &Path) -> Result<Self> {
        workspace::recover(path)?;
        Self::decode(crate::storage::read_optional(path)?.as_deref())
    }

    fn decode(bytes: Option<&[u8]>) -> Result<Self> {
        let Some(bytes) = bytes else {
            return Ok(Self::default());
        };
        set_aside::read(bytes)
    }

    // Any error here rejects the whole file. Checks of a single item belong
    // here too. `set_aside` then moves only that item out of the way.
    fn parse(bytes: &[u8]) -> Result<Self> {
        let mut value: Self = serde_json::from_slice(bytes)?;
        ensure!(
            value.schema_version == 1,
            "Unsupported desktop settings version {}. Your settings were left intact.",
            value.schema_version
        );
        value.dashboard.sanitize();
        ensure!(
            crate::ui::game_keys::HybridStartup::valid_all(
                value
                    .hybrid_startup
                    .iter()
                    .chain(&value.hybrid_profile_startups)
            ),
            "Invalid Advanced Shortcut Control permissions"
        );
        ensure!(
            crate::foreground::gaming::valid_rules(
                &value.gaming_fullscreen_exceptions,
                &value.gaming_fullscreen_folders,
            ),
            "Invalid fullscreen Gaming Mode exceptions"
        );
        // Only canonical, persistent USB identities can revoke access.
        // Reject unreadable keys rather than silently managing that unit.
        ensure!(
            value.lighting_excluded.iter().all(|key| {
                key.len() == 37
                    && key.bytes().enumerate().all(|(i, b)| {
                        if i == 4 {
                            b == b'-'
                        } else {
                            matches!(b, b'0'..=b'9' | b'a'..=b'f')
                        }
                    })
            }),
            "Invalid lighting setting"
        );
        ensure!(
            value.pages.iter().copied().all(known_destination),
            "Unknown shortcut destination"
        );
        ensure!(
            value.scenes.values().all(Light::valid_scene),
            "Invalid lighting scene"
        );
        ensure!(
            shortcuts::Link::valid(&value.global),
            "Invalid global shortcuts"
        );
        value.mixer.validate()?;
        ensure!(
            crate::chroma::valid_rules(&value.game_lighting_rules),
            "Invalid lighting setting"
        );
        ensure!(
            value.system_audio.is_none_or(|s| s.valid()) && value.automatic_audio.valid(),
            "Invalid audio settings."
        );
        ensure!(
            value
                .global
                .iter()
                .all(|link| link.mixer_is_present(&value.mixer)),
            "Missing shortcut mixer preset"
        );
        ensure!(value.stand.valid(), "Invalid headset stand actions");
        ensure!(
            value.speaker_pairs.len() <= 64 && value.speaker_pairs.iter().all(|p| p.valid()),
            "Invalid speaker button settings"
        );
        value.restore_scene_options()?;
        for (name, t) in &value.timelines {
            ensure!(
                !name.is_empty() && !value.scenes.contains_key(name),
                "Duplicate lighting name"
            );
            t.validate()?;
        }
        // An orphaned reference must not arm a subsequent same-name import.
        value.startup_lighting.retain(|&target, approval| {
            approval.is_argb_quick(target)
                || approval.is_frame_quick(target)
                || value.timelines.get(&approval.name).and_then(|t| {
                    Startup::fingerprint(target, &crate::studio::Program::Layers(t.clone()))
                }) == Some(approval.content)
        });
        ensure!(
            value.games.len() <= 512 && value.games.iter().all(|(n, g)| g.valid(n)),
            "Invalid game selection"
        );
        ensure!(
            value.hidden_discoveries.len() <= 8192
                && value.hidden_discoveries.iter().all(|(id, game)| {
                    crate::games::installed::valid_discovery_id(id) && game.valid()
                }),
            "Invalid hidden game selection"
        );
        ensure!(
            ImportedLink::valid_all(&value.imported_games),
            "Invalid game selection"
        );
        ensure!(
            value.color_swatches.len() <= timeline::MAX_SWATCHES,
            "Too many color swatches"
        );
        Ok(value)
    }
    fn save(&self, path: &Path, previous: &Self) -> Result<()> {
        // Recovery is for reading a file from another version. Never write an
        // invalid destination of our own and depend on recovery to fix it.
        ensure!(
            self.pages.iter().copied().all(known_destination),
            "Unknown shortcut destination"
        );
        let _guard = crate::storage::lock_workspace_file(path)?;
        let original = crate::storage::read_optional(path)?;
        ensure!(
            Self::decode(original.as_deref())? == *previous,
            "Another instance changed these preferences. Reopen UnSynapsed first."
        );
        crate::storage::persist_checked(
            path,
            original.as_deref(),
            self.portable_preferences()?.as_ref(),
        )
    }
}

// The window needs its renderer before eframe calls App::new. Pass the same
// checked settings (or the original load error) through to the primary editor.
pub(crate) struct DesktopStartup(Result<Preferences>);

impl DesktopStartup {
    pub(crate) fn read() -> Self {
        Self::load(&State::default())
    }

    fn load(state: &State) -> Self {
        Self(state.path().and_then(|file| Preferences::read(&file)))
    }

    #[cfg(windows)]
    pub(crate) fn renderer(&self, force_opengl: bool) -> eframe::Renderer {
        // With both renderers enabled eframe defaults to wgpu.
        if !force_opengl && self.0.as_ref().is_ok_and(|p| p.desktop_composition) {
            eframe::Renderer::Wgpu
        } else {
            eframe::Renderer::Glow
        }
    }
}

enum ApiSuspension {
    Unavailable,
    // Prepared for storage, never the token supplied through the environment.
    Unsaved(crate::local_api::Config),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum RoomTab {
    #[default]
    Studio,
    Quick,
    Ambient,
}

#[derive(Default)]
pub(super) struct State {
    backup: backup::Panel,
    fullscreen_folder_picker: crate::ui::file_browser::Browser,
    migration: migration::Panel,
    interrupted: bool,
    room_tab: RoomTab,
    quick_light: Light,
    quick_name: String,
    data: Preferences,
    // A configuration failure must never fall back to an environment token.
    api_suspended: Option<ApiSuspension>,
    #[cfg(test)]
    test_file: Option<std::path::PathBuf>,
    launch: Option<Result<bool, String>>,
    light: Light,
    name: String,
    delete: bool,
    startup_name: Option<String>,
    studio: timeline::Editor,
    draft: draft::Keeper,
    skipped: std::collections::BTreeSet<&'static str>,
}

impl State {
    #[cfg(not(test))]
    fn path(&self) -> Result<std::path::PathBuf> {
        Ok(crate::catalog::units::directory()?.join("desktop.json"))
    }
    #[cfg(test)]
    fn path(&self) -> Result<std::path::PathBuf> {
        // A trial must opt into a temp directory. Never let an offscreen
        // test reach the user's real desktop settings or saved activations.
        self.test_file
            .clone()
            .ok_or_else(|| anyhow::anyhow!("No test desktop"))
    }
}

fn launch(request: Option<bool>) -> Result<bool> {
    let active = launch_entry(&crate::update::launch_path()?, request)?;
    if let Some(expected) = request {
        ensure!(active == expected, "Could not verify the sign-in setting.");
    }
    Ok(active)
}

#[cfg(windows)]
fn launch_entry(exe: &Path, request: Option<bool>) -> Result<bool> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::{
        Foundation::{ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, ERROR_SUCCESS},
        System::Registry::*,
    };
    let key: Vec<u16> = r"Software\Microsoft\Windows\CurrentVersion\Run"
        .encode_utf16()
        .chain([0])
        .collect();
    let name: Vec<u16> = crate::APP_NAME.encode_utf16().chain([0]).collect();
    let quote = u16::from(b'"');
    let command: Vec<u16> = [quote]
        .into_iter()
        .chain(exe.as_os_str().encode_wide())
        .chain([quote, 0])
        .collect();
    ensure!(
        command.len() <= 260,
        "This executable path is too long for Windows sign-in launch."
    );
    let mut data = [0u16; 261];
    let mut size = std::mem::size_of_val(&data) as u32;
    // SAFETY: vectors stay alive across each call, strings are NUL-terminated,
    // and both the input and output lengths are byte counts.
    unsafe {
        let status = RegGetValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            name.as_ptr(),
            RRF_RT_REG_SZ,
            std::ptr::null_mut(),
            data.as_mut_ptr().cast(),
            &mut size,
        );
        let active = match status {
            ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND => false,
            ERROR_SUCCESS => {
                ensure!(
                    data.get(..(size as usize / 2)) == Some(command.as_slice()),
                    "The UnSynapsed sign-in entry belongs to a different executable."
                );
                true
            }
            e => return Err(io::Error::from_raw_os_error(e as i32).into()),
        };
        if let Some(enable) = request
            && enable != active
        {
            let result = if enable {
                RegSetKeyValueW(
                    HKEY_CURRENT_USER,
                    key.as_ptr(),
                    name.as_ptr(),
                    REG_SZ,
                    command.as_ptr().cast(),
                    (command.len() * 2) as u32,
                )
            } else {
                RegDeleteKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr())
            };
            ensure!(
                result == ERROR_SUCCESS,
                "Could not change sign-in launch. {}",
                io::Error::from_raw_os_error(result as i32)
            );
            return launch_entry(exe, None);
        }
        Ok(active)
    }
}

#[cfg(target_os = "linux")]
pub(in crate::ui) fn desktop_exec(exe: &str, argument: Option<&'static str>) -> String {
    // Exec is a desktop-entry argument, with desktop string escaping applied last.
    let mut exec = String::new();
    for c in exe.chars() {
        if matches!(c, '\\' | '"' | '$' | '`') {
            exec.push('\\');
        }
        if c == '%' {
            exec.push('%');
        }
        exec.push(c);
    }
    let exec = exec.replace('\\', "\\\\");
    let extra = argument.map(|flag| format!(" {flag}")).unwrap_or_default();
    format!("\"{exec}\"{extra}")
}
#[cfg(not(windows))]
fn launch_entry(exe: &Path, request: Option<bool>) -> Result<bool> {
    let base =
        directories::BaseDirs::new().ok_or_else(|| anyhow::anyhow!("No user settings folder"))?;
    let label = crate::APP_NAME;
    let Some(exe) = exe.to_str() else {
        anyhow::bail!("Sign-in launch needs a UTF-8 executable path.")
    };
    ensure!(
        !exe.chars().any(char::is_control),
        "Unsupported executable path"
    );
    #[cfg(target_os = "macos")]
    let (path, body) = {
        let exec = exe
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;");
        let body = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
<key>Label</key><string>local.{label}.desktop</string>
<key>ProgramArguments</key><array><string>{exec}</string></array>
<key>RunAtLoad</key><true/>
</dict></plist>
"#
        );
        (
            base.home_dir()
                .join(format!("Library/LaunchAgents/local.{label}.desktop.plist")),
            body,
        )
    };
    #[cfg(target_os = "linux")]
    let (path, body) = {
        let exec = desktop_exec(exe, crate::update::launch_argument());
        let body = format!(
            "[Desktop Entry]\nType=Application\nName={label}\nExec={exec}\nTerminal=false\n"
        );
        (
            base.config_dir().join(format!("autostart/{label}.desktop")),
            body,
        )
    };
    sign_in_file(&path, &body, request)
}
#[cfg(any(not(windows), test))]
fn sign_in_file(path: &Path, body: &str, request: Option<bool>) -> Result<bool> {
    personal_entry(path, body, request)?
        .ok_or_else(|| anyhow::anyhow!("A different sign-in entry exists at {}", path.display()))
}
/// Compare exact contents. Never follow a link, replace an existing entry,
/// or remove a file written for another executable.
#[cfg(any(not(windows), test))]
pub(in crate::ui) fn personal_entry(
    path: &Path,
    body: &str,
    request: Option<bool>,
) -> Result<Option<bool>> {
    use std::io::Write;
    let active = match fs::symlink_metadata(path) {
        Ok(meta) => {
            if !meta.is_file()
                || meta.len() != body.len() as u64
                || fs::read(path)? != body.as_bytes()
            {
                return Ok(None);
            }
            true
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => false,
        Err(e) => return Err(e.into()),
    };
    if let Some(enable) = request
        && enable != active
    {
        if enable {
            let folder = path.parent().unwrap();
            fs::create_dir_all(folder)?;
            let mut file = tempfile::NamedTempFile::new_in(folder)?;
            file.write_all(body.as_bytes())?;
            file.persist_noclobber(path)?;
        } else {
            fs::remove_file(path)?;
        }
        return personal_entry(path, body, None);
    }
    Ok(Some(active))
}

enum TargetPage {
    Previous,
    Next,
    Page(usize),
    Tab(tabs::Command),
}

/// The mouse's back and forward buttons work beside a focused control and
/// with the app shortcuts turned off.
fn navigation(ui: &Ui, prefs: &Preferences) -> Option<TargetPage> {
    if !ui.is_enabled()
        || keyboard::listening(ui.ctx())
        || Popup::is_any_open(ui.ctx())
        || ui.memory(|m| m.top_modal_layer().is_some())
    {
        return None;
    }
    let keys = prefs.shortcuts && ui.memory(|m| m.focused().is_none());
    ui.input_mut(|i| {
        if edit_cancelled(i) {
            return None;
        }
        let (index, page) = i.events.iter().enumerate().find_map(|(index, e)| {
            if let Event::PointerButton {
                button,
                pressed: true,
                ..
            } = e
            {
                return match button {
                    PointerButton::Extra1 => Some((index, TargetPage::Previous)),
                    PointerButton::Extra2 => Some((index, TargetPage::Next)),
                    _ => None,
                };
            }
            let Event::Key {
                key,
                pressed: true,
                repeat: false,
                modifiers,
                ..
            } = e
            else {
                return None;
            };
            if !keys {
                return None;
            }
            let action = if *key == Key::Tab
                && (modifiers.matches_exact(Modifiers::CTRL)
                    || modifiers.matches_exact(Modifiers::CTRL | Modifiers::SHIFT))
            {
                TargetPage::Tab(tabs::Command::Select(!modifiers.shift))
            } else if modifiers.matches_exact(Modifiers::COMMAND) {
                match key {
                    Key::W => TargetPage::Tab(tabs::Command::Close),
                    Key::PageUp | Key::PageDown => {
                        TargetPage::Tab(tabs::Command::Select(*key == Key::PageDown))
                    }
                    _ => {
                        let n = KEYS.iter().position(|k| k == key)?;
                        TargetPage::Page(prefs.pages[n])
                    }
                }
            } else if modifiers.matches_exact(Modifiers::COMMAND | Modifiers::SHIFT) {
                match key {
                    Key::T => TargetPage::Tab(tabs::Command::Reopen),
                    Key::PageUp | Key::PageDown => {
                        TargetPage::Tab(tabs::Command::Move(*key == Key::PageDown))
                    }
                    _ => return None,
                }
            } else if modifiers.matches_exact(Modifiers::ALT) {
                match key {
                    Key::ArrowLeft => TargetPage::Previous,
                    Key::ArrowRight => TargetPage::Next,
                    _ => return None,
                }
            } else {
                return None;
            };
            Some((index, action))
        })?;
        i.events.remove(index);
        Some(page)
    })
}

impl App {
    pub(in crate::ui) fn key_navigation(&self) -> bool {
        self.desk.prefs.data.key_navigation
    }

    pub(in crate::ui) fn start_in_tray(&self) -> bool {
        self.window_options().start_in_tray
    }
    #[cfg(test)]
    pub(in crate::ui) fn test_desktop(&mut self, dir: &tempfile::TempDir) {
        self.desk.prefs.test_file = Some(dir.path().join("desktop.json"));
        self.start_desktop();
        self.welcome = None;
    }
    pub(in crate::ui) fn start_desktop(&mut self) -> bool {
        self.init_desktop(DesktopStartup::load(&self.desk.prefs))
    }

    pub(in crate::ui) fn init_desktop(&mut self, startup: DesktopStartup) -> bool {
        self.desk.prefs.interrupted = startup.0.as_ref().is_err_and(workspace::interrupted);
        self.desk.prefs.api_suspended = startup.0.is_err().then_some(ApiSuspension::Unavailable);
        self.shortcuts.clear_room_shortcuts();
        // A failed read cannot prove whether the main library reserved a
        // shortcut or paused automatic mappings in a retained workspace.
        self.devices.desktop_unavailable = startup.0.is_err();
        match startup.0 {
            Ok(data) => {
                if self.devices.current.is_none() {
                    self.set_lighting_management(data.manage_lighting);
                    self.set_device_lighting(&data.lighting_excluded);
                    self.desk.tabs.closed.clone_from(&data.closed_tabs);
                    self.desk.tabs.layout.clone_from(&data.tab_layout);
                    if data.welcome_complete && data.reopen_last_tab {
                        self.restore_last_tab(data.extensions.get(tabs::last::KEY));
                    }
                    if !unsynapsed_engine::TEST_SUPPORT {
                        crate::foreground::gaming::replace(
                            &data.gaming_fullscreen_exceptions,
                            &data.gaming_fullscreen_folders,
                            data.gaming_return_on_focus_loss,
                        );
                    }
                }
                self.desk.hide_notices = data.hide_notices;
                self.wifi.hue.presets = data.hue.clone();
                if data.record.valid() {
                    let mut record = data.record;
                    record.timing = self.editor.record.timing;
                    self.editor.record = record;
                }
                if !data.welcome_complete {
                    self.welcome = Some(welcome::Welcome::new());
                }
                if !self.hardware.lighting_disabled {
                    self.studio.startup =
                        data.startup_lighting.keys().map(|&t| (t, None)).collect();
                }
                self.studio.timelines_changed();
                self.wifi.timelines_changed(&data.timelines);
                if self.devices.current.is_none() {
                    self.recover_draft(&data);
                }
                self.desk.prefs.data = data;
                self.note_items_aside();
                true
            }
            Err(e) => {
                self.set_lighting_management(false);
                self.desk.prefs.data.manage_lighting = false;
                self.info(format!("Could not load desktop preferences. {e:#}"));
                false
            }
        }
    }

    fn note_items_aside(&mut self) {
        let mut next = self.desk.prefs.data.clone();
        if !next.note_items_aside() {
            return;
        }
        // Keep a pending startup error. Otherwise surface a failed save as usual.
        let dialog = self.desk.message.take();
        self.store_preferences(next);
        if dialog.is_some() {
            self.desk.message = dialog;
        }
        self.msg =
            "Some saved items don’t work with this version. They stay saved unchanged.".into();
    }

    // Only the primary window chooses a language. Keep an unfamiliar code
    // intact if the user has run a newer version with additional languages.
    pub(in crate::ui) fn initial_language(
        &mut self,
        detect: impl FnOnce() -> Language,
    ) -> Language {
        if let Some(code) = &self.desk.prefs.data.language {
            return Language::from_code(code).unwrap_or(Language::English);
        }
        let language = detect();
        self.save_language(language);
        language
    }

    pub(in crate::ui) fn game_gallery_preference(&self, key: &str) -> Option<(String, String)> {
        serde_json::from_value(self.desk.prefs.data.extensions.get(key)?.clone()).ok()
    }

    pub(in crate::ui) fn save_game_gallery_preference(
        &mut self,
        key: &str,
        view: &str,
        order: &str,
    ) {
        let value = serde_json::json!([view, order]);
        if self.desk.prefs.data.extensions.get(key) == Some(&value) {
            return;
        }
        let mut next = self.desk.prefs.data.clone();
        next.extensions.insert(key.into(), value);
        self.store_preserving_status(next);
    }

    pub(in crate::ui) fn game_lighting_section_open(&self) -> bool {
        self.desk
            .prefs
            .data
            .extensions
            .get("linked_game_lighting_open")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false)
    }

    pub(in crate::ui) fn save_game_lighting_section_open(&mut self, open: bool) {
        if self.game_lighting_section_open() == open {
            return;
        }
        let mut next = self.desk.prefs.data.clone();
        next.extensions
            .insert("linked_game_lighting_open".into(), open.into());
        self.store_preserving_status(next);
    }

    pub(in crate::ui) fn save_language(&mut self, language: Language) -> bool {
        let mut next = self.desk.prefs.data.clone();
        next.language = Some(language.code().into());
        self.store_preserving_status(next)
    }

    // First launch, language selection and version bookkeeping must not
    // hide device status. Report save failures through the usual dialog.
    fn store_preserving_status(&mut self, next: Preferences) -> bool {
        let status = self.msg.clone();
        let saved = self.store_preferences(next);
        if saved {
            self.msg = status;
        }
        saved
    }

    pub(in crate::ui) fn save_tab_visibility(&mut self, tabs: tabs::Visibility) -> bool {
        let mut next = self.desk.prefs.data.clone();
        next.closed_tabs = tabs.closed;
        next.tab_layout = tabs.layout;
        let previous = std::mem::take(&mut self.msg);
        let saved = self.store_preferences(next);
        self.msg = previous;
        saved
    }

    /// Unlike a choice the user made, this fails silently.
    pub(in crate::ui) fn save_last_tab(&mut self, place: &tabs::last::Place) -> bool {
        // A delayed save can come from a different workspace after opt-out.
        if !self.desk.prefs.data.reopen_last_tab {
            return true;
        }
        let Ok(place) = serde_json::to_value(place) else {
            return false;
        };
        let mut next = self.desk.prefs.data.clone();
        next.extensions.insert(tabs::last::KEY.into(), place);
        let status = std::mem::take(&mut self.msg);
        let dialog = self.desk.message.take();
        let saved = self.store_preferences(next);
        self.msg = status;
        self.desk.message = dialog;
        saved
    }

    pub(super) fn dashboard_layout(&self) -> &dashboard::Layout {
        &self.desk.prefs.data.dashboard
    }

    pub(super) fn save_dashboard_layout(&mut self, layout: dashboard::Layout) -> bool {
        if self.devices.current.is_some() || self.devices.desktop_unavailable {
            return false;
        }
        let mut next = self.desk.prefs.data.clone();
        next.dashboard = layout;
        self.store_preserving_status(next)
    }

    pub(in crate::ui) fn save_device_lighting(
        &mut self,
        disabled: std::collections::BTreeSet<String>,
    ) -> bool {
        let mut next = self.desk.prefs.data.clone();
        next.lighting_excluded = disabled;
        self.persist_preferences(next)
    }

    pub(in crate::ui) fn save_lighting_management(&mut self, enabled: bool) -> bool {
        let mut next = self.desk.prefs.data.clone();
        next.manage_lighting = enabled;
        if !enabled || self.devices.lighting_retry.is_some() {
            next.game_lighting = false;
        }
        self.persist_preferences(next)
    }

    #[cfg(windows)]
    pub(in crate::ui) fn desktop_composition(&self) -> bool {
        self.desk.prefs.data.desktop_composition
    }

    #[cfg(windows)]
    pub(in crate::ui) fn save_desktop_composition(&mut self, enabled: bool) -> bool {
        let mut next = self.desk.prefs.data.clone();
        next.desktop_composition = enabled;
        self.store_preferences(next)
    }

    pub(in crate::ui) fn game_lighting_enabled(&self) -> bool {
        !self.hardware.lighting_disabled
            && self.devices.lighting_retry.is_none()
            && self.desk.prefs.data.game_lighting
    }

    pub(in crate::ui) fn save_game_lighting(&mut self, enabled: bool) -> bool {
        let mut next = self.desk.prefs.data.clone();
        next.game_lighting = enabled && next.manage_lighting;
        self.persist_preferences(next)
    }

    pub(in crate::ui) fn game_rules(&self) -> &crate::chroma::Rules {
        &self.desk.prefs.data.game_lighting_rules
    }
    pub(in crate::ui) fn save_game_rules(&mut self, rules: crate::chroma::Rules) -> bool {
        if !crate::chroma::valid_rules(&rules) {
            return false;
        }
        let mut next = self.desk.prefs.data.clone();
        next.game_lighting_rules = rules;
        self.store_preferences(next)
    }

    pub(in crate::ui) fn finish_welcome(&mut self) -> bool {
        if self.desk.prefs.data.welcome_complete {
            return true;
        }
        let mut next = self.desk.prefs.data.clone();
        next.welcome_complete = true;
        next.tutorials.push(guides::Topic::Dynamic.key().into());
        next.tutorials.push(guides::Topic::Pod.key().into());
        if self.library.macros.is_empty() {
            next.tutorials.push(guides::Topic::Macro.key().into());
        }
        self.store_preferences(next)
    }

    // Retain the saved shortcut ID while its device is absent. The menu
    // and keyboard handler must agree on which editors can be opened.
    fn shortcut_page(&self, id: usize) -> Option<Screen> {
        if let Some(model) = shortcut_model(id) {
            return self
                .profile_models()
                .contains(&model)
                .then_some(Screen::Product);
        }
        let page = shortcut_screen(id)?;
        let target = match page {
            Screen::Customize | Screen::Performance | Screen::Lighting | Screen::Power => {
                Target::Mouse
            }
            Screen::DockLighting => Target::Dock,
            _ => return Some(page),
        };
        self.has_profile_target(target).then_some(page)
    }

    /// A take, a panel or a field on the page is using the keys or mouse buttons.
    fn page_input_busy(&self, ctx: &Context) -> bool {
        self.editor.armed.is_some()
            || self.editor.record_at.is_some()
            || self.editor.loading
            || self.macro_waits_for_input(ctx)
            || self.desk.games_open
            || self.desk.more
            || self.desk.assignment
    }

    pub(super) fn refresh_shortcut_enabled(&self) -> bool {
        const F5: crate::hotkeys::Chord = crate::hotkeys::Chord { usage: 62, mods: 0 };
        self.desk.prefs.data.shortcuts
            && !(self.page == Screen::Macro && self.editor.record.shortcut == Some(F5))
    }

    /// Refresh can replace the values being dragged. Let the control process
    /// the entire gesture, including a release in the same frame as F5.
    pub(super) fn refresh_key(&self, ui: &Ui) -> bool {
        self.refresh_shortcut_enabled()
            && ui.is_enabled()
            && ui.ctx().dragged_id().is_none()
            && ui.ctx().drag_stopped_id().is_none()
            && !self.modal_input_blocked()
            && self.desk.guide.is_none()
            && !self.page_input_busy(ui.ctx())
            && !keyboard::listening(ui.ctx())
            && !Popup::is_any_open(ui.ctx())
            && !ui.ctx().text_edit_focused()
            && ui.memory(|m| m.top_modal_layer().is_none())
            && ui.input_mut(|i| {
                let pressed = i.events.iter().any(|e| {
                    matches!(
                        e,
                        Event::Key {
                            key: Key::F5,
                            pressed: true,
                            repeat: false,
                            modifiers: Modifiers::NONE,
                            ..
                        }
                    )
                });
                pressed
                    && !i.pointer.any_down()
                    && !i.pointer.any_released()
                    && !edit_cancelled(i)
                    && i.consume_key(Modifiers::NONE, Key::F5)
            })
    }

    /// A number field saves what was typed when it loses focus, but not while
    /// a mouse button is held over it. Release it once the button is up, and
    /// leave the page a frame later.
    fn leave_field(&mut self, ui: &Ui, forward: bool, released: bool) {
        let (stop, busy) = ui.input(|i| {
            let p = &i.pointer;
            (
                edit_cancelled(i) || p.primary_pressed(),
                p.any_down() || p.any_pressed() || p.any_released(),
            )
        });
        if stop {
            return;
        }
        if released {
            self.jump(forward);
            return;
        }
        if !busy {
            ui.memory_mut(|m| {
                if let Some(id) = m.focused() {
                    m.surrender_focus(id);
                }
            });
        }
        self.desk.leaving_field = Some((forward, !busy));
        ui.ctx().request_repaint();
    }

    pub(super) fn desktop_input(&mut self, ui: &Ui) {
        let leaving = self.desk.leaving_field.take();
        if self.modal_input_blocked() || self.desk.guide.is_some() {
            return;
        }
        if self.page != Screen::Settings {
            self.desk.prefs.launch = None;
        }
        if self.page_input_busy(ui.ctx()) {
            return;
        }
        if let Some((forward, released)) = leaving {
            self.leave_field(ui, forward, released);
            return;
        }
        match navigation(ui, &self.desk.prefs.data) {
            Some(page @ (TargetPage::Previous | TargetPage::Next)) => {
                let forward = matches!(page, TargetPage::Next);
                if ui.memory(|m| m.focused().is_some()) {
                    self.desk.leaving_field = Some((forward, false));
                    ui.ctx().request_repaint();
                } else {
                    self.jump(forward);
                }
            }
            Some(TargetPage::Tab(command)) => self.tab_command(command),
            Some(TargetPage::Page(id)) => match self.shortcut_page(id) {
                Some(Screen::Product) => {
                    if let Some(pid) =
                        shortcut_model(id).and_then(|model| self.hardware.profile_connection(model))
                    {
                        self.open_product(pid);
                    } else {
                        self.go(Screen::Devices);
                    }
                }
                Some(page) => self.go(page),
                None => {
                    self.msg = unavailable_destination(id);
                    self.go(Screen::Devices);
                }
            },
            None => (),
        }
    }

    #[cfg(target_os = "macos")]
    pub(in crate::ui) fn menu_temperatures(&self) -> bool {
        cfg!(target_arch = "aarch64") && self.desk.prefs.data.menu_temperatures
    }
    #[cfg(target_os = "macos")]
    pub(in crate::ui) fn save_menu_temperatures(&mut self, enabled: bool) -> bool {
        let mut next = self.desk.prefs.data.clone();
        next.menu_temperatures = enabled;
        self.store_preferences(next)
    }
    pub(in crate::ui) fn notice_preferences(&self) -> notifications::Options {
        self.desk.prefs.data.desktop_notices
    }
    #[cfg(test)]
    pub(in crate::ui) fn test_notice_preferences(&mut self, value: notifications::Options) {
        self.desk.prefs.data.desktop_notices = value;
    }
    pub(in crate::ui) fn authorized_speakers(
        &self,
    ) -> &std::collections::BTreeSet<crate::catalog::levels::outputs::Pair> {
        &self.desk.prefs.data.speaker_pairs
    }
    pub(in crate::ui) fn speaker_consent(
        &mut self,
        pid: u16,
        pair: Option<crate::catalog::levels::outputs::Pair>,
    ) {
        let mut next = self.desk.prefs.data.clone();
        if let Some(p) = pair {
            if !p.valid() || p.pid != pid {
                return;
            }
            next.speaker_pairs.insert(p);
            if next.speaker_pairs.len() > 64 {
                self.info(
                    "Disable an existing speaker button before adding more playback devices.",
                );
                return;
            }
        } else {
            next.speaker_pairs.retain(|p| p.pid != pid);
        }
        self.store_preferences(next);
    }
    pub(in crate::ui) fn active_profiles(&self) -> &crate::ui::resume::Book {
        &self.desk.prefs.data.active_profiles
    }
    pub(in crate::ui) fn mouse_settings(&self) -> &crate::ui::automatic::remember::Book {
        &self.desk.prefs.data.mouse_settings
    }
    pub(in crate::ui) fn save_mouse_settings(
        &mut self,
        edit: impl FnOnce(&mut crate::ui::automatic::remember::Book),
    ) {
        let mut next = self.desk.prefs.data.clone();
        edit(&mut next.mouse_settings);
        if next.mouse_settings != self.desk.prefs.data.mouse_settings {
            self.store_preferences(next);
        }
    }
    pub(in crate::ui) fn save_active_profiles(
        &mut self,
        edit: impl FnOnce(&mut crate::ui::resume::Book),
    ) {
        let mut next = self.desk.prefs.data.clone();
        edit(&mut next.active_profiles);
        self.store_preferences(next);
    }
    pub(in crate::ui) fn restore_settings(&self) -> &crate::catalog::restore::Book {
        &self.desk.prefs.data.device_restore
    }
    pub(in crate::ui) fn save_restore_settings(
        &mut self,
        edit: impl FnOnce(&mut crate::catalog::restore::Book),
    ) {
        let mut next = self.desk.prefs.data.clone();
        edit(&mut next.device_restore);
        self.store_preferences(next);
    }
    #[cfg(any(windows, target_os = "linux"))]
    pub(in crate::ui) fn media_approved(&self, pid: u16, profile: &str) -> bool {
        self.desk
            .prefs
            .data
            .media_rows
            .get(&pid)
            .is_some_and(|names| names.contains(profile))
    }
    #[cfg(any(windows, target_os = "linux"))]
    pub(in crate::ui) fn approve_media(&mut self, pid: u16, profile: String, allow: bool) -> bool {
        let mut next = self.desk.prefs.data.clone();
        if allow {
            next.media_rows.entry(pid).or_default().insert(profile);
        } else if let Some(names) = next.media_rows.get_mut(&pid) {
            names.remove(&profile);
            if names.is_empty() {
                next.media_rows.remove(&pid);
            }
        }
        self.store_preferences(next)
    }
    pub(in crate::ui) fn local_approvals(
        &self,
    ) -> &BTreeMap<u16, crate::catalog::onboard::local::Automatic> {
        &self.desk.prefs.data.local_playback
    }
    /// Legacy approvals followed the editor selection. Preserve that choice
    /// before saving a different editor tab, including offline profile edits.
    pub(in crate::ui) fn preserve_local_playback(
        &mut self,
        library: &Library,
    ) -> anyhow::Result<()> {
        let mut changed = None;
        for (&pid, approval) in self.local_approvals() {
            if approval.selection().is_none()
                && let Some(p) = crate::catalog::PRODUCTS.get(&pid)
                && let Some(set) = self.library.products.get(&p.model)
                && library
                    .products
                    .get(&p.model)
                    .is_none_or(|s| s.selected != set.selected)
            {
                let prefs = changed.get_or_insert_with(|| self.desk.prefs.data.clone());
                prefs
                    .local_playback
                    .get_mut(&pid)
                    .unwrap()
                    .select(&set.selected);
            }
        }
        if let Some(prefs) = changed
            && !self.store_preferences(prefs)
        {
            anyhow::bail!(
                "{}",
                self.desk
                    .message
                    .as_deref()
                    .unwrap_or("Local playback stopped unexpectedly")
            );
        }
        Ok(())
    }
    pub(in crate::ui) fn save_local_approval(
        &mut self,
        pid: u16,
        plan: crate::catalog::onboard::local::Automatic,
    ) -> bool {
        let mut next = self.desk.prefs.data.clone();
        if plan.empty() {
            next.local_playback.remove(&pid);
        } else {
            next.local_playback.insert(pid, plan);
        }
        self.store_preferences(next)
    }

    pub(in crate::ui) fn edit_local_approvals(
        &mut self,
        model: u16,
        edit: impl Fn(&mut crate::catalog::onboard::local::Automatic),
    ) {
        if self.local_approvals().is_empty() {
            return;
        }
        let mut next = self.desk.prefs.data.clone();
        next.local_playback.retain(|pid, plan| {
            if PRODUCTS.get(pid).is_some_and(|p| p.model == model) {
                edit(plan);
            }
            !plan.empty()
        });
        self.store_preferences(next);
    }

    pub(in crate::ui) fn tested_switches(
        &mut self,
        pid: u16,
        t: &mut crate::catalog::onboard::actuation::magnetic::Table,
    ) {
        let k = format!("{pid:04x}-{}", t.fingerprint());
        let old = self.desk.prefs.data.tested_switches.get(&k);
        if t.calibrated.is_empty() {
            if let Some(keys) = old {
                t.calibrated.clone_from(keys);
            }
            return;
        }
        if let Some(keys) = old {
            t.calibrated.extend(keys);
        }
        if old == Some(&t.calibrated) {
            return;
        }
        let mut next = self.desk.prefs.data.clone();
        next.tested_switches.insert(k, t.calibrated.clone());
        self.store_preferences(next);
    }
    pub(in crate::ui) fn save_hue_settings(&mut self) -> bool {
        let mut next = self.desk.prefs.data.clone();
        next.hue = self.wifi.hue.presets.clone();
        self.store_preferences(next)
    }
    pub(in crate::ui) fn room_options(&self, l: crate::wifi::Light) -> crate::wifi::room::Options {
        self.desk
            .prefs
            .data
            .room
            .get(&l.key())
            .copied()
            .unwrap_or_default()
    }
    pub(in crate::ui) fn discard_room_options(&mut self, l: crate::wifi::Light) -> Result<()> {
        let key = l.key();
        let path = self.desk.prefs.path()?;
        if self.desk.prefs.data.room.contains_key(&key) {
            let mut next = self.desk.prefs.data.clone();
            next.room.remove(&key);
            next.save(&path, &self.desk.prefs.data)?;
            self.install_preferences(next);
        } else {
            // A newer grant from a second instance must not survive re-adding
            // the light, even when this window has no rules to remove.
            let _guard = crate::storage::lock_workspace_file(&path)?;
            let saved = Preferences::decode(crate::storage::read_optional(&path)?.as_deref())?;
            ensure!(
                !saved.room.contains_key(&key),
                "Another instance changed these preferences. Reopen UnSynapsed first."
            );
        }
        Ok(())
    }
    pub(in crate::ui) fn save_room_options(
        &mut self,
        l: crate::wifi::Light,
        options: crate::wifi::room::Options,
    ) -> bool {
        let mut next = self.desk.prefs.data.clone();
        next.room.insert(l.key(), options);
        self.store_preferences(next)
    }
    pub(in crate::ui) fn calibrations(&self) -> &matcher::Book {
        &self.desk.prefs.data.calibrations
    }
    pub(in crate::ui) fn save_calibrations(&mut self, bank: matcher::Book) -> bool {
        if self.calibrations() == &bank {
            return true;
        }
        let mut next = self.desk.prefs.data.clone();
        next.calibrations = bank;
        self.store_preferences(next)
    }
    pub(in crate::ui) fn mixer_presets(&self) -> &MixerBank {
        &self.desk.prefs.data.mixer
    }
    pub(in crate::ui) fn save_mixers(&mut self, bank: &MixerBank) -> bool {
        if let Err(e) = bank.validate() {
            self.info(e.to_string());
            return false;
        }
        let mut next = self.desk.prefs.data.clone();
        next.mixer = bank.clone();
        next.global.retain(|link| link.mixer_is_present(bank));
        self.store_preferences(next)
    }
    #[cfg(windows)]
    pub(in crate::ui) fn hybrid_legacy_startup(
        &self,
    ) -> Option<&crate::ui::game_keys::HybridStartup> {
        self.desk.prefs.data.hybrid_startup.as_ref()
    }

    #[cfg(windows)]
    pub(in crate::ui) fn hybrid_profile_startups(&self) -> &[crate::ui::game_keys::HybridStartup] {
        &self.desk.prefs.data.hybrid_profile_startups
    }

    #[cfg(windows)]
    pub(in crate::ui) fn hybrid_startups(
        &self,
    ) -> impl Iterator<Item = &crate::ui::game_keys::HybridStartup> {
        self.hybrid_legacy_startup()
            .into_iter()
            .chain(self.hybrid_profile_startups())
    }

    #[cfg(windows)]
    pub(in crate::ui) fn save_hybrid_startups(
        &mut self,
        legacy: Option<crate::ui::game_keys::HybridStartup>,
        grants: Vec<crate::ui::game_keys::HybridStartup>,
    ) -> bool {
        if !crate::ui::game_keys::HybridStartup::valid_all(legacy.iter().chain(&grants)) {
            self.info("Could not save preferences.");
            return false;
        }
        let mut next = self.desk.prefs.data.clone();
        next.hybrid_startup = legacy;
        next.hybrid_profile_startups = grants;
        self.store_preferences(next)
    }

    pub(in crate::ui) fn startup_lighting(&self) -> &BTreeMap<crate::studio::Output, Startup> {
        &self.desk.prefs.data.startup_lighting
    }
    pub(in crate::ui) fn save_startup_lighting(
        &mut self,
        target: crate::studio::Output,
        approval: Option<Startup>,
    ) -> bool {
        // Neither approving nor revoking should dispatch a scene in this run.
        // A failed save also cancels any pending attempt on this device.
        self.studio.startup.remove(&target);
        let mut next = self.desk.prefs.data.clone();
        next.forget_startup_aside(target);
        match approval {
            Some(approval) => next.startup_lighting.insert(target, approval),
            None => next.startup_lighting.remove(&target),
        };
        self.store_preferences(next)
    }
    pub(in crate::ui) fn global_links(&self) -> &[shortcuts::Link] {
        &self.desk.prefs.data.global
    }
    pub(in crate::ui) fn import_macro_links(&self) -> std::collections::BTreeSet<String> {
        self.desk.prefs.data.macro_links()
    }
    // The editor saves on a later frame and the write can fail. Do not
    // let a new global action take the key that would return on restart.
    pub(in crate::ui) fn record_reservations(&self) -> [Option<crate::hotkeys::Chord>; 2] {
        [
            self.editor.record.shortcut,
            self.desk.prefs.data.record.shortcut,
        ]
    }
    /// Disarm exactly the reviewed camera shortcuts and reconnect settings
    /// in one desktop save before clearing any camera values in the library.
    pub(in crate::ui) fn clear_camera_links(
        &mut self,
        profile: &str,
        links: &[shortcuts::Link],
        reconnect: &std::collections::BTreeMap<
            String,
            std::collections::BTreeMap<String, crate::catalog::Value>,
        >,
    ) -> bool {
        let mut next = self.desk.prefs.data.clone();
        next.global.retain(|link| !links.contains(link));
        for (unit, fields) in reconnect {
            if let Some(saved) = next
                .device_restore
                .get_mut(unit)
                .and_then(|d| d.profiles.get_mut(profile))
            {
                saved.values.retain(|key, _| !fields.contains_key(key));
            }
        }
        self.store_preferences(next)
    }
    pub(in crate::ui) fn save_global_links(&mut self, links: Vec<shortcuts::Link>) -> bool {
        if !self.check_recording_reservation(&links) {
            return false;
        }
        let mut next = self.desk.prefs.data.clone();
        next.global = links;
        self.store_preferences(next)
    }
    pub(in crate::ui) fn stand_book(&self) -> &shortcuts::stand::Book {
        &self.desk.prefs.data.stand
    }
    pub(in crate::ui) fn save_stand_book(&mut self, book: shortcuts::stand::Book) -> bool {
        if !book.valid() {
            self.info("Review the headset stand actions.");
            return false;
        }
        let mut next = self.desk.prefs.data.clone();
        next.stand = book;
        self.store_preferences(next)
    }
    pub(in crate::ui) fn game_links(&self) -> &crate::games::Games {
        self.desk.game_links()
    }
    pub(in crate::ui) fn linked_inputs_paused(&self) -> bool {
        self.desk.prefs.data.pause_linked_inputs
    }
    pub(in crate::ui) fn pause_linked_inputs(&mut self, paused: bool) -> bool {
        let mut next = self.desk.prefs.data.clone();
        next.pause_linked_inputs = paused;
        self.store_preferences(next)
    }
    pub(in crate::ui) fn save_input_approvals(
        &mut self,
        changes: &[(String, Option<[u8; 32]>)],
    ) -> bool {
        let mut next = self.desk.prefs.data.clone();
        for (id, approval) in changes {
            let Some(game) = next.games.get_mut(id) else {
                return false;
            };
            game.local_approval = *approval;
        }
        self.store_preferences(next)
    }
    pub(in crate::ui) fn imported_game_links(&self) -> &[ImportedLink] {
        &self.desk.prefs.data.imported_games
    }
    pub(in crate::ui) fn dismiss_imported_link(&mut self, link: &ImportedLink) {
        let mut next = self.desk.prefs.data.clone();
        next.imported_games.retain(|l| l != link);
        self.store_preferences(next);
    }
    pub(in crate::ui) fn save_game_links(&mut self, games: crate::games::Games) -> bool {
        self.commit_game_links(games, None)
    }
    pub(in crate::ui) fn commit_game_links(
        &mut self,
        games: crate::games::Games,
        consumed: Option<&ImportedLink>,
    ) -> bool {
        self.commit_game_links_with_hidden(games, consumed, self.hidden_discoveries().clone())
    }
    pub(in crate::ui) fn hidden_discoveries(&self) -> &crate::games::installed::HiddenGames {
        self.desk.hidden_discoveries()
    }
    pub(in crate::ui) fn save_hidden_discoveries(
        &mut self,
        hidden: crate::games::installed::HiddenGames,
    ) -> bool {
        let mut next = self.desk.prefs.data.clone();
        if !Self::valid_hidden_discoveries(&hidden) {
            self.info("Invalid hidden game selection");
            return false;
        }
        next.hidden_discoveries = hidden;
        self.store_preferences(next)
    }
    fn valid_hidden_discoveries(hidden: &crate::games::installed::HiddenGames) -> bool {
        hidden.len() <= 8192
            && hidden
                .iter()
                .all(|(id, game)| crate::games::installed::valid_discovery_id(id) && game.valid())
    }
    pub(in crate::ui) fn commit_game_links_with_hidden(
        &mut self,
        mut games: crate::games::Games,
        consumed: Option<&ImportedLink>,
        hidden: crate::games::installed::HiddenGames,
    ) -> bool {
        if !Self::valid_hidden_discoveries(&hidden) {
            self.info("Invalid hidden game selection");
            return false;
        }
        for (id, game) in &mut games {
            game.retain_approval(self.game_links().get(id));
        }
        let mut next = self.desk.prefs.data.clone();
        if let Some(link) = consumed {
            let Some(index) = next.imported_games.iter().position(|l| l == link) else {
                self.info("This suggestion changed. Open it again.");
                return false;
            };
            next.imported_games.remove(index);
        }
        next.games = games;
        next.hidden_discoveries = hidden;
        let saved = self.store_preferences(next);
        if saved {
            self.review_changed_links();
        }
        saved
    }
    pub(in crate::ui) fn timelines(&self) -> &BTreeMap<String, crate::studio::Timeline> {
        &self.desk.prefs.data.timelines
    }
    pub(in crate::ui) fn saved_scenes(&self) -> &BTreeMap<String, Light> {
        &self.desk.prefs.data.scenes
    }
    pub(in crate::ui) fn store_record_settings(&mut self) {
        // The macro library owns delay mode. Preserve the legacy preference
        // without letting the last open macro set the mode for the next one.
        let mut record = self.editor.record;
        record.timing = self.desk.prefs.data.record.timing;
        if self.desk.prefs.data.record != record && record.valid() {
            let mut next = self.desk.prefs.data.clone();
            next.record = record;
            self.store_preferences(next);
        }
    }
    pub(in crate::ui) fn window_options(&self) -> WindowOptions {
        if self.devices.current.is_some() {
            return self.devices.window;
        }
        let prefs = &self.desk.prefs.data;
        WindowOptions {
            start_in_tray: prefs.start_in_tray,
            reopen_last_tab: prefs.reopen_last_tab,
            show_changelog_after_updates: prefs.show_changelog_after_updates,
            changelog_devices_expanded: prefs.changelog_devices_expanded,
        }
    }

    pub(in crate::ui) fn request_window_option(&mut self, change: impl FnOnce(&mut WindowOptions)) {
        let current = self.window_options();
        change(self.devices.window_request.get_or_insert(current));
    }

    pub(in crate::ui) fn save_window_options(&mut self, options: WindowOptions) -> bool {
        let mut next = self.desk.prefs.data.clone();
        next.start_in_tray = options.start_in_tray;
        if next.reopen_last_tab && !options.reopen_last_tab {
            next.extensions.remove(tabs::last::KEY);
        }
        next.reopen_last_tab = options.reopen_last_tab;
        next.show_changelog_after_updates = options.show_changelog_after_updates;
        next.changelog_devices_expanded = options.changelog_devices_expanded;
        self.store_preferences(next)
    }

    pub(in crate::ui) fn changelog_startup(&mut self) -> bool {
        let current = crate::update::CURRENT;
        let data = &self.desk.prefs.data;
        let previous = data
            .last_changelog_version
            .as_deref()
            .and_then(|v| semver::Version::parse(v).ok());
        let Some(current) = semver::Version::parse(current).ok() else {
            return false;
        };
        let newer = previous
            .as_ref()
            .is_some_and(|old| current.cmp_precedence(old).is_gt());
        if newer && data.show_changelog_after_updates {
            return true;
        }
        if previous.is_none() || newer {
            self.changelog_seen();
        }
        false
    }

    pub(in crate::ui) fn changelog_seen(&mut self) {
        let mut next = self.desk.prefs.data.clone();
        next.last_changelog_version = Some(crate::update::CURRENT.into());
        self.store_preserving_status(next);
    }

    fn store_preferences(&mut self, data: Preferences) -> bool {
        if data == self.desk.prefs.data {
            return true;
        }
        self.persist_preferences(data)
    }

    // Lighting switches call this directly. After a failed opt-out, the
    // cached settings can still say "on" while the runtime is already off.
    fn persist_preferences(&mut self, data: Preferences) -> bool {
        match self
            .desk
            .prefs
            .path()
            .and_then(|file| data.save(&file, &self.desk.prefs.data))
        {
            Ok(()) => {
                self.install_preferences(data);
                self.msg = "Preferences saved locally.".into();
                true
            }
            Err(e) => {
                self.info(format!("Could not save preferences. {e:#}"));
                false
            }
        }
    }
    fn install_preferences(&mut self, data: Preferences) {
        let previous = &self.desk.prefs.data;
        if self.devices.current.is_none()
            && !unsynapsed_engine::TEST_SUPPORT
            && (data.gaming_fullscreen_exceptions != previous.gaming_fullscreen_exceptions
                || data.gaming_fullscreen_folders != previous.gaming_fullscreen_folders
                || data.gaming_return_on_focus_loss != previous.gaming_return_on_focus_loss)
        {
            crate::foreground::gaming::replace(
                &data.gaming_fullscreen_exceptions,
                &data.gaming_fullscreen_folders,
                data.gaming_return_on_focus_loss,
            );
        }
        if data.timelines != previous.timelines {
            self.shortcuts
                .room_scenes_changed(&previous.timelines, &data.timelines);
            self.studio.timelines_changed();
            self.wifi.timelines_changed(&data.timelines);
        }
        // Importing, editing, deleting or renaming a scene is local.
        // Never dispatch it as a side effect of that operation.
        self.studio.startup.retain(|target, _| {
            previous
                .startup_lighting
                .get(target)
                .is_some_and(|approval| {
                    data.startup_lighting.get(target) == Some(approval)
                        && data.timelines.get(&approval.name)
                            == previous.timelines.get(&approval.name)
                })
        });
        let links_changed = previous.global != data.global;
        if links_changed {
            self.shortcuts.links_changed(&previous.global, &data.global);
        }
        let sources_changed = links_changed || previous.stand != data.stand;
        if sources_changed || previous.games != data.games {
            self.shortcuts.revoke_launches();
        }
        self.desk.hide_notices = data.hide_notices;
        let approvals_changed = previous.active_profiles != data.active_profiles
            || previous.local_playback != data.local_playback;
        self.desk.prefs.data = data;
        if sources_changed {
            self.recheck_local_source();
        }
        if approvals_changed {
            self.recheck_game_returns();
        }
    }

    pub(in crate::ui) fn offer_tutorial(&mut self, topic: guides::Topic, ui: &Ui) {
        if self.desk.guide.is_none()
            && !self.desk.prefs.skipped.contains(topic.key())
            && self
                .desk
                .prefs
                .data
                .tutorials
                .iter()
                .any(|t| t == topic.key())
            && ui.is_enabled()
            && !Popup::is_any_open(ui.ctx())
            && !ui.input(|i| i.pointer.any_down() || i.pointer.any_released())
            && self.welcome.is_none()
            && !self.desk.assignment
            && !self.desk.more
            && self.desk.message.is_none()
            && self.confirmation.is_none()
            && !self.editor.loading
        {
            self.open_tutorial(topic);
        }
    }
    pub(in crate::ui) fn complete_tutorial(&mut self, topic: guides::Topic) {
        if self
            .desk
            .prefs
            .data
            .tutorials
            .iter()
            .any(|t| t == topic.key())
        {
            let mut next = self.desk.prefs.data.clone();
            next.tutorials.retain(|s| s != topic.key());
            // A locked preference file should not trap someone in a guide.
            if !self.store_preferences(next) {
                self.desk.prefs.skipped.insert(topic.key());
            }
        }
    }

    pub(in crate::ui) fn api_config(&self) -> &crate::local_api::Config {
        if self.desk.prefs.api_suspended.is_some() {
            static OFF: std::sync::LazyLock<crate::local_api::Config> =
                std::sync::LazyLock::new(Default::default);
            return &OFF;
        }
        self.configured_api()
    }

    fn configured_api(&self) -> &crate::local_api::Config {
        self.desk
            .prefs
            .data
            .local_api
            .as_ref()
            .unwrap_or_else(|| crate::local_api::Config::initial())
    }

    fn save_api_config(&mut self, mut config: crate::local_api::Config, rotate: bool) {
        // Retire the old listener even if generating or saving its replacement fails.
        self.devices.api.revoke();
        if !config.enabled {
            config.token.clear();
        } else if (rotate || self.desk.prefs.data.local_api.is_none() || !config.valid_token())
            && let Err(e) = config.regenerate()
        {
            self.desk.prefs.api_suspended = Some(ApiSuspension::Unavailable);
            self.info(e.to_string());
            return;
        }
        // A token supplied through the environment stays in memory. The first
        // explicit Settings change creates a separate credential for the file.
        self.persist_api_config(config);
    }

    fn persist_api_config(&mut self, config: crate::local_api::Config) {
        let mut next = self.desk.prefs.data.clone();
        next.local_api = Some(config.clone());
        // Even reverting to the last known settings must check the file. A
        // concurrent writer may have enabled the API since our last read.
        self.desk.prefs.api_suspended =
            (!self.persist_preferences(next)).then_some(ApiSuspension::Unsaved(config));
    }

    fn retry_api_config(&mut self, enable: bool) {
        let Some(ApiSuspension::Unsaved(config)) = &self.desk.prefs.api_suspended else {
            return;
        };
        let mut retry = config.clone();
        if !enable && retry.enabled {
            retry = crate::local_api::Config {
                port: self.configured_api().port,
                ..Default::default()
            };
        }
        self.persist_api_config(retry);
    }

    fn local_api_settings(&mut self, ui: &mut Ui) {
        card(ui, |ui| {
            heading(ui, tr("Local API"));
            caption(
                ui,
                tr("Read-only access to cached device information on this computer."),
            );
            if self.devices.current.is_some() {
                caption(ui, tr("Manage the local API from the main workspace."));
                return;
            }
            if let Some(reason) = &self.desk.prefs.api_suspended {
                caption(
                    ui,
                    tr(
                        "Local API stopped for this session. Saved settings may enable it again on restart.",
                    ),
                );
                if let ApiSuspension::Unsaved(config) = reason {
                    ui.label(format!("127.0.0.1:{}", config.port));
                    let enable = config.enabled
                        && ui
                            .add(Button::new(tr("Retry saving and enable Local API")).wrap())
                            .clicked();
                    if enable
                        || ui
                            .add(Button::new(tr("Save with Local API disabled")).wrap())
                            .clicked()
                    {
                        self.retry_api_config(enable);
                        ui.ctx().request_repaint();
                    }
                }
                return;
            }
            let mut config = self.api_config().clone();
            let mut changed = ui
                .checkbox(&mut config.enabled, tr("Enable Local API"))
                .changed();
            ui.horizontal(|ui| {
                ui.label("127.0.0.1:");
                // Keep the current listener until the port edit is committed.
                let draft = ui.id().with("port");
                let mut port = ui
                    .data_mut(|d| d.remove_temp::<u16>(draft))
                    .unwrap_or(config.port);
                // A malformed environment port reads as zero. Opening Settings
                // must not substitute a valid port and start a listener.
                let edit = ui.add_sized(
                    [ui.available_width().max(1.), ui.spacing().interact_size.y],
                    numeric_drag(&mut port, 1..=65535, |field| {
                        field.update_while_editing(false)
                    }),
                );
                if edit.dragged() {
                    ui.data_mut(|d| d.insert_temp(draft, port));
                } else if (edit.changed() || edit.drag_stopped()) && port != config.port {
                    config.port = port;
                    changed = true;
                }
            });
            ui.add_space(4.);
            let rotate = ui
                .vertical(|ui| {
                    if ui
                        .add_enabled(
                            config.enabled && !changed && self.devices.api.serving(&config),
                            Button::new(tr("Copy API token"))
                                .min_size(Vec2::new(
                                    ui.available_width(),
                                    ui.spacing().interact_size.y,
                                ))
                                .wrap(),
                        )
                        .clicked()
                    {
                        ui.ctx().copy_text(config.token.clone());
                    }
                    ui.add_enabled(
                        config.enabled,
                        Button::new(tr("Regenerate API token"))
                            .min_size(Vec2::new(
                                ui.available_width(),
                                ui.spacing().interact_size.y,
                            ))
                            .wrap(),
                    )
                    .clicked()
                })
                .inner;
            if changed || rotate {
                self.save_api_config(config, rotate);
                ui.ctx().request_repaint();
            }
            if self
                .desk
                .prefs
                .data
                .local_api
                .as_ref()
                .is_some_and(|saved| saved.enabled && saved.valid_token())
            {
                caption(
                    ui,
                    tr("The API token is stored in desktop.json. Keep the file and token private."),
                );
            }
            if let Some(status) = self.devices.api.status(self.devices.game_lighting) {
                caption(ui, status);
            }
        });
    }

    // Keep the settings content centered on wide windows and fluid on narrow ones.
    fn settings_page(
        &mut self,
        ui: &mut Ui,
        max_width: f32,
        content: impl FnOnce(&mut Self, &mut Ui),
    ) {
        ui.add_space(16.);
        ui.horizontal_top(|ui| {
            let available = ui.available_width();
            let width = (available - 32.).clamp(1., max_width);
            ui.add_space(((available - width) * 0.5).max(0.));
            ui.vertical(|ui| {
                ui.set_width(width);
                ui.set_max_width(width);
                ui.spacing_mut().item_spacing.y = 9.;
                ui.spacing_mut().interact_size.y = 30.;
                content(self, ui);
            });
        });
    }

    fn settings_columns(
        &mut self,
        ui: &mut Ui,
        left: fn(&mut Self, &mut Ui),
        right: fn(&mut Self, &mut Ui),
    ) {
        self.settings_page(ui, 1180., |app, ui| {
            let split = ui.available_width() >= 940.;
            shared_card_columns(ui, 2, split, |ui, column| {
                if column == 0 {
                    left(app, ui);
                } else {
                    right(app, ui);
                }
            });
        });
    }

    pub(in crate::ui) fn fullscreen_exceptions(&self) -> &std::collections::BTreeSet<String> {
        &self.desk.prefs.data.gaming_fullscreen_exceptions
    }

    pub(in crate::ui) fn save_fullscreen_exceptions(
        &mut self,
        names: std::collections::BTreeSet<String>,
        folders: std::collections::BTreeSet<String>,
    ) -> bool {
        if self.devices.current.is_some()
            || self.devices.desktop_unavailable
            || !crate::foreground::gaming::valid_rules(&names, &folders)
        {
            return false;
        }
        let mut next = self.desk.prefs.data.clone();
        next.gaming_fullscreen_exceptions = names;
        next.gaming_fullscreen_folders = folders;
        self.store_preserving_status(next)
    }

    pub(in crate::ui) fn gaming_return_on_focus_loss(&self) -> bool {
        if self.devices.current.is_some() && !unsynapsed_engine::TEST_SUPPORT {
            crate::foreground::gaming::return_on_focus_loss()
        } else {
            !cfg!(windows) || self.desk.prefs.data.gaming_return_on_focus_loss
        }
    }

    #[cfg(windows)]
    fn save_gaming_return_on_focus_loss(&mut self, enabled: bool) -> bool {
        if self.devices.current.is_some() || self.devices.desktop_unavailable {
            return false;
        }
        let mut next = self.desk.prefs.data.clone();
        next.gaming_return_on_focus_loss = enabled;
        self.store_preserving_status(next)
    }

    fn gaming_mode_settings(&mut self, ui: &mut Ui) {
        if self.devices.current.is_some() || self.devices.desktop_unavailable {
            return;
        }
        card(ui, |ui| {
            heading(ui, tr("Gaming Mode"));
            #[cfg(windows)]
            {
                let mut enabled = self.gaming_return_on_focus_loss();
                if field_switch(ui, &mut enabled, tr("Restore on focus loss")).changed() {
                    self.save_gaming_return_on_focus_loss(enabled);
                }
                caption(
                    ui,
                    tr(
                        "Applies to automatic Gaming Mode, Smart Polling and Gaming Audio. When off, keep the active mode until the triggering program exits.",
                    ),
                );
                ui.separator();
            }
            ui.label(tr("Fullscreen exceptions (all devices)"));
            self.fullscreen_exception_controls(ui);
        });
    }

    fn fullscreen_exception_controls(&mut self, ui: &mut Ui) {
        use crate::foreground::gaming;
        let mut saved = gaming::format_rules(
            self.fullscreen_exceptions(),
            &self.desk.prefs.data.gaming_fullscreen_folders,
        );
        let id = ui.id().with("gaming-fullscreen-list");
        // Preserve unsaved edits between frames, but never overwrite an
        // externally restored or otherwise changed set of preferences.
        let mut draft = ui
            .data(|d| d.get_temp::<(String, String)>(id))
            .filter(|(base, _)| base == &saved)
            .map_or_else(|| saved.clone(), |(_, draft)| draft);
        caption(
            ui,
            tr(
                "Enter one application name or folder per line. Use * in application names or after a folder path.",
            ),
        );
        #[cfg(target_os = "linux")]
        if !crate::foreground::LINUX_SESSION.wayland {
            caption(
                ui,
                tr("Use the window class (WM_CLASS) for application names on X11."),
            );
        }
        ScrollArea::vertical()
            .id_salt("fullscreen-list")
            .max_height(180.)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.add(
                    TextEdit::multiline(&mut draft)
                        .font(TextStyle::Monospace)
                        .desired_rows(10)
                        .desired_width(ui.available_width())
                        .hint_text(tr("Enter text to paste")),
                );
            });
        self.fullscreen_folder_picker(ui, &mut draft);

        let parsed = gaming::parse_lines(&draft);
        if let Ok((names, folders)) = &parsed {
            caption(
                ui,
                trf!(
                    "Exceptions: {0}/{1}",
                    names.len() + folders.len(),
                    gaming::MAX_EXCEPTIONS
                ),
            );
        }
        ui.allocate_ui_with_layout(
            vec2(ui.available_width(), ui.spacing().interact_size.y.max(32.)),
            Layout::right_to_left(Align::Center).with_main_wrap(true),
            |ui| {
                if primary(ui, tr("Save changes"), draft != saved && parsed.is_ok())
                    && let Ok((names, folders)) = parsed.as_ref()
                    && self.save_fullscreen_exceptions(names.clone(), folders.clone())
                {
                    saved = gaming::format_rules(names, folders);
                    draft.clone_from(&saved);
                }
                if ui
                    .add_enabled(draft != saved, Button::new(tr("Discard changes")))
                    .clicked()
                {
                    draft.clone_from(&saved);
                }
            },
        );
        if let Err(line) = parsed {
            ui.colored_label(
                Color32::LIGHT_RED,
                trf!("Invalid exception or too many entries on line {0}.", line),
            );
        }
        ui.data_mut(|d| d.insert_temp(id, (saved, draft)));
    }

    fn fullscreen_folder_picker(&mut self, ui: &mut Ui, draft: &mut String) {
        use crate::ui::file_browser::{Browser, Kind};
        let picker = &mut self.desk.prefs.fullscreen_folder_picker;
        let button = if picker.kind().is_some() {
            command(ui, tr("Cancel"))
        } else {
            command(ui, tr("Add folder")).on_hover_text(tr("Includes subfolders."))
        };
        if button.clicked() {
            picker.toggle(Kind::ApplicationFolder, None);
        }
        if let Some(path) = picker.show(ui) {
            if let Some(folder) = crate::foreground::gaming::folder_entry(&path) {
                if !draft.is_empty() && !draft.ends_with('\n') {
                    draft.push('\n');
                }
                draft.push_str(&crate::foreground::gaming::format_rules(
                    &Default::default(),
                    &std::collections::BTreeSet::from([folder]),
                ));
            } else {
                *picker = Browser::Error(
                    Kind::ApplicationFolder,
                    "The selected path contains unsupported characters.".into(),
                );
            }
        }
    }

    pub(in crate::ui) fn automatic_audio_settings(
        &self,
    ) -> &crate::catalog::levels::outputs::automatic::Settings {
        &self.desk.prefs.data.automatic_audio
    }

    pub(in crate::ui) fn save_automatic_audio(
        &mut self,
        settings: crate::catalog::levels::outputs::automatic::Settings,
    ) -> bool {
        if !settings.valid() || self.devices.current.is_some() {
            return false;
        }
        let mut next = self.desk.prefs.data.clone();
        next.automatic_audio = settings;
        self.store_preserving_status(next)
    }

    pub(in crate::ui) fn preferences(&mut self, ui: &mut Ui) {
        self.settings_columns(ui, Self::application_settings, Self::navigation_settings);
    }

    pub(in crate::ui) fn device_preferences(&mut self, ui: &mut Ui) {
        self.settings_columns(
            ui,
            Self::device_application_settings,
            Self::device_firmware_settings,
        );
    }

    fn device_firmware_settings(&mut self, ui: &mut Ui) {
        self.firmware_card(ui);
        self.gaming_mode_settings(ui);
    }

    pub(in crate::ui) fn about_preferences(&mut self, ui: &mut Ui) {
        self.settings_page(ui, 720., |app, ui| {
            app.about_settings(ui);
            app.update_settings(ui);
        });
    }

    pub(in crate::ui) fn lighting_preferences(&mut self, ui: &mut Ui) {
        self.settings_columns(
            ui,
            Self::lighting_left_settings,
            Self::lighting_integration_settings,
        );
    }

    pub(in crate::ui) fn audio_preferences(&mut self, ui: &mut Ui) {
        self.settings_page(ui, 1180., |app, ui| {
            let split = ui.available_width() >= 940.;
            shared_card_columns(ui, 2, split, |ui, column| {
                if column == 0 {
                    app.automatic_audio_card(ui);
                    #[cfg(windows)]
                    app.audio_app_settings(ui);
                    #[cfg(windows)]
                    app.audio_input_channels(ui);
                    #[cfg(target_os = "linux")]
                    app.audio_app_settings(ui);
                } else {
                    app.audio_source_settings(ui);
                    app.audio_processing_settings(ui);
                }
            });
        });
    }

    pub(in crate::ui) fn sound_settings(&self) -> crate::ui::audio_route::Preferences {
        self.desk
            .prefs
            .data
            .system_audio
            .filter(|s| s.valid())
            .unwrap_or_default()
    }

    pub(in crate::ui) fn save_sound_settings(
        &mut self,
        settings: crate::ui::audio_route::Preferences,
    ) -> bool {
        if !settings.valid() {
            return false;
        }
        let mut next = self.desk.prefs.data.clone();
        next.system_audio = Some(settings);
        self.store_preferences(next)
    }

    fn lighting_left_settings(&mut self, ui: &mut Ui) {
        self.lighting_management_settings(ui);
        self.lighting_device_settings(ui);
    }

    pub(in crate::ui) fn profile_preferences(&mut self, ui: &mut Ui) {
        self.settings_columns(ui, Self::profiles, Self::profile_file_settings);
    }

    pub(in crate::ui) fn integration_preferences(&mut self, ui: &mut Ui) {
        #[cfg(windows)]
        self.settings_columns(ui, Self::local_api_settings, Self::external_integrations);
        #[cfg(not(windows))]
        self.settings_page(ui, 1180., Self::local_api_settings);
    }

    fn application_settings(&mut self, left: &mut Ui) {
        card(left, |ui| {
            heading(ui, tr("Auto-launch"));
            let status = self
                .desk
                .prefs
                .launch
                .get_or_insert_with(|| launch(None).map_err(|e| e.to_string()));
            match status {
                Ok(enabled) => {
                    if ui
                        .checkbox(enabled, tr("Start UnSynapsed when I sign in"))
                        .changed()
                    {
                        *status = launch(Some(*enabled)).map_err(|e| e.to_string());
                    }
                }
                Err(reason) => {
                    ui.label(notice(reason));
                    if command(ui, tr("Check again")).clicked() {
                        self.desk.prefs.launch = None;
                    }
                }
            }
            caption(
                ui,
                tr("Turn off sign-in launch before moving the executable."),
            );
            let mut tray = self.start_in_tray();
            if ui
                .add_enabled(
                    self.tray.is_some() || tray,
                    Checkbox::new(&mut tray, tr("Start in the system tray")),
                )
                .changed()
            {
                self.request_window_option(|options| options.start_in_tray = tray);
            }
            caption(
                ui,
                tr(
                    "Open the app again or choose Show Window in the tray. If the tray is unavailable the window stays open.",
                ),
            );
            let mut reopen = self.window_options().reopen_last_tab;
            if ui
                .checkbox(&mut reopen, tr("Reopen the last tab on startup"))
                .changed()
            {
                self.request_window_option(|options| options.reopen_last_tab = reopen);
            }
            self.quit_button(ui);
        });
        card(left, |ui| {
            heading(ui, tr("Notifications"));
            let mut show = !self.desk.hide_notices;
            if ui
                .checkbox(&mut show, tr("Show status messages in UnSynapsed"))
                .changed()
            {
                let mut next = self.desk.prefs.data.clone();
                next.hide_notices = !show;
                self.store_preferences(next);
            }
            #[cfg(target_os = "macos")]
            if cfg!(target_arch = "aarch64") {
                let mut enabled = self.devices.menu_temperatures;
                if ui
                    .add_enabled(
                        self.tray.is_some() || enabled,
                        Checkbox::new(
                            &mut enabled,
                            tr("Show CPU and GPU temperatures in the menu bar"),
                        ),
                    )
                    .changed()
                {
                    self.devices.menu_temperatures_request = Some(enabled);
                }
                caption(
                    ui,
                    tr("Read available sensors every two seconds, even when the window is hidden."),
                );
            }
            let mut options = self.notice_preferences();
            if options.edit(ui, self.tray.is_some()) {
                let mut next = self.desk.prefs.data.clone();
                next.desktop_notices = options;
                self.store_preferences(next);
            }
            if self.devices.current.is_some() || !self.devices.cards.is_empty() {
                caption(
                    ui,
                    tr(
                        "Each numbered device uses its own notification settings, even when another editor is open.",
                    ),
                );
            }
            caption(
                ui,
                tr("Progress indicators and hardware confirmations always appear."),
            );
        });
        #[cfg(windows)]
        {
            self.display_settings(left);
        }
    }

    fn update_settings(&mut self, ui: &mut Ui) {
        let mut show = self.window_options().show_changelog_after_updates;
        if let Some(url) = self.updates.card(ui, &mut show) {
            self.open_website(url.into());
        }
        if show != self.window_options().show_changelog_after_updates {
            self.request_window_option(|options| options.show_changelog_after_updates = show);
        }
    }

    fn language_settings(&mut self, ui: &mut Ui) {
        card(ui, |ui| {
            heading(ui, tr("Language"));
            let current = Language::current();
            let mut selected = current;
            ComboBox::from_id_salt("settings-language")
                .selected_text(current.name())
                .width(ui.available_width().min(300.))
                .show_ui(ui, |ui| {
                    for &language in Language::ALL {
                        ui.selectable_value(&mut selected, language, language.name());
                    }
                });
            if selected != current {
                self.devices.language_request = Some(selected);
            }
        });
    }

    fn device_application_settings(&mut self, ui: &mut Ui) {
        self.device_control_settings(ui);
        self.general_connection_settings(ui);
    }

    #[cfg(windows)]
    fn external_integrations(&mut self, ui: &mut Ui) {
        card(ui, |ui| {
            heading(ui, "Wallpaper Engine");
            caption(
                ui,
                tr(
                    "Wallpaper Engine’s iCUE & Chroma SDK plugin needs vendor software. To avoid conflicts, turn off Manage device lighting here.",
                ),
            );
            if command(ui, tr("Open device lighting settings")).clicked() {
                self.go(Screen::LightingSettings);
            }
        });
    }

    fn device_control_settings(&mut self, left: &mut Ui) {
        card(left, |ui| {
            heading(ui, tr("Device controls"));
            ui.vertical(|ui| {
                if ui.add(Raised(Button::new(tr("Devices & Modules")).min_size(vec2(ui.available_width(), 28.)), false))
                    .on_hover_text(tr("For supported devices, open the device page and choose … > Import Razer profiles."))
                    .clicked()
                {
                    self.go(Screen::Devices);
                }
                if ui.add(Raised(Button::new(tr("Chroma Studio")).min_size(vec2(ui.available_width(), 28.)), false)).clicked() {
                    self.go(Screen::GamerRoom);
                }
                if self.can_reopen() && command(ui,tr("Reopen last closed tab")).clicked() {
                    self.tab_command(tabs::Command::Reopen);
                }
                if !self.desk.tabs.closed.is_empty() && ui.add(Raised(Button::new(tr("Restore closed tabs")).min_size(vec2(ui.available_width(), 28.)), false)).clicked() {
                    self.desk.tabs.restore_all();
                }
                if self.desk.tabs.custom_order() && command(ui,tr("Reset tab order")).clicked() {
                    self.desk.tabs.reset_order();
                }
            });
            if self.has_profile_target(Target::Mouse)
                && command(ui, tr("Show calibration guide")).clicked()
            {
                self.desk.banner_closed = false;
                self.go(Screen::Calibration);
            }
        });
    }

    fn lighting_management_settings(&mut self, left: &mut Ui) {
        let mut enabled = !self.hardware.lighting_disabled;
        let ready = self.scene_ready();
        compact_card(left, |ui| {
            ui.horizontal_wrapped(|ui| {
                heading(ui, tr("Device lighting"));
                caption(ui, tr("All devices"));
            });
            if ui
                .add_enabled(
                    ready,
                    Checkbox::new(&mut enabled, tr("Manage device lighting")),
                )
                .changed()
            {
                self.devices.lighting_request = Some((LightingPreference::Management, enabled));
            }
            caption(
                ui,
                tr(
                    "Turn this off to use another RGB app. UnSynapsed stops its live effects and restores verified native lighting when safe. Switching onboard profiles can still recall saved lighting.",
                ),
            );
            if let Some(preference) = self.devices.lighting_retry {
                ui.horizontal_wrapped(|ui| {
                    caption(ui, tr(preference.failure()));
                    if ui
                        .add_enabled(ready, Button::new(tr("Retry save")))
                        .clicked()
                    {
                        self.devices.lighting_request = Some((preference, false));
                    }
                });
            }
        });
    }

    fn chroma_lighting_settings(&mut self, left: &mut Ui) {
        let enabled = !self.hardware.lighting_disabled;
        let ready = self.pending.is_none() && !self.writes.in_progress();
        let mut guide = None;
        compact_card(left, |ui| {
            guide = setup_heading(ui, "Chroma", "game-lighting");
            let mut games = self.devices.game_lighting;
            if ui
                .add_enabled(
                    ready && enabled,
                    Checkbox::new(&mut games, tr("Allow Chroma game lighting")),
                )
                .changed()
            {
                self.devices.lighting_request = Some((LightingPreference::Games, games));
            }
            caption(
                ui,
                tr(
                    "Let compatible apps control supported lights through the local Chroma service. Keep UnSynapsed running, even in the tray.",
                ),
            );
            if let Some(preference) = self.devices.lighting_retry {
                ui.horizontal_wrapped(|ui| {
                    caption(ui, tr(preference.failure()));
                    if ui
                        .add_enabled(ready, Button::new(tr("Retry save")))
                        .clicked()
                    {
                        self.devices.lighting_request = Some((preference, false));
                    }
                });
            }
            #[cfg(windows)]
            ui.collapsing("Wallpaper Engine", |ui| {
                caption(ui, tr("Wallpaper Engine’s iCUE & Chroma SDK plugin needs vendor software. To avoid conflicts, turn off Manage device lighting here."));
            });
            if games
                && enabled
                && let Some(feed) = self.worker.chroma.get().cloned()
            {
                let clients = self.game_lights.applications(ui, &feed);
                self.game_reactive(ui, &feed, &clients);
            }
        });
        if let Some(url) = guide {
            self.open_website(url);
        }
        // Editing and exporting a draft stay available without permission
        // for the local service or any device lighting.
        self.game_lights.library_card(
            left,
            self.worker
                .chroma
                .get()
                .filter(|_| enabled && self.devices.game_lighting),
        );
    }

    fn lighting_integration_settings(&mut self, ui: &mut Ui) {
        self.meter_card(ui);
        self.chroma_lighting_settings(ui);
        self.bridge_card(ui);
        self.startup_lighting_page(ui);
        #[cfg(windows)]
        if crate::catalog::dynamic_lighting::supported() {
            compact_card(ui, |ui| self.lighting_owner_settings(ui));
        }
    }

    #[cfg(windows)]
    fn display_settings(&mut self, column: &mut Ui) {
        card(column, |ui| {
            heading(ui, tr("Display"));
            let display = &mut self.devices.presentation;
            let mut enabled = display.preferred;
            if ui
                .checkbox(&mut enabled, tr("Use Windows desktop composition"))
                .changed()
            {
                display.request = Some(enabled);
            }
            caption(
                ui,
                tr(
                    "Try this if G-SYNC slows down other windows. Exit from the tray and reopen UnSynapsed to apply changes.",
                ),
            );
            let renderer = if display.active {
                "DirectX 12"
            } else {
                "OpenGL"
            };
            caption(ui, trf!("Currently using {0}", renderer));
        });
    }

    fn navigation_settings(&mut self, right: &mut Ui) {
        self.language_settings(right);
        card(right, |ui| {
            heading(ui, tr("Keyboard navigation"));
            let mut enabled = self.key_navigation();
            if ui
                .checkbox(&mut enabled, tr("Use Tab and arrow keys to navigate"))
                .changed()
            {
                let mut next = self.desk.prefs.data.clone();
                next.key_navigation = enabled;
                self.store_preferences(next);
            }
            if enabled {
                caption(
                    ui,
                    tr(
                        "Use Enter or Space to choose. On a slider, press Left or Right to adjust. Hold Shift for larger steps.",
                    ),
                );
            }
            ui.separator();
            caption(
                ui,
                trf!(
                    "Assign {0}+1 through {1}+9 to your favorite pages.",
                    CMD,
                    CMD
                ),
            );
            if command(ui, tr("Edit app shortcuts")).clicked() {
                self.go(Screen::Shortcuts);
            }
        });
        card(right, |ui| {
            heading(ui, tr("Tutorials"));
            caption(
                ui,
                tr(
                    "Show the guides again the next time you open My Macros or Dynamic Sensitivity.",
                ),
            );
            if command(ui, tr("Reset tutorials")).clicked() {
                let mut next = self.desk.prefs.data.clone();
                for topic in [
                    guides::Topic::Macro,
                    guides::Topic::Dynamic,
                    guides::Topic::Pod,
                ] {
                    if !next.tutorials.iter().any(|s| s == topic.key()) {
                        next.tutorials.push(topic.key().into());
                    }
                }
                if self.store_preferences(next) {
                    self.desk.prefs.skipped.clear();
                    self.msg = "Tutorials reset.".into();
                }
            }
        });
    }

    fn local_storage_settings(&mut self, right: &mut Ui) {
        card(right, |ui| {
            heading(ui, tr("Local storage"));
            match crate::storage::directory() {
                Ok(path) => {
                    let folder = path.display().to_string();
                    caption(
                        ui,
                        tr(
                            "Back up this folder to keep your profiles, macros, lighting scenes and shortcuts.",
                        ),
                    );
                    ui.label(folder.as_str());
                    if command(ui, tr("Copy folder path")).clicked() {
                        ui.ctx().copy_text(folder);
                        self.msg = "Settings folder path copied.".into();
                    }
                }
                Err(e) => {
                    ui.label(notice(e.to_string()));
                }
            }
        });
    }

    fn profile_file_settings(&mut self, right: &mut Ui) {
        card(right, |ui| {
            heading(ui, tr("UnSynapsed profile migration"));
            caption(
                ui,
                tr(
                    "Import Synapse 4 profiles or review macros from Synapse and other installed apps.",
                ),
            );
            ui.horizontal_wrapped(|ui| {
                if command(ui, tr("Open setup")).clicked() {
                    self.welcome = Some(welcome::Welcome::new());
                }
                if command(ui, tr("Import or export macros")).clicked() {
                    self.go(Screen::Macro);
                    self.open_files();
                }
            });
        });
        self.migration_settings(right);
        self.backup_settings(right);
        self.local_storage_settings(right);
    }

    pub(in crate::ui) fn shortcuts(&mut self, ui: &mut Ui) {
        self.settings_columns(ui, Self::app_shortcuts_card, Self::other_shortcuts_cards);
    }

    fn app_shortcuts_card(&mut self, ui: &mut Ui) {
        let mut next = self.desk.prefs.data.clone();
        let mut destinations: Vec<_> = DESTINATIONS
            .iter()
            .map(|&(page, name)| (page as usize, tr(name)))
            .filter(|(id, _)| self.shortcut_page(*id).is_some())
            .collect();
        for model in self.profile_models() {
            if let Some(pid) = self.hardware.profile_connection(model) {
                destinations.push((product_shortcut(model), PRODUCTS[&pid].name));
            }
        }
        compact_card(ui, |ui| {
            heading(ui, tr("App shortcuts"));
            ui.checkbox(
                &mut next.shortcuts,
                tr("Enable keyboard navigation in UnSynapsed"),
            );
            caption(
                ui,
                tr(
                    "In the active window, navigation shortcuts pause while a control has focus, a menu or dialog is open, or you are recording.",
                ),
            );
            caption(
                ui,
                tr(
                    "Alt + Left and Alt + Right move through page history, including numbered devices.",
                ),
            );
            caption(
                ui,
                trf!(
                    "{0}+W closes the tab. {1}+Shift+T reopens the last available tab.",
                    CMD,
                    CMD
                ),
            );
            caption(
                ui,
                trf!(
                    "Use {0}+Page Up or {1}+Page Down to switch tabs. Add Shift to move the tab. Ctrl+Tab and Ctrl+Shift+Tab also switch tabs.",
                    CMD,
                    CMD
                ),
            );
            for (n, page) in next.pages.iter_mut().enumerate() {
                ui.horizontal(|ui| {
                    ui.add_sized(
                        [70., ui.spacing().interact_size.y],
                        Label::new(format!("{CMD} + {}", n + 1)),
                    );
                    ComboBox::from_id_salt(("navigation", n))
                        .width((ui.available_width() - 2. * ui.spacing().button_padding.x).max(1.))
                        .truncate()
                        .selected_text(destinations.iter().find(|(id, _)| id == page).map_or_else(
                            || unavailable_destination(*page),
                            |(_, name)| (*name).to_owned(),
                        ))
                        .show_ui(ui, |ui| {
                            for &(id, name) in &destinations {
                                ui.selectable_value(page, id, name);
                            }
                        });
                });
            }
            if ui
                .add(Raised(
                    Button::new(tr("Restore default shortcuts"))
                        .min_size(vec2(ui.available_width(), 28.)),
                    false,
                ))
                .clicked()
            {
                next.pages = Preferences::default().pages;
                next.shortcuts = true;
            }
        });
        self.store_preferences(next);
    }

    fn other_shortcuts_cards(&mut self, ui: &mut Ui) {
        self.global_shortcuts(ui);
        compact_card(ui, |ui| {
            heading(ui, tr("Device shortcuts"));
            caption(
                ui,
                tr(
                    "To use a shortcut outside UnSynapsed, assign a key combination to a button on a supported device.",
                ),
            );
            if ui
                .add(Raised(
                    Button::new(tr("Choose device")).min_size(vec2(ui.available_width(), 28.)),
                    false,
                ))
                .clicked()
            {
                self.go(Screen::Devices);
            }
        });
    }

    pub(in crate::ui) fn open_ambient_tab(&mut self) {
        self.desk.prefs.room_tab = RoomTab::Ambient;
    }

    pub(in crate::ui) fn open_wifi_tab(&mut self) {
        self.go(Screen::WifiLights);
    }

    pub(super) fn restore_room_tab(&mut self, tab: RoomTab) {
        self.desk.prefs.room_tab = tab;
    }

    pub(super) fn room_tab(&self) -> RoomTab {
        match self.page {
            Screen::LightingScenes | Screen::SyncLighting => RoomTab::Quick,
            _ => self.desk.prefs.room_tab,
        }
    }

    pub(in crate::ui) fn room_scroll_key(&self) -> u8 {
        self.room_tab() as u8
    }

    pub(in crate::ui) fn gamer_room(&mut self, ui: &mut Ui) {
        let width = (ui.available_width().min(1880.) - 32.).max(1.);
        let width = if self.room_tab() == RoomTab::Studio {
            width
        } else {
            width.min(1160.)
        };
        ui.vertical_centered(|ui| {
            ui.allocate_ui_with_layout(
                vec2(width, ui.available_height()),
                Layout::top_down(Align::Min),
                |ui| {
                    ui.set_width(width);
                    self.room_content(ui);
                },
            );
        });
    }

    fn room_content(&mut self, ui: &mut Ui) {
        ui.vertical_centered(|ui| {
            let tabs = [RoomTab::Studio, RoomTab::Quick, RoomTab::Ambient];
            let labels = [tr("Studio"), tr("Quick Effects"), tr("Ambient")];
            let mut selected = self.room_tab() as usize;
            let (bounds, _) =
                ui.allocate_exact_size(vec2(ui.available_width().min(960.), 38.), Sense::hover());
            // Clicking the selected Quick Effects pill also leaves a nested scene editor.
            if let Some(index) =
                segment_click(ui, bounds, "room-tabs", &labels, &mut selected, |_| true)
            {
                self.desk.prefs.room_tab = tabs[index];
                self.go(Screen::GamerRoom);
            }
        });
        if self.room_tab() == RoomTab::Studio {
            self.studio_editor(ui);
        } else {
            ScrollArea::vertical()
                .id_salt(("room-content", self.page, self.room_scroll_key()))
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    match self.page {
                        Screen::LightingScenes => self.lighting_scenes(ui),
                        Screen::SyncLighting => self.sync_lighting(ui),
                        _ => {
                            self.scene_stop_controls(ui);
                            self.panel_status(ui);
                            if self.room_tab() == RoomTab::Ambient {
                                self.room_ambient(ui);
                            } else {
                                self.room_quick_effect(ui);
                            }
                        }
                    }
                    crate::ui::focus::reveal(ui);
                });
        }
    }

    pub(in crate::ui) fn wifi_lights(&mut self, ui: &mut Ui) {
        self.reveal_card(ui, Screen::WifiLights);
        compact_card(ui, |ui| {
            heading(ui, tr("Wi-Fi lights"));
            ui.horizontal_wrapped(|ui| {
                if primary(ui, tr("Add WiFi Device"), true) {
                    self.wifi.open = true;
                }
                if command(ui, "Philips Hue").clicked() {
                    self.open_product(0x301);
                }
            });
            if self.wifi.lights.is_empty() {
                caption(ui, tr("No saved Wi-Fi light"));
            }
            for i in 0..self.wifi.lights.len() {
                let light = self.wifi.lights[i];
                ui.separator();
                ui.horizontal_wrapped(|ui| {
                    if let Some(p) = crate::catalog::PRODUCTS.get(&light.pid) {
                        let (bounds, _) = ui.allocate_exact_size(Vec2::splat(48.), Sense::hover());
                        if !self.photos.draw(ui, p.model, bounds) {
                            self.artwork
                                .device_symbol(ui, p.family, bounds.center(), 30.);
                        }
                    }
                    if command(ui, self.wifi.lights.title(light)).clicked() {
                        self.open_light(ui.ctx(), light);
                    }
                });
            }
        });
    }

    // Live playback has its own draft. Staging uses the scene editor's
    // draft, so expose that action from Lighting scenes, not from live playback.
    fn quick_heading(&mut self, ui: &mut Ui, view: Screen) {
        ui.horizontal_wrapped(|ui| {
            heading(
                ui,
                match view {
                    Screen::LightingScenes => tr("Lighting scenes"),
                    Screen::SyncLighting => tr("Sync lighting"),
                    _ => tr("Apply Effects"),
                },
            );
            if view != Screen::GamerRoom && command(ui, tr("Quick Effects")).clicked() {
                self.desk.prefs.room_tab = RoomTab::Quick;
                self.go(Screen::GamerRoom);
            }
            if view == Screen::LightingScenes {
                if command(ui, tr("Sync lighting")).clicked() {
                    self.go(Screen::SyncLighting);
                }
            } else if command(ui, tr("Lighting scenes")).clicked() {
                self.go(Screen::LightingScenes);
            }
        });
    }

    fn room_quick_effect(&mut self, ui: &mut Ui) {
        let available = self.room_effects(ui.ctx());
        compact_card(ui, |ui| {
            self.quick_heading(ui, Screen::GamerRoom);
            let state = &mut self.desk.prefs;
            ui.horizontal_wrapped(|ui| {
                for (name, source) in &state.data.scenes {
                    if ui
                        .selectable_label(*name == state.quick_name, name)
                        .clicked()
                    {
                        state.quick_name.clone_from(name);
                        state.quick_light = *source;
                    }
                }
            });
            let before = state.quick_light;
            room_effect_controls(ui, &mut state.quick_light, available);
            if before != state.quick_light {
                state.quick_name.clear();
            }
        });
        let chosen = self.desk.prefs.quick_light;
        let name = self.desk.prefs.quick_name.clone();
        self.scene_play_controls(
            ui,
            if name.is_empty() {
                tr("Quick Effects")
            } else {
                &name
            },
            &crate::studio::Program::Preset(chosen),
            None,
        );
    }

    pub(super) fn lighting_scenes(&mut self, ui: &mut Ui) {
        self.scene_stop_controls(ui);
        self.panel_status(ui);
        self.room_scene_editor(ui);
    }

    fn room_scene_editor(&mut self, ui: &mut Ui) {
        let mut update = None;
        let mut remove = None;
        compact_card(ui, |ui| {
            self.quick_heading(ui, Screen::LightingScenes);
            let state = &mut self.desk.prefs;
            caption(
                ui,
                tr("Design a lighting effect and save it locally to reuse across profiles."),
            );
            ui.horizontal_wrapped(|ui| {
                for (name, source) in &state.data.scenes {
                    if ui.selectable_label(*name == state.name, name).clicked() {
                        state.name.clone_from(name);
                        state.light = *source;
                        state.delete = false;
                    }
                }
            });
            let l = &mut state.light;
            room_effect_controls(ui, l, RoomEffects::OFFLINE);
            ui.separator();
            ui.horizontal_wrapped(|ui| {
                if ui
                    .add(
                        TextEdit::singleline(&mut state.name)
                            .char_limit(48)
                            .hint_text(tr("Scene name"))
                            .desired_width(210.),
                    )
                    .changed()
                {
                    state.delete = false;
                }
                let key = state.name.trim();
                let existing = state.data.scenes.get(key);
                if primary(
                    ui,
                    if existing.is_some() {
                        tr("Update scene")
                    } else {
                        tr("Save scene")
                    },
                    !key.is_empty()
                        && key.len() <= 256
                        && !key.chars().any(char::is_control)
                        && existing != Some(l)
                        && (existing.is_some() || !state.data.scene_name_taken(key)),
                ) {
                    update = Some((key.to_owned(), *l));
                } else if existing.is_some() {
                    if state.delete {
                        if command(ui, tr("Remove scene and its links")).clicked() {
                            remove = Some(key.to_owned());
                        }
                        if command(ui, tr("Cancel")).clicked() {
                            state.delete = false;
                        }
                    } else if command(ui, tr("Delete")).clicked() {
                        state.delete = true;
                    }
                }
            });
        });
        // An external settings change or storage error must not make the
        // editor appear to have removed/saved a scene that is still on disk.
        if update.is_some() || remove.is_some() {
            let mut next = self.desk.prefs.data.clone();
            if let Some(key) = remove.as_deref() {
                next.global.retain(|link| !link.uses_scene(key));
                next.scenes.remove(key);
                for game in next.games.values_mut() {
                    game.scenes.retain(|_, s| s.as_str() != key);
                }
            } else if let Some((key, light)) = update {
                next.scenes.insert(key, light);
            }
            if self.store_preferences(next) {
                if let Some(name) = remove {
                    self.retarget_stand_scene(&name, None);
                    self.desk.prefs.name.clear();
                }
                let state = &mut self.desk.prefs;
                state.delete = false;
                // Preserve the independent Quick Effects draft. Only clear
                // its saved-scene selection when that source no longer matches.
                if !state.quick_name.is_empty()
                    && state.data.scenes.get(&state.quick_name) != Some(&state.quick_light)
                {
                    state.quick_name.clear();
                }
            }
        }
        if self.hardware.lighting_disabled {
            caption(
                ui,
                tr(
                    "Scenes are saved locally. Enable Manage device lighting in Settings to play them on devices.",
                ),
            );
            return;
        }
        let chosen = self.desk.prefs.light;
        let name = self.desk.prefs.name.clone();
        self.scene_play_controls(
            ui,
            if name.is_empty() {
                tr("Quick effect")
            } else {
                &name
            },
            &crate::studio::Program::Preset(chosen),
            None,
        );
    }

    pub(super) fn sync_lighting(&mut self, ui: &mut Ui) {
        let show_mouse = self.has_profile_target(Target::Mouse);
        let show_dock = self.has_profile_target(Target::Dock);
        compact_card(ui, |ui| {
            self.quick_heading(ui, Screen::SyncLighting);
            if self.hardware.lighting_disabled {
                caption(
                    ui,
                    tr(
                        "Scenes are saved locally. Enable Manage device lighting in Settings to play them on devices.",
                    ),
                );
                return;
            }
            if !show_mouse && !show_dock {
                caption(ui, tr("No compatible lighting zones"));
                return;
            }
            caption(
                ui,
                tr(
                    "Staging a scene replaces lighting edits in the selected editor. Review and apply each device separately from its Lighting tab.",
                ),
            );
            ui.horizontal_wrapped(|ui| {
                let editor = &self.desk.prefs;
                if !editor.name.trim().is_empty() {
                    ui.label(&editor.name);
                }
                let light = editor.light;
                caption(
                    ui,
                    format!("{} · {}%", tr(FX[light.effect as usize]), light.level),
                );
            });
            ui.horizontal_wrapped(|ui| {
                if !self.desk.prefs.light.playback.is_default() {
                    caption(ui, tr("Custom playback settings are only available in Chroma Studio. Reset them before staging this scene."));
                    if small(ui, tr("Reset")).clicked() {
                        self.desk.prefs.light.playback = Default::default();
                    }
                    return;
                }
                for (label, mouse, dock) in [
                    (tr("Stage mouse"), true, false),
                    (tr("Stage dock"), false, true),
                    (tr("Stage both"), true, true),
                ] {
                    let fx = self.desk.prefs.light.effect;
                    if (mouse && (!show_mouse || !Light::available(fx, false)))
                        || (dock && (!show_dock || !Light::available(fx, true)))
                    {
                        continue;
                    }
                    if command(ui, label).clicked() {
                        let light = self.desk.prefs.light;
                        if mouse {
                            for &(id, _) in route(self.pid).model.zones {
                                self.p.lights.insert(id, light);
                            }
                        }
                        if dock {
                            self.desk.dock.lights.insert(DOCK_ZONE, light);
                        }
                        self.msg = "Lighting staged. Open Lighting to apply it.".into();
                    }
                }
            });
            let zones = if show_mouse {
                route(self.pid).model.zones
            } else {
                &[]
            };
            for (id, name) in zones
                .iter()
                .copied()
                .chain(show_dock.then_some((DOCK_ZONE, tr("Dock"))))
            {
                let p = if id == DOCK_ZONE {
                    &self.desk.dock
                } else {
                    &self.p
                };
                let current = p.lights.get(&id).copied();
                ui.horizontal_wrapped(|ui| {
                    ui.label(tr(name));
                    if let Some(l) = current {
                        let text = format!("{} · {}%", tr(FX[l.effect as usize]), l.level);
                        if matches!(l.effect, 1 | 2 | 5 | 6 | 9 | 10) {
                            ui.colored_label(Color32::from_rgb(l.rgb[0], l.rgb[1], l.rgb[2]), "■");
                        }
                        caption(ui, text);
                        if small(ui, tr("Use as scene")).clicked() {
                            self.desk.prefs.light = l;
                            self.desk.prefs.name.clear();
                            self.desk.prefs.delete = false;
                            self.go(Screen::LightingScenes);
                        }
                    } else {
                        caption(ui, tr("No effect loaded"));
                    }
                });
            }
            ui.horizontal_wrapped(|ui| {
                if show_mouse && command(ui, tr("Mouse lighting")).clicked() {
                    self.go(Screen::Lighting);
                }
                if show_dock && command(ui, tr("Dock lighting")).clicked() {
                    self.go(Screen::DockLighting);
                }
            });
        });
    }

    pub(super) fn startup_lighting_page(&mut self, ui: &mut Ui) {
        self.reveal_card(ui, Screen::StartupLighting);
        // Settings already has per-connection stop controls in its Devices card.
        self.panel_status(ui);
        if self
            .desk
            .prefs
            .startup_name
            .as_ref()
            .is_none_or(|name| !self.timelines().contains_key(name))
        {
            self.desk.prefs.startup_name = self.timelines().keys().next().cloned();
        }
        compact_card(ui, |ui| {
            heading(ui, tr("Startup lighting"));
            let Some(current) = self.desk.prefs.startup_name.as_deref() else {
                caption(ui, tr("Save an effect in Studio first."));
                return;
            };
            let mut next = None;
            ComboBox::from_id_salt("startup-timeline")
                .width(ui.available_width().min(420.))
                .truncate()
                .selected_text(current)
                .show_ui(ui, |ui| {
                    ui.set_max_width(420.);
                    for name in self.timelines().keys() {
                        if ui.selectable_label(current == name, name).clicked() {
                            next = Some(name.clone());
                        }
                    }
                });
            if next.is_some() {
                self.desk.prefs.startup_name = next;
            }
            let Some(name) = self.desk.prefs.startup_name.clone() else {
                return;
            };
            let Some(timeline) = self.timelines().get(&name).cloned() else {
                return;
            };
            let program = crate::ui::studio::saved_playback(&timeline);
            self.startup_lighting_controls(ui, Some(&name), &program);
        });
    }
}

// A single local editor for both preset drafts. Only explicit playback or
// saving a named scene changes anything outside these UI fields.
fn room_effect_controls(ui: &mut Ui, l: &mut Light, caps: RoomEffects) {
    let available = caps.available;
    ui.horizontal_wrapped(|ui| {
        for (i, name) in FX.iter().enumerate() {
            if i == 10 && !crate::meter::AVAILABLE {
                continue;
            }
            let response = ui
                .add_enabled(
                    available[i],
                    Button::selectable(l.effect == i as u8, tr(name)),
                )
                .on_disabled_hover_text(tr("No compatible lighting zones"));
            if response.clicked() && available[i] && l.effect != i as u8 {
                l.playback = Default::default();
                l.effect = i as u8;
                l.random = false;
            }
        }
    });
    ui.add_space(8.);
    if matches!(l.effect, 1 | 2 | 5 | 6 | 9 | 10) {
        ui.horizontal_wrapped(|ui| {
            ui.label(tr("Color"));
            ui.color_edit_button_srgb(&mut l.rgb);
            if matches!(l.effect, 6 | 9 | 10) {
                ui.label(tr("Second color"));
                ui.color_edit_button_srgb(&mut l.alt);
            }
        });
    }
    if l.effect != 0 {
        ui.add(numeric_slider(&mut l.level, 0..=100, |field| {
            field.suffix("%").text(tr("Brightness"))
        }));
    }
    if matches!(l.effect, 4 | 5) {
        ui.add(numeric_slider(&mut l.speed, 1..=3, |field| {
            field.text(tr("Speed"))
        }));
    }
    if l.effect == 4 {
        ui.checkbox(&mut l.reverse, tr("Reverse direction"));
    }
    if crate::studio::Playback::available(l.effect)
        && (l.effect != 3 || caps.adjustable_spectrum || !l.playback.is_default())
    {
        studio_playback_controls(ui, l);
    }
}

fn studio_playback_controls(ui: &mut Ui, light: &mut Light) {
    let playback = &mut light.playback;
    if light.effect == 10 {
        caption(ui, tr("Choose a playback output in Settings > Lighting."));
        let mut gain = playback.audio_gain();
        if ui
            .add(numeric_slider(
                &mut gain,
                1..=crate::studio::MAX_AUDIO_GAIN,
                |field| field.suffix("%").text(tr("Sensitivity")),
            ))
            .changed()
        {
            playback.set_audio_gain(gain);
        }
    } else {
        ui.horizontal_wrapped(|ui| {
            ui.label(tr("Speed"));
            for (speed, label) in [(0, "Default"), (3, "Slow"), (2, "Medium"), (1, "Fast")] {
                ui.selectable_value(&mut playback.speed, speed, tr(label));
            }
        });
    }
    ui.horizontal_wrapped(|ui| {
        ui.label(tr("Frame rate"));
        for fps in crate::studio::Playback::RATES {
            let label = if fps == 0 {
                tr("Auto").to_string()
            } else {
                fps.to_string()
            };
            let button = ui.selectable_value(&mut playback.fps, fps, label);
            if fps != 0 {
                button.on_hover_text(trf!("Up to {0} fps", fps));
            }
        }
    });
    if !playback.is_default()
        && card_action_row(
            ui,
            Some(tr("Live effect · app must stay open")),
            &[tr("Reset")],
        )
        .is_some()
    {
        *playback = Default::default();
    }
}

#[cfg(windows)]
const WINDOWS_SETTINGS_ONLY: &str = "UnSynapsed cannot verify who controls these lights. If Windows lists this device, use its Dynamic Lighting settings.";

#[cfg(windows)]
impl App {
    pub(in crate::ui) fn windows_settings_only(&self, pid: u16) -> bool {
        crate::catalog::dynamic_lighting::settings_only(pid).is_some()
            && self.hardware.connected.contains(&pid)
            && !self.hardware.radios.contains_key(&pid)
            && (unsynapsed_engine::TEST_SUPPORT || crate::catalog::dynamic_lighting::supported())
    }

    fn lighting_owner_settings(&mut self, ui: &mut Ui) {
        use crate::catalog::dynamic_lighting::{self, SettingsConnection};
        let mut devices: BTreeMap<_, _> = self
            .hardware
            .owners
            .iter()
            .filter(|&(&pid, _)| dynamic_lighting::settings_only(pid).is_none())
            .map(|(&pid, &owner)| (pid, Some(owner)))
            .collect();
        for &pid in &self.hardware.connected {
            if self.windows_settings_only(pid) {
                devices.insert(pid, None);
            }
        }
        let can_choose = devices.values().any(Option::is_some);
        ui.label(tr("Windows Dynamic Lighting"));
        if devices.is_empty() {
            caption(
                ui,
                tr(
                    "Windows can control compatible USB lights. Connect a device with Dynamic Lighting support to switch controllers here.",
                ),
            );
        } else if self.hardware.lighting_disabled && can_choose {
            caption(
                ui,
                tr(
                    "This operation includes lighting. Enable Manage device lighting in Settings → Lighting first.",
                ),
            );
        } else if can_choose {
            caption(
                ui,
                tr(
                    "Choosing Windows stops this device’s live scene and dimming rules. Turn on Dynamic Lighting in Windows Settings to use it.",
                ),
            );
        }
        for (pid, mode) in devices {
            let Some(product) = crate::catalog::PRODUCTS.get(&pid) else {
                continue;
            };
            ui.push_id(
                (
                    pid,
                    self.hardware.arrival(pid),
                    mode == Some(dynamic_lighting::Owner::Windows),
                ),
                |ui| {
                    ui.add_space(9.);
                    let connection = if product.variant == "Receiver"
                        || product.mouse_receiver()
                        || dynamic_lighting::settings_only(pid)
                            == Some(SettingsConnection::Receiver)
                    {
                        tr("Receiver")
                    } else {
                        "USB"
                    };
                    ui.horizontal(|ui| {
                        let (bounds, _) = ui.allocate_exact_size(Vec2::splat(36.), Sense::hover());
                        if !self.photos.draw(ui, product.model, bounds) {
                            self.artwork
                                .device_symbol(ui, product.family, bounds.center(), 26.);
                        }
                        ui.add(
                            Label::new(format!("{} · {connection} · 1532:{pid:04X}", product.name))
                                .wrap(),
                        );
                    });
                    if let Some(mode) = mode {
                        self.lighting_owner_control(ui, pid, mode);
                    } else {
                        caption(ui, tr(WINDOWS_SETTINGS_ONLY));
                    }
                },
            );
        }
        self.lighting_owner_links(ui);
    }

    fn lighting_owner_control(
        &mut self,
        ui: &mut Ui,
        pid: u16,
        mode: crate::catalog::dynamic_lighting::Owner,
    ) {
        use crate::catalog::dynamic_lighting::Owner;
        if mode == Owner::Unverified {
            caption(
                ui,
                tr("Could not verify the lighting controller. Refresh the device."),
            );
            return;
        }
        if !self.hardware.connected.contains(&pid)
            || self.hardware.radios.contains_key(&pid)
            || self
                .hardware
                .arrival(pid)
                .is_none_or(|unit| unit.bluetooth || unit.pid != pid)
        {
            caption(ui, tr("Reconnect one compatible USB device, then refresh."));
            return;
        }
        let selected = usize::from(mode == Owner::Windows);
        let mut next = selected;
        let (rect, _) =
            ui.allocate_exact_size(vec2(ui.available_width().min(337.), 36.), Sense::hover());
        let ready = !self.hardware.lighting_paused(pid)
            && self.pending.is_none()
            && !self.writes.in_progress();
        selectable_segments(
            ui,
            rect,
            "lighting-owner",
            &["UnSynapsed", tr("Dynamic Lighting")],
            &mut next,
            |_| ready,
        );
        if ready && selected != next {
            self.send(Job::LightingOwner(pid, mode));
        }
    }

    pub(in crate::ui) fn device_lighting_owner(
        &mut self,
        ui: &mut Ui,
        pid: u16,
        inset: i8,
    ) -> bool {
        use crate::catalog::dynamic_lighting::Owner;
        if self.windows_settings_only(pid) {
            ui.add_space(18.);
            card_frame(ui, inset, |ui| {
                heading(ui, tr("Windows Dynamic Lighting"));
                caption(ui, tr(WINDOWS_SETTINGS_ONLY));
                self.lighting_owner_links(ui);
            });
            return false;
        }
        let Some(&mode) = self.hardware.owners.get(&pid) else {
            return false;
        };
        ui.add_space(CARD_GAP);
        card_frame(ui, inset, |ui| {
            heading(ui, tr("Windows Dynamic Lighting"));
            if mode == Owner::App {
                caption(
                    ui,
                    tr(
                        "Choosing Windows stops this device’s live scene and dimming rules. Turn on Dynamic Lighting in Windows Settings to use it.",
                    ),
                );
            } else if mode == Owner::Windows {
                caption(
                    ui,
                    tr(
                        "Windows is selected for this device. Choose UnSynapsed under Device lighting to edit its effects here.",
                    ),
                );
            }
            self.lighting_owner_control(ui, pid, mode);
            self.lighting_owner_links(ui);
        });
        mode != Owner::App
    }

    fn lighting_owner_links(&mut self, ui: &mut Ui) {
        ui.add_space(8.);
        ui.horizontal_wrapped(|ui| {
            if ui.link(tr("Windows Dynamic Lighting settings")).clicked()
                && let Err(err) = crate::launcher::lighting_settings()
            {
                self.msg = err.to_string();
            }
            if ui
                .add_enabled(self.pending.is_none(), Button::new(tr("Refresh")))
                .clicked()
            {
                self.send(Job::Discover);
            }
        });
    }
}

impl Desktop {
    pub(in crate::ui) fn hidden_discoveries(&self) -> &crate::games::installed::HiddenGames {
        &self.prefs.data.hidden_discoveries
    }
    pub(in crate::ui) fn game_links(&self) -> &crate::games::Games {
        &self.prefs.data.games
    }
    pub(in crate::ui) fn room_timelines(&self) -> &BTreeMap<String, crate::studio::Timeline> {
        &self.prefs.data.timelines
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn forgetting_one_light_clears_only_its_saved_rules_across_restart() {
        use crate::wifi::room::{Options, testing::fixture};
        let dir = tempfile::tempdir().unwrap();
        let first = fixture(0x30d, 5).0.light;
        let other = fixture(0x30d, 6).0.light;
        let rules = Options {
            display: true,
            shutdown: true,
            idle: true,
            minutes: 3,
            ..Default::default()
        };
        let mut app = App::workspace(&Context::default());
        app.test_desktop(&dir);
        let mut stale = App::workspace(&Context::default());
        stale.test_desktop(&dir);
        for light in [first, other] {
            assert!(app.save_room_options(light, rules));
        }
        assert!(stale.discard_room_options(first).is_err());
        app.discard_room_options(first).unwrap();
        assert_eq!(app.room_options(first), Options::default());
        let mut reopened = App::workspace(&Context::default());
        reopened.test_desktop(&dir);
        assert_eq!(reopened.room_options(first), Options::default());
        assert_eq!(reopened.room_options(other), rules);
    }

    #[test]
    fn device_lighting_preferences_survive_restart_without_changing_global_ownership() {
        let mut prefs = Preferences::decode(Some(b"{}")).unwrap();
        assert!(prefs.lighting_excluded.is_empty());
        for key in [
            "00c4",
            "zzzz-00000000000000000000000000000000",
            "bt-00c4-01",
        ] {
            let data = serde_json::json!({"lighting_excluded":[key]});
            assert!(Preferences::decode(Some(&serde_json::to_vec(&data).unwrap())).is_err());
        }
        let first = crate::catalog::units::Unit::new(0x28d, b"first", 1);
        let second = crate::catalog::units::Unit::new(0x28d, b"second", 1);
        prefs.lighting_excluded.insert(first.folder());
        let data = serde_json::to_vec(&prefs).unwrap();
        let restored = Preferences::decode(Some(&data)).unwrap();
        assert!(restored.manage_lighting);
        assert!(
            restored
                .lighting_excluded
                .contains(&first.persistent().folder())
        );
        assert!(!restored.lighting_excluded.contains(&second.folder()));
    }

    #[test]
    fn lighting_settings_dashboard_is_read_only_and_groups_transports() {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        app.hardware.connected = vec![WIRED, DONGLE, DOCK, 0x00a4, 0x0f1f];
        for disabled in [false, true] {
            app.hardware.lighting_disabled = disabled;
            for width in [390., 1200.] {
                let input = RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 640.))),
                    ..Default::default()
                };
                let frame = offscreen_frame(&ctx, input, |ui| {
                    app.lighting_device_settings(ui);
                });
                let labels: Vec<_> = frame
                    .shapes
                    .iter()
                    .filter_map(|shape| match &shape.shape {
                        Shape::Text(text) => Some(text.galley.text()),
                        _ => None,
                    })
                    .collect();
                assert!(labels.contains(&tr(
                    "Devices sharing a receiver use the same lighting preference."
                )));
                for pid in [WIRED, DOCK, 0x00a4, 0x0f1f] {
                    assert_eq!(
                        labels
                            .iter()
                            .filter(|&&label| label == PRODUCTS[&pid].name)
                            .count(),
                        1,
                        "{}",
                        PRODUCTS[&pid].name
                    );
                }
                assert_eq!(app.hardware.lighting_disabled, disabled);
                assert!(app.devices.lighting_request.is_none());
                assert!(app.devices.device_lighting_request.is_none());
                assert!(app.pending.is_none());
            }
        }
        assert_eq!(Screen::LightingSettings.group(), Workspace::Settings);
        assert_eq!(shortcut_screen(19), Some(Screen::LightingSettings));
    }

    #[test]
    fn settings_v2_language_and_integrations_are_read_only_on_render() {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        let saved_api = app.api_config().clone();
        for width in [390., 1200.] {
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 720.))),
                ..Default::default()
            };
            let frame = offscreen_frame(&ctx, input, |ui| {
                app.language_settings(ui);
                app.integration_preferences(ui);
            });
            for expected in [
                crate::i18n::uppercase(tr("Language")),
                crate::i18n::uppercase(tr("Local API")),
            ] {
                assert!(frame.shapes.iter().any(|shape| matches!(&shape.shape,
                    Shape::Text(text) if text.galley.text() == expected.as_str())));
            }
            assert!(app.devices.language_request.is_none());
            assert!(app.api_config() == &saved_api);
            assert!(app.pending.is_none());
        }
        assert_eq!(Screen::Integrations.group(), Workspace::Settings);
        assert_eq!(shortcut_screen(20), Some(Screen::Integrations));
        assert_eq!(shortcut_screen(29), Some(Screen::AboutSettings));
        assert_eq!(Screen::AboutSettings.group(), Workspace::Settings);
    }

    #[test]
    fn api_tokens_are_scoped_to_explicit_settings_and_failures_stop_access() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let path = temp.path().join("desktop.json");
        let mut app = App::workspace(&Context::default());
        app.test_desktop(&temp);
        let environment = crate::local_api::Config {
            enabled: true,
            port: 8765,
            token: "external_only".repeat(3),
        };
        app.save_api_config(environment.clone(), false);
        let saved = app.api_config().clone();
        assert!(saved.enabled && saved.valid_token());
        assert_ne!(saved.token, environment.token);
        assert!(!fs::read_to_string(&path)?.contains(&environment.token));
        app.save_api_config(saved.clone(), true);
        let mut second = app.api_config().clone();
        assert_ne!(saved.token, second.token);
        second.enabled = false;
        app.save_api_config(second.clone(), false);
        assert!(app.start_desktop());
        assert!(!app.api_config().enabled && app.api_config().token.is_empty());
        assert!(!fs::read_to_string(&path)?.contains(&second.token));
        app.save_api_config(saved.clone(), true);
        assert!(app.api_config().enabled);
        fs::write(&path, b"{")?;
        app.save_api_config(second, false);
        assert!(!app.api_config().enabled);
        assert!(!app.start_desktop());
        assert!(!app.api_config().enabled);
        assert_eq!(fs::read(&path)?, b"{");
        Ok(())
    }

    #[test]
    fn suspended_api_requires_explicit_retry_and_preserves_saved_settings() -> Result<()> {
        let ctx = Context::default();
        configure(&ctx);
        let temp = tempfile::tempdir()?;
        let path = temp.path().join("desktop.json");
        let mut app = App::workspace(&ctx);
        app.test_desktop(&temp);
        app.save_api_config(
            crate::local_api::Config {
                enabled: true,
                port: 9123,
                ..Default::default()
            },
            false,
        );
        let original = fs::read(&path)?;
        let saved = app.api_config().clone();
        let mut next = saved.clone();
        next.port = 9124;
        let concurrent = br#"{"hide_notices":true}"#;
        fs::write(&path, concurrent)?;
        app.devices.api.configure(saved.clone());
        assert!(app.devices.api.status(false).is_some());
        app.save_api_config(next.clone(), false);
        assert!(!app.api_config().enabled && app.configured_api() == &saved);

        // Rendering the failure must not silently overwrite the other writer,
        // show a misleading Disabled status or reveal either token.
        assert_eq!(app.devices.api.status(false), None);
        app.devices.api.configure(Default::default());
        let frame = offscreen_frame(&ctx, RawInput::default(), |ui| app.local_api_settings(ui));
        let labels: Vec<_> = frame
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                Shape::Text(text) => Some(text.galley.text()),
                _ => None,
            })
            .collect();
        assert!(labels.contains(&tr("Retry saving and enable Local API")));
        assert!(labels.contains(&tr("Save with Local API disabled")));
        assert!(!labels.contains(&tr("Disabled")));
        assert!(labels.iter().all(|label| !label.contains(&saved.token)));
        app.retry_api_config(true);
        assert!(!app.api_config().enabled);
        assert_eq!(fs::read(&path)?, concurrent);

        fs::write(&path, original)?;
        app.retry_api_config(true);
        assert!(app.api_config() == &next);
        let enabled = fs::read(&path)?;
        fs::write(&path, concurrent)?;
        next.enabled = false;
        app.save_api_config(next, false);
        assert!(!app.api_config().enabled && app.configured_api().enabled);
        fs::write(&path, &enabled)?;
        app.retry_api_config(false);
        assert!(app.start_desktop());
        assert!(!app.api_config().enabled && app.api_config().token.is_empty());
        assert_eq!(app.api_config().port, 9124);
        assert!(!fs::read_to_string(&path)?.contains(&saved.token));

        // An unchanged in-memory disabled preference cannot acknowledge an
        // external edit that actually enables the API on the next startup.
        fs::write(&path, &enabled)?;
        app.save_api_config(saved, false);
        app.retry_api_config(false);
        assert!(app.desk.prefs.api_suspended.is_some());
        assert_eq!(fs::read(&path)?, enabled);
        assert!(!app.api_config().enabled);

        // Suspension is session-local. The next instance follows the last
        // successfully saved configuration, as the retry warning explains.
        let mut restarted = App::workspace(&ctx);
        restarted.test_desktop(&temp);
        assert!(restarted.api_config().enabled);
        assert_eq!(restarted.api_config().port, 9124);
        assert_eq!(fs::read(&path)?, enabled);
        Ok(())
    }

    #[test]
    fn opening_api_settings_preserves_an_invalid_configuration_and_never_shows_secrets() {
        let ctx = Context::default();
        configure(&ctx);
        let mut app = App::workspace(&ctx);
        let temp = tempfile::tempdir().unwrap();
        app.test_desktop(&temp);
        let config = crate::local_api::Config {
            enabled: true,
            port: 0,
            token: "synthetic_only".repeat(3),
        };
        app.desk.prefs.data.local_api = Some(config.clone());
        app.devices.api.configure(config.clone());
        for &language in Language::ALL {
            language.activate();
            configure_fonts(&ctx);
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(398., 560.))),
                ..Default::default()
            };
            let frame = offscreen_frame(&ctx, input, |ui| app.local_api_settings(ui));
            let mut labels = Vec::new();
            for shape in &frame.shapes {
                if let Shape::Text(text) = &shape.shape {
                    let label = text.galley.text();
                    assert!(!label.contains(&config.token));
                    assert!(
                        shape
                            .clip_rect
                            .expand(1.)
                            .contains_rect(text.visual_bounding_rect()),
                        "{language:?} {label}"
                    );
                    labels.push(label);
                }
            }
            assert!(labels.contains(&tr("Enable Local API")));
            assert!(labels.contains(&tr("Copy API token")));
            assert!(labels.contains(&tr("Regenerate API token")));
            assert!(app.api_config() == &config);
        }
        Language::English.activate();
    }

    #[cfg(windows)]
    #[test]
    fn dynamic_lighting_settings_only_rows_link_to_windows_without_a_switch() {
        let ctx = Context::default();
        configure(&ctx);
        let mut app = App::workspace(&ctx);
        let previous = Language::current();
        for &language in Language::ALL {
            language.activate();
            configure_fonts(&ctx);
            for (pid, receiver) in [
                (0x056b, false),
                (0x056c, true),
                (0x0574, true),
                (0x0587, false),
                (0x0588, true),
            ] {
                app.hardware.connected = vec![pid, 0x0589];
                assert!(app.windows_settings_only(pid));
                assert!(!app.windows_settings_only(0x0589));
                for product in [false, true] {
                    let input = RawInput {
                        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(360., 600.))),
                        ..Default::default()
                    };
                    let frame = offscreen_frame(&ctx, input, |ui| {
                        if product {
                            assert!(!app.device_lighting_owner(ui, pid, 12));
                        } else {
                            app.lighting_owner_settings(ui);
                        }
                    });
                    let mut labels = Vec::new();
                    for shape in &frame.shapes {
                        if let Shape::Text(t) = &shape.shape {
                            assert!(
                                shape
                                    .clip_rect
                                    .expand(1.)
                                    .contains_rect(t.visual_bounding_rect()),
                                "{language:?} {}",
                                t.galley.text()
                            );
                            labels.push(t.galley.text());
                        }
                    }
                    assert!(labels.contains(&tr(WINDOWS_SETTINGS_ONLY)));
                    assert!(labels.contains(&tr("Windows Dynamic Lighting settings")));
                    assert!(!labels.contains(&tr("Dynamic Lighting")));
                    assert!(!labels.contains(&"UnSynapsed"));
                    if !product {
                        let name = crate::catalog::PRODUCTS[&pid].name;
                        let connection = if receiver { tr("Receiver") } else { "USB" };
                        assert!(
                            labels.contains(
                                &format!("{name} · {connection} · 1532:{pid:04X}").as_str()
                            )
                        );
                        assert!(labels.iter().all(|text| !text.contains("1532:0589")));
                    }
                }
                assert!(app.pending.is_none());
            }
        }
        previous.activate();
        app.hardware.radios.insert(0x0588, DOCK);
        assert!(!app.windows_settings_only(0x0588));
    }

    #[cfg(windows)]
    #[test]
    fn dynamic_lighting_shows_each_direct_connection_and_never_offers_a_blind_switch() {
        use crate::catalog::{dynamic_lighting::Owner, units::Unit};
        let ctx = Context::default();
        configure(&ctx);
        let mut app = App::workspace(&ctx);
        let (cable, receiver, legacy) = (0x025a, 0x025c, 0x011a);
        app.hardware.connected = vec![cable, receiver, legacy];
        app.hardware.owners = [(cable, Owner::App), (receiver, Owner::Windows)].into();
        for pid in [cable, receiver] {
            app.hardware.arrivals.insert(pid, Unit::new(pid, b"usb", 1));
        }
        assert!(app.hardware.allows_lighting(cable));
        assert!(app.hardware.allows_lighting(legacy));
        assert!(!app.hardware.allows_lighting(receiver));
        let paused = "Paused";
        assert!(app.hardware.lighting_save_warning(cable, paused).is_none());
        assert!(
            app.hardware
                .lighting_save_warning(receiver, paused)
                .unwrap()
                .contains("Windows")
        );
        for &language in Language::ALL {
            language.activate();
            configure_fonts(&ctx);
            for scale in [1., 1.5] {
                let mut input = RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(390., 640.))),
                    ..Default::default()
                };
                input
                    .viewports
                    .get_mut(&ViewportId::ROOT)
                    .unwrap()
                    .native_pixels_per_point = Some(scale);
                let frame = offscreen_frame(&ctx, input, |ui| {
                    card(ui, |ui| app.lighting_owner_settings(ui));
                });
                let mut labels = vec![];
                for shape in &frame.shapes {
                    if let Shape::Text(t) = &shape.shape {
                        assert!(
                            shape
                                .clip_rect
                                .expand(1.)
                                .contains_rect(t.visual_bounding_rect()),
                            "{language:?} {}",
                            t.galley.text()
                        );
                        labels.push(t.galley.text());
                    }
                }
                assert!(labels.contains(&tr("Windows Dynamic Lighting")));
                assert!(labels.contains(&tr("Windows Dynamic Lighting settings")));
                assert!(labels.iter().any(|label| label.ends_with("1532:025A")));
                assert!(labels.iter().any(|label| label.ends_with("1532:025C") && label.contains(tr("Receiver"))));
                assert!(!labels.iter().any(|label| label.ends_with("1532:011A")));
            }
        }
        Language::English.activate();
        configure_fonts(&ctx);
        app.hardware.owners.insert(cable, Owner::Unverified);
        assert!(!app.hardware.allows_lighting(cable));
        let reason = app.hardware.lighting_save_warning(cable, paused).unwrap();
        assert!(reason.contains("Refresh"));
        let out = offscreen_frame(&ctx, RawInput::default(), |ui| {
            assert!(app.device_lighting_owner(ui, cable, 0));
        });
        assert!(
            out.shapes
                .iter()
                .any(|s| matches!(&s.shape, Shape::Text(t) if t.galley.text()==reason))
        );
        assert!(
            !out.shapes
                .iter()
                .any(|s| matches!(&s.shape, Shape::Text(t) if t.galley.text()=="Dynamic Lighting"))
        );
        app.hardware.lighting_disabled = true;
        assert_eq!(
            app.hardware.lighting_save_warning(legacy, paused),
            Some(paused)
        );
        assert!(app.pending.is_none());
    }

    #[cfg(windows)]
    #[test]
    fn desktop_composition_card_fits_the_narrow_column_in_every_language() {
        let ctx = Context::default();
        configure(&ctx);
        let mut app = App::workspace(&ctx);
        app.devices.presentation.preferred = true;
        for &language in Language::ALL {
            language.activate();
            configure_fonts(&ctx);
            for (scale, active) in [(1., false), (1.5, true), (2., false)] {
                let mut input = RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(420., 480.))),
                    ..Default::default()
                };
                input
                    .viewports
                    .get_mut(&ViewportId::ROOT)
                    .unwrap()
                    .native_pixels_per_point = Some(scale);
                app.devices.presentation.active = active;
                let out = offscreen_frame(&ctx, input, |ui| app.display_settings(ui));
                let mut labels = Vec::new();
                for clipped in &out.shapes {
                    if let Shape::Text(text) = &clipped.shape {
                        let label = text.galley.text();
                        assert!(!text.galley.elided, "{language:?} {scale}: {label}");
                        assert!(
                            clipped
                                .clip_rect
                                .expand(1.)
                                .contains_rect(text.visual_bounding_rect()),
                            "{language:?} {scale}: {label}"
                        );
                        labels.push(label);
                    }
                }
                assert!(labels.contains(&tr("Use Windows desktop composition")));
                let renderer = if active { "DirectX 12" } else { "OpenGL" };
                assert!(labels.iter().any(|label| label.contains(renderer)));
                assert!(labels.iter().any(|label| label.contains("G-SYNC")));
            }
        }
        Language::English.activate();
    }

    #[cfg(windows)]
    #[test]
    fn desktop_composition_is_opt_in_and_opengl_recovery_preserves_it() -> Result<()> {
        use eframe::Renderer;
        let dir = tempfile::tempdir()?;
        let file = dir.path().join("desktop.json");
        let state = State {
            test_file: Some(file.clone()),
            ..Default::default()
        };
        let renderer = |force| DesktopStartup::load(&state).renderer(force);
        assert_eq!(renderer(false), Renderer::Glow);
        fs::write(&file, br#"{"start_in_tray":true,"future_flag":42}"#)?;
        assert_eq!(renderer(false), Renderer::Glow);
        let old = Preferences::read(&file)?;
        let next = Preferences {
            desktop_composition: true,
            ..old.clone()
        };
        next.save(&file, &old)?;
        assert_eq!(renderer(false), Renderer::Wgpu);
        assert_eq!(renderer(true), Renderer::Glow);
        assert!(Preferences::read(&file)? == next);
        old.save(&file, &next)?;
        assert_eq!(renderer(false), Renderer::Glow);
        assert!(Preferences::read(&file)? == old);
        let invalid = br#"{"schema_version":2,"desktop_composition":true}"#;
        fs::write(&file, invalid)?;
        assert_eq!(renderer(false), Renderer::Glow);
        assert_eq!(fs::read(&file)?, invalid);
        Ok(())
    }

    #[test]
    fn automatic_playback_round_trips_separately_from_the_library() -> Result<()> {
        let mut prefs = Preferences::default();
        let p = &PRODUCTS[&0x22b];
        let mut library = crate::model::Library::default();
        let set = library.products.entry(p.model).or_default();
        set.entries.get_mut("Default").unwrap()[0].insert("KEY_1".into(), Default::default());
        let plan = prefs.local_playback.entry(p.pid).or_default();
        plan.record(p, &library, false, &["KEY_1"])?;
        plan.paused = true;
        let json = serde_json::to_vec(&prefs)?;
        let read = Preferences::decode(Some(&json))?;
        assert_eq!(read.local_playback, prefs.local_playback);
        assert!(read.local_playback[&p.pid].requested(&library.products[&p.model]));
        assert!(read.local_playback[&p.pid].paused);
        assert!(Preferences::decode(Some(b"{}"))?.local_playback.is_empty());
        Ok(())
    }

    #[test]
    fn automatic_links_restore_only_reviewed_actions_after_restart() -> Result<()> {
        use crate::{
            bindings::{ActionKind, Binding, Sequence, Step},
            game_input::Config,
            games::{Game, LocalKeys},
            product::{Assignment, Profiles},
        };
        let temp = tempfile::tempdir()?;
        let file = temp.path().join("desktop.json");
        let program = temp.path().join("demo.exe");
        fs::write(&program, [])?;
        let p = &PRODUCTS[&0x203];
        let mut set = Profiles::default();
        set.entries.get_mut(&set.selected).unwrap()[0].insert(
            "KEY_A".into(),
            Assignment {
                binding: Binding {
                    value: 1,
                    ..Binding::new(ActionKind::MacroRepeat)
                },
                name: Some("Parent".into()),
            },
        );
        let macros = vec![
            Sequence {
                name: "Parent".into(),
                steps: vec![Step::Macro("Child".into())],
            },
            Sequence {
                name: "Child".into(),
                steps: vec![Step::Down(6), Step::Up(6)],
            },
        ];
        let mut game = Game {
            program: Some(program.clone()),
            keyboard: Some(LocalKeys {
                model: p.model,
                profile: set.selected.clone(),
            }),
            ..Game::new_link()
        };
        let mut config = Config::linked(p, &set, &macros, Default::default())?;
        let unit = crate::catalog::units::Unit::new(p.pid, b"keyboard", 1);
        config.bind_input(p.pid, unit, None)?;
        game.local_approval = Some(config.approval(&game)?);
        let prefs = Preferences {
            games: BTreeMap::from([("demo.exe".into(), game)]),
            welcome_complete: true,
            ..Preferences::default()
        };
        prefs.save(&file, &Preferences::default())?;
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        app.library.products.insert(p.model, set);
        app.library.macros = macros;
        app.hardware.discovered(Ok(vec![p.pid]));
        app.hardware.arrivals.insert(p.pid, unit);
        app.games.focus = Some(program);
        let restart = |app: &mut App| -> Result<bool> {
            app.game_keys = Default::default();
            app.desk.prefs.data = Preferences::read(&file)?;
            app.poll_game_keys(&ctx);
            Ok(app.foreground_inputs(p.pid))
        };
        assert!(restart(&mut app)?);
        app.library.macros[1].steps = vec![Step::Down(7), Step::Up(7)];
        app.review_changed_links();
        assert!(!app.foreground_inputs(p.pid));
        assert!(!restart(&mut app)?);
        app.library.macros[1].steps = vec![Step::Down(6), Step::Up(6)];
        let mut paused = prefs.clone();
        paused.pause_linked_inputs = true;
        paused.save(&file, &prefs)?;
        assert!(!restart(&mut app)?);
        let mut disabled = prefs.clone();
        disabled.games.get_mut("demo.exe").unwrap().local_approval = None;
        disabled.save(&file, &paused)?;
        assert!(!restart(&mut app)?);
        Ok(())
    }

    #[test]
    fn old_headset_preferences_keep_the_original_scope_after_a_restart() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let file = dir.path().join("desktop.json");
        let legacy = serde_json::json!({
            "schema_version":1,
            "headset_restore":{"receiver":{
                "pid":0x51a,
                "profiles":{"Work":{
                    "paused":true,
                    "values":{"Haptic Intensity":{
                        "Setting":{"Haptics":{"enabled":true,"level":42}}
                    }}
                }}
            }},
            "future_flag":true
        });
        std::fs::write(&file, serde_json::to_vec(&legacy)?)?;
        let original = Preferences::read(&file)?;
        let receiver = &original.device_restore["receiver"];
        assert!(receiver.shared.is_none());
        let work = &receiver.profiles["Work"];
        assert!(work.paused && work.slot.is_none() && work.values.len() == 1);
        let mut next = original.clone();
        next.start_in_tray = !original.start_in_tray;
        next.save(&file, &original)?;
        let reloaded = Preferences::read(&file)?;
        assert!(reloaded.device_restore == original.device_restore);
        assert_eq!(reloaded.extensions, original.extensions);
        let data: serde_json::Value = serde_json::from_slice(&std::fs::read(file)?)?;
        assert!(data.get("headset_restore").is_none() && data.get("device_restore").is_some());
        Ok(())
    }

    #[test]
    fn linked_game_lighting_section_survives_preferences_reload() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut app = App::workspace(&Context::default());
        app.test_desktop(&dir);
        assert!(!app.game_lighting_section_open());
        app.save_game_gallery_preference("linked_games_gallery", "Games", "Name (A - Z)");
        app.save_game_lighting_section_open(true);
        let mut reopened = App::workspace(&Context::default());
        reopened.test_desktop(&dir);
        assert!(reopened.game_lighting_section_open());
        assert_eq!(
            reopened.game_gallery_preference("linked_games_gallery"),
            Some(("Games".into(), "Name (A - Z)".into())),
        );
        reopened.save_game_lighting_section_open(false);
        let mut again = App::workspace(&Context::default());
        again.test_desktop(&dir);
        assert!(!again.game_lighting_section_open());
        Ok(())
    }

    #[test]
    fn closed_tabs_survive_a_preferences_round_trip_and_old_preferences_show_all() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let file = dir.path().join("desktop.json");
        let original = Preferences::decode(Some(br#"{"schema_version":1,"future_flag":true}"#))?;
        assert!(original.closed_tabs.is_empty());
        let mut next = original.clone();
        next.closed_tabs.insert("device-1234".into());
        std::fs::write(&file, serde_json::to_vec(&original)?)?;
        next.save(&file, &original)?;
        let loaded = Preferences::read(&file)?;
        assert_eq!(loaded.closed_tabs, next.closed_tabs);
        assert_eq!(loaded.extensions, original.extensions);
        Ok(())
    }

    #[test]
    fn saved_navigation_ids_roundtrip_and_retired_previews_stay_closed() {
        assert_eq!(
            Preferences::default().pages,
            [0, 13, 2, 10, 11, 12, 7, 1, 5]
        );
        for &(page, _) in DESTINATIONS {
            assert_eq!(shortcut_screen(page as usize), Some(page));
        }
        assert_eq!(shortcut_model(18), Some(NAGA_V2));
        for id in [21, 23, 24, 25, 26, 28, usize::MAX] {
            assert_eq!(shortcut_screen(id), None);
            assert_eq!(shortcut_model(id), None);
        }
    }

    #[test]
    fn pre_studio_shortcuts_preserve_the_whole_preferences_file() {
        let mut old = Preferences::default();
        old.pages[..4].copy_from_slice(&[32, 33, 34, 35]);
        old.scenes.insert("Evening".into(), Light::default());
        old.hide_notices = true;
        old.manage_lighting = false;
        let encoded = serde_json::to_vec(&old).unwrap();
        let restored = Preferences::decode(Some(&encoded)).unwrap();
        assert!(restored == old);
        assert_eq!(shortcut_screen(restored.pages[0]), Some(Screen::WifiLights));
        assert_eq!(
            shortcut_screen(restored.pages[1]),
            Some(Screen::LightingScenes)
        );
        assert_eq!(
            shortcut_screen(restored.pages[2]),
            Some(Screen::SyncLighting)
        );
        assert_eq!(
            shortcut_screen(restored.pages[3]),
            Some(Screen::StartupLighting)
        );
    }

    #[test]
    fn system_audio_is_available_without_a_razer_device_or_playback_grant() {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        assert_eq!(shortcut_screen(36), Some(Screen::AudioSettings));
        app.go(Screen::AudioSettings);
        let frame = crate::ui::offscreen_frame(
            &ctx,
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1280., 1600.))),
                ..Default::default()
            },
            |ui| app.audio_preferences(ui),
        );
        for label in ["SYSTEM AUDIO", "Refresh devices"] {
            assert_eq!(text_rects(&frame, label).len(), 1, "{label}");
        }
        // The default source shows the eight base channels.
        assert_eq!(
            text_rects(&frame, "INPUT CHANNELS").len(),
            1,
            "INPUT CHANNELS"
        );
        // Every input has a meter. Directional speakers also have a handle.
        for &label in &crate::catalog::levels::surround::system::CHANNELS[..8] {
            let expected = if label == "LFE" { 1 } else { 2 };
            assert_eq!(text_rects(&frame, label).len(), expected, "{label}");
        }
        assert!(!app.audio_route.active());
        assert!(app.pending.is_none() && app.scan.is_none());
    }

    #[test]
    fn old_lighting_shortcuts_open_the_new_cards_and_reveal_only_once() {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        for (id, card, parent, render, label) in [
            (
                32,
                Screen::WifiLights,
                Screen::Devices,
                App::hardware_page as fn(&mut App, &mut Ui),
                "WI-FI LIGHTS",
            ),
            (
                35,
                Screen::StartupLighting,
                Screen::LightingSettings,
                App::lighting_preferences,
                "STARTUP LIGHTING",
            ),
        ] {
            app.go(app.shortcut_page(id).unwrap());
            assert_eq!(app.page, parent);
            assert_eq!(app.desk.reveal_card, Some(card));
            let frame = crate::ui::offscreen_frame(
                &ctx,
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1280., 850.))),
                    ..Default::default()
                },
                |ui| render(&mut app, ui),
            );
            assert_eq!(text_rects(&frame, label).len(), 1);
            assert_eq!(app.desk.reveal_card, None);
            app.go(card);
            assert_eq!(app.desk.reveal_card, Some(card));
            app.go(Screen::Dashboard);
            assert_eq!(app.desk.reveal_card, None);
        }
        assert!(app.pending.is_none() && app.scan.is_none());
    }

    #[test]
    fn audio_meter_gain_round_trips_with_a_readable_legacy_fallback() -> Result<()> {
        let mut prefs = Preferences::default();
        let mut preset = Light {
            effect: 10,
            ..Default::default()
        };
        preset.playback.set_audio_gain(800);
        prefs.scenes.insert("Quiet".into(), preset);
        let mut timeline = crate::studio::Timeline::default();
        timeline.layers[0].change(crate::studio::Kind::Audio);
        timeline.layers[0].motion.set_audio_gain(475);
        prefs.timelines.insert("Meter".into(), timeline);
        let bytes = serde_json::to_vec(&prefs.portable_preferences()?)?;
        let restored = Preferences::decode(Some(&bytes))?;
        assert_eq!(restored.scenes, prefs.scenes);
        assert_eq!(restored.timelines, prefs.timelines);

        // The previous reader ignores the new field and validates both percentages.
        let mut old: serde_json::Value = serde_json::from_slice(&bytes)?;
        old["scenes"]["Quiet"]["playback"]
            .as_object_mut()
            .unwrap()
            .remove("extra_gain");
        old["timelines"]["Meter"]["layers"][0]["motion"]
            .as_object_mut()
            .unwrap()
            .remove("extra_gain");
        let fallback = Preferences::decode(Some(&serde_json::to_vec(&old)?))?;
        assert_eq!(fallback.scenes["Quiet"].playback.audio_gain(), 200);
        assert_eq!(
            fallback.timelines["Meter"].layers[0].motion.audio_gain(),
            200
        );
        Ok(())
    }

    #[test]
    fn room_effect_controls_fit_in_each_language() {
        let ctx = Context::default();
        configure(&ctx);
        for &language in Language::ALL {
            language.activate();
            configure_fonts(&ctx);
            for effect in 0..FX.len() as u8 {
                let scale = [1., 1.25, 1.5, 1.75, 2.][effect as usize % 5];
                let mut input = RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(420., 720.))),
                    ..Default::default()
                };
                input
                    .viewports
                    .get_mut(&ViewportId::ROOT)
                    .unwrap()
                    .native_pixels_per_point = Some(scale);
                let mut light = Light {
                    effect,
                    ..Default::default()
                };
                if crate::studio::Playback::available(effect) {
                    light.playback.fps = 20;
                }
                if effect == 10 {
                    light.playback.set_audio_gain(crate::studio::MAX_AUDIO_GAIN);
                }
                let frame = offscreen_frame(&ctx, input, |ui| {
                    room_effect_controls(ui, &mut light, RoomEffects::OFFLINE);
                    assert!(
                        ui.min_rect().right() <= 421.,
                        "{language:?} {effect}: {:?}",
                        ui.min_rect()
                    );
                });
                let check = |label| {
                    assert_eq!(
                        text_rects(&frame, tr(label)).len(),
                        1,
                        "{language:?} {effect}: {label}"
                    );
                };
                if effect != 0 {
                    check("Brightness");
                }
                if effect == 10 {
                    check("800");
                    assert_eq!(text_rects(&frame, "%").len(), 2);
                    assert_eq!(light.playback.audio_gain(), crate::studio::MAX_AUDIO_GAIN);
                }
                if crate::studio::Playback::available(effect) {
                    for label in [
                        "Frame rate",
                        "Auto",
                        "20",
                        "Reset",
                        "Live effect · app must stay open",
                        if effect == 10 { "Sensitivity" } else { "Speed" },
                    ] {
                        check(label);
                    }
                }
                for shape in &frame.shapes {
                    if let Shape::Text(text) = &shape.shape
                        && !text.galley.text().is_empty()
                    {
                        assert!(
                            !text.galley.elided
                                && shape
                                    .clip_rect
                                    .expand(1.)
                                    .contains_rect(text.visual_bounding_rect()),
                            "{language:?} {effect}: {:?} {:?} {:?}",
                            text.galley.text(),
                            text.visual_bounding_rect(),
                            shape.clip_rect
                        );
                    }
                }
            }
        }
        Language::English.activate();
    }

    #[test]
    fn quick_effects_keeps_scene_staging_separate_from_live_playback() {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        app.desk.prefs.quick_light.level = 18;
        app.desk.prefs.light.level = 82;
        app.desk.prefs.name = "Different scene".into();
        let prefs = app.desk.prefs.data.clone();
        let frame = |app: &mut App, events| studio_room_frame(app, &ctx, vec2(1040., 740.), events);
        let click = |app: &mut App, label| {
            let frame_before = frame(app, vec![]);
            let pos = text_rects(&frame_before, label)
                .into_iter()
                .next()
                .unwrap_or_else(|| panic!("missing {label}"))
                .center();
            let button = |pressed| Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            };
            frame(app, vec![Event::PointerMoved(pos), button(true)]);
            frame(app, vec![button(false)]);
        };
        app.go(Screen::GamerRoom);
        click(&mut app, "Quick Effects");
        let applied = frame(&mut app, vec![]);
        assert_eq!(text_rects(&applied, "APPLY EFFECTS").len(), 1);
        click(&mut app, "Spectrum");
        click(&mut app, "Slow");
        click(&mut app, "20");
        assert_eq!(app.desk.prefs.quick_light.playback.speed, 3);
        assert_eq!(app.desk.prefs.quick_light.playback.fps, 20);
        click(&mut app, "Fire");
        assert!(app.desk.prefs.quick_light.playback.is_default());
        click(&mut app, "Fast");
        assert_eq!(app.desk.prefs.quick_light.playback.speed, 1);
        if crate::meter::AVAILABLE {
            click(&mut app, "Audio Meter");
            let meter = frame(&mut app, vec![]);
            assert!(!text_rects(&meter, "Sensitivity").is_empty());
            assert!(text_rects(&meter, "Speed").is_empty());
            assert!(app.desk.prefs.quick_light.playback.is_default());
        }
        click(&mut app, "Dual breathing");
        click(&mut app, "15");
        assert_eq!(app.desk.prefs.quick_light.playback.fps, 15);
        click(&mut app, "Reset");
        assert!(app.desk.prefs.quick_light.playback.is_default());
        click(&mut app, "Spectrum");
        assert!(app.desk.prefs.light.playback.is_default());
        assert!(text_rects(&applied, "Sync lighting").is_empty());
        click(&mut app, "Lighting scenes");
        assert_eq!(app.page, app.shortcut_page(33).unwrap());
        click(&mut app, "Sync lighting");
        assert_eq!(app.page, app.shortcut_page(34).unwrap());
        assert_eq!(app.room_tab(), RoomTab::Quick);
        click(&mut app, "Quick Effects");
        assert_eq!(app.page, Screen::GamerRoom);
        assert_eq!(app.room_tab(), RoomTab::Quick);
        click(&mut app, "Device lighting");
        assert_eq!(app.page, Screen::LightingSettings);
        app.go(Screen::SyncLighting);
        click(&mut app, "Ambient");
        assert_eq!(app.page, Screen::GamerRoom);
        assert_eq!(app.room_tab(), RoomTab::Ambient);
        app.go(Screen::LightingScenes);
        click(&mut app, "Studio");
        assert_eq!(app.room_tab(), RoomTab::Studio);
        assert_eq!(app.desk.prefs.name, "Different scene");
        assert_eq!(app.desk.prefs.light.level, 82);
        assert_eq!(app.desk.prefs.quick_light.level, 18);
        assert!(app.desk.prefs.data == prefs);
        assert!(app.pending.is_none() && app.scan.is_none());
    }

    #[test]
    fn every_catalog_shortcut_round_trips_across_transports() {
        let mut browser = hardware::Browser::default();
        for p in PRODUCTS
            .values()
            .filter(|p| !p.dedicated() && p.variant != "Shared")
        {
            browser.discovered(Ok(vec![p.pid]));
            let id = product_shortcut(p.model);
            assert_eq!(shortcut_model(id), Some(p.model), "{}", p.name);
            assert_eq!(
                browser.profile_connection(p.model),
                Some(p.pid),
                "{}",
                p.name
            );
        }
    }

    #[test]
    fn gamer_room_tabs_keep_quick_and_named_scene_drafts_separate() {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        Language::English.activate();
        configure_fonts(&ctx);
        app.desk.prefs.name = "Named draft".into();
        app.desk.prefs.light.level = 71;
        app.desk.prefs.quick_light.level = 22;
        let before = app.desk.prefs.data.clone();
        for width in [680., 1500.] {
            for tab in [RoomTab::Quick, RoomTab::Ambient] {
                app.desk.prefs.room_tab = tab;
                let frame = crate::ui::offscreen_frame(
                    &ctx,
                    RawInput {
                        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 900.))),
                        ..Default::default()
                    },
                    |ui| app.gamer_room(ui),
                );
                let shown = |label: &str| {
                    frame.shapes.iter().any(|s| {
                        matches!(&s.shape,
                    Shape::Text(t) if t.galley.text() == label)
                    })
                };
                // Scene edits are only visible after opening the named scene editor.
                assert_eq!(shown("APPLY EFFECTS"), tab == RoomTab::Quick);
                assert_eq!(shown(tr("Lighting scenes")), tab == RoomTab::Quick);
                assert!(!shown(tr("Sync lighting")));
                assert!(!shown(tr("Save scene")));
                assert_eq!(app.desk.prefs.name, "Named draft");
                assert_eq!(app.desk.prefs.light.level, 71);
                assert_eq!(app.desk.prefs.quick_light.level, 22);
                assert!(app.desk.prefs.data == before);
                assert!(app.pending.is_none() && app.scan.is_none());
            }
        }
    }

    #[test]
    fn shortcuts_and_scene_targets_follow_the_available_editors() {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        let shortcut = Screen::Product as usize;
        app.desk.prefs.data.pages[0] = shortcut;
        app.hardware.discovered(Ok(vec![0x46]));
        assert_eq!(app.shortcut_page(shortcut), None);
        assert_eq!(
            app.shortcut_page(product_shortcut(0x46)),
            Some(Screen::Product)
        );
        assert_eq!(shortcut_model(product_shortcut(0x46)), Some(0x46));
        assert_eq!(app.shortcut_page(Screen::Lighting as usize), None);
        let input = RawInput {
            focused: true,
            events: vec![Event::Key {
                key: Key::Num1,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Modifiers::COMMAND,
            }],
            ..Default::default()
        };
        crate::ui::offscreen_frame(&ctx, input, |ui| app.desktop_input(ui));
        assert_eq!(app.page, Screen::Devices);
        assert_eq!(app.desk.prefs.data.pages[0], shortcut);
        assert!(app.msg.contains(PRODUCTS[&NAGA_V2].name));
        assert!(app.msg.contains(tr("Unavailable")));
        app.hardware.discovered(Ok(vec![NAGA_V2]));
        assert_eq!(app.shortcut_page(shortcut), Some(Screen::Product));

        let page = |app: &mut App, draw: fn(&mut App, &mut Ui)| {
            crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| draw(app, ui))
                .shapes
                .iter()
                .filter_map(|s| match &s.shape {
                    Shape::Text(t) => Some(t.galley.text().to_owned()),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        let room = page(&mut app, App::gamer_room);
        assert!(!room.iter().any(|s| s == "LIGHTING SCENES"));
        assert!(!room.iter().any(|s| s == "WI-FI LIGHTS"));
        assert!(!room.iter().any(|s| s == "SYNC LIGHTING"));
        assert!(!room.iter().any(|s| s == "STARTUP LIGHTING"));
        assert!(
            page(&mut app, App::wifi_lights)
                .iter()
                .any(|s| s == "WI-FI LIGHTS")
        );
        let scenes = page(&mut app, App::lighting_scenes);
        assert!(scenes.iter().any(|s| s == "LIGHTING SCENES"));
        assert!(!scenes.iter().any(|s| s == "SYNC LIGHTING"));
        assert!(
            page(&mut app, App::startup_lighting_page)
                .iter()
                .any(|s| s == "STARTUP LIGHTING")
        );
        app.hardware.discovered(Ok(vec![DOCK]));
        let dock = page(&mut app, App::sync_lighting);
        assert!(dock.iter().any(|s| s == "Dock lighting"));
        assert!(
            !dock
                .iter()
                .any(|s| s == "Mouse lighting" || s == "Stage both")
        );
        app.set_lighting_management(false);
        assert!(
            page(&mut app, App::wifi_lights)
                .iter()
                .any(|s| s == "WI-FI LIGHTS")
        );
        assert!(
            page(&mut app, App::lighting_scenes)
                .iter()
                .any(|s| s == "LIGHTING SCENES")
        );
        let paused = page(&mut app, App::sync_lighting);
        assert!(
            paused
                .iter()
                .any(|s| s.contains("Enable Manage device lighting"))
        );
        assert!(!paused.iter().any(|s| s == "Stage dock"));
    }

    #[test]
    fn lighting_settings_own_the_startup_grant_controls() {
        use crate::catalog::{scenes::Panel, units::Unit};
        let ctx = Context::default();
        let dir = tempfile::tempdir().unwrap();
        let mut app = App::workspace(&ctx);
        app.test_desktop(&dir);
        let pid = 0x28d;
        let target = crate::studio::Output::Product(pid);
        let unit = Unit::new(pid, b"keyboard", 1);
        app.hardware.connected = vec![pid];
        app.hardware.arrivals.insert(pid, unit);
        app.studio
            .test_panel(pid, unit, Panel::static_sample(pid, 5));
        app.save_test_timeline("Stars", Default::default());
        let labels = |app: &mut App, draw: fn(&mut App, &mut Ui)| {
            crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| draw(app, ui))
                .shapes
                .iter()
                .filter_map(|s| match &s.shape {
                    Shape::Text(t) => Some(t.galley.text().to_owned()),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        let grant = trf!(
            "Play on {0} when UnSynapsed opens",
            crate::ui::studio::output_name(target)
        );
        assert!(
            !labels(&mut app, App::gamer_room)
                .iter()
                .any(|s| s == &grant)
        );
        let startup = labels(&mut app, App::lighting_preferences);
        assert!(startup.iter().any(|s| s == "STARTUP LIGHTING"));
        assert!(startup.iter().any(|s| s == &grant), "{startup:?}");
    }

    #[test]
    fn first_language_is_saved_once_and_explicit_choice_survives_restart() {
        let temp = tempfile::tempdir().unwrap();
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        app.test_desktop(&temp);
        assert_eq!(
            app.initial_language(|| Language::Japanese),
            Language::Japanese
        );
        let mut reopened = App::workspace(&ctx);
        reopened.test_desktop(&temp);
        assert_eq!(
            reopened.initial_language(|| panic!("detected twice")),
            Language::Japanese
        );
        assert!(reopened.save_language(Language::Ukrainian));
        // The stale desktop still holds the Japanese preference.
        assert!(!app.save_language(Language::English));
        assert_eq!(app.initial_language(|| unreachable!()), Language::Japanese);
        app.test_desktop(&temp);
        assert_eq!(app.initial_language(|| unreachable!()), Language::Ukrainian);
    }

    #[test]
    fn upgrading_an_existing_desktop_preserves_unrelated_settings() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("desktop.json");
        fs::write(
            &path,
            r#"{"welcome_complete":true,"manage_lighting":false,"other":{"value":7}}"#,
        )
        .unwrap();
        let mut app = App::workspace(&Context::default());
        app.test_desktop(&temp);
        assert_eq!(app.initial_language(|| Language::Thai), Language::Thai);
        let prefs = Preferences::read(&path).unwrap();
        assert_eq!(prefs.language.as_deref(), Some("th"));
        assert!(prefs.welcome_complete && !prefs.manage_lighting);
        assert_eq!(prefs.extensions["other"]["value"], 7);
        let newer = r#"{"language":"nl","hide_notices":true}"#;
        fs::write(&path, newer).unwrap();
        app.test_desktop(&temp);
        assert_eq!(app.initial_language(|| unreachable!()), Language::English);
        assert_eq!(fs::read_to_string(&path).unwrap(), newer);
    }

    #[test]
    fn setup_is_once_per_install_and_upgrades_preserve_other_preferences() {
        let temp = tempfile::tempdir().unwrap();
        let file = temp.path().join("desktop.json");
        assert!(!Preferences::read(&file).unwrap().welcome_complete);
        fs::write(&file, r#"{"hide_notices":true,"shortcuts":false}"#).unwrap();
        let old = Preferences::read(&file).unwrap();
        assert!(!old.welcome_complete);
        let mut done = old.clone();
        done.welcome_complete = true;
        done.save(&file, &old).unwrap();
        let saved = Preferences::read(&file).unwrap();
        assert!(saved.welcome_complete && saved.hide_notices && !saved.shortcuts);
    }
    #[test]
    fn compatible_extensions_round_trip_but_unknown_schemas_are_preserved() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("desktop.json");
        fs::write(&file, r#"{"new_option":{"values":[1,2,3]}}"#).unwrap();
        let before = Preferences::read(&file).unwrap();
        let mut next = before.clone();
        next.welcome_complete = true;
        next.save(&file, &before).unwrap();
        let value: serde_json::Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
        assert_eq!(value["schema_version"], 1);
        assert_eq!(value["new_option"]["values"][2], 3);
        let future = r#"{"schema_version":2,"new_setting":2}"#;
        fs::write(&file, future).unwrap();
        assert!(Preferences::read(&file).is_err());
        assert!(next.save(&file, &next).is_err());
        assert_eq!(fs::read_to_string(&file).unwrap(), future);
    }
    #[test]
    fn desktop_settings_survive_restart_and_reject_stale_or_invalid_updates() {
        let temp = tempfile::tempdir().unwrap();
        let file = temp.path().join("desktop.json");
        let old = Preferences::read(&file).unwrap();
        let mut next = old.clone();
        assert!(old.manage_lighting);
        assert!(!old.game_lighting);
        assert!(Preferences::decode(Some(b"{}")).unwrap().manage_lighting);
        next.manage_lighting = false;
        next.hide_notices = true;
        assert!(!old.menu_temperatures);
        assert!(!Preferences::decode(Some(b"{}")).unwrap().menu_temperatures);
        next.menu_temperatures = true;
        next.pages[1] = 12;
        next.pages[2] = product_shortcut(0x46);
        next.scenes.insert("Night".into(), Light::default());
        next.save(&file, &old).unwrap();
        assert!(Preferences::read(&file).unwrap() == next);
        assert!(old.save(&file, &old).is_err());
        let saved = next.clone();
        next.pages[2] = 42;
        assert!(next.save(&file, &saved).is_err());
        assert!(Preferences::read(&file).unwrap() == saved);
        let bytes = serde_json::to_vec(&next).unwrap();
        assert!(Preferences::parse(&bytes).is_err());
        fs::write(&file, bytes).unwrap();
        let recovered = Preferences::read(&file).unwrap();
        assert_eq!(recovered.pages[2], old.pages[2]);
        assert_eq!(recovered.pages[1], saved.pages[1]);
        assert!(!recovered.manage_lighting && recovered.hide_notices);
        assert!(saved.save(&file, &saved).is_err());
    }
    #[test]
    fn sign_in_file_is_opt_in_and_keeps_other_files() {
        let temp = tempfile::tempdir().unwrap();
        let file = temp.path().join("example");
        assert!(!sign_in_file(&file, "owned", None).unwrap());
        assert!(!file.exists());
        assert!(sign_in_file(&file, "owned", Some(true)).unwrap());
        assert!(!sign_in_file(&file, "owned", Some(false)).unwrap());
        fs::write(&file, "other").unwrap();
        for request in [None, Some(true), Some(false)] {
            assert!(sign_in_file(&file, "owned", request).is_err());
        }
        assert_eq!(fs::read_to_string(&file).unwrap(), "other");
    }
    #[test]
    fn tab_shortcuts_respect_text_focus_recording_and_disabled_navigation() {
        let mut app = App::workspace(&Context::default());
        let invoke = |app: &mut App, key: Key, modifiers: Modifiers, editing: bool| {
            let ctx = Context::default();
            let input = RawInput {
                focused: true,
                events: vec![Event::Key {
                    key,
                    physical_key: None,
                    modifiers,
                    pressed: true,
                    repeat: false,
                }],
                ..Default::default()
            };
            let mut consumed = false;
            crate::ui::offscreen_frame(&ctx, input, |ui| {
                if editing {
                    ui.text_edit_singleline(&mut String::new()).request_focus();
                }
                app.desktop_input(ui);
                consumed = ui.input(|i| {
                    !i.events
                        .iter()
                        .any(|e| matches!(e,Event::Key {key:k,..} if *k==key))
                });
            });
            consumed
        };
        let c = Modifiers::COMMAND;
        let shifted = c | Modifiers::SHIFT;
        app.go(Screen::Macro);
        assert!(!invoke(&mut app, Key::W, c, true));
        app.recorder = Some(Recorder::new(0));
        assert!(!invoke(&mut app, Key::W, c, false));
        app.recorder = None;
        app.game_lights.confirm_exit = true;
        assert!(!invoke(&mut app, Key::W, c, false));
        app.game_lights.confirm_exit = false;
        app.desk.prefs.data.shortcuts = false;
        assert!(!invoke(&mut app, Key::W, c, false));
        assert_eq!(app.page, Screen::Macro);
        app.desk.prefs.data.shortcuts = true;
        assert!(invoke(&mut app, Key::W, c, false));
        assert_eq!(app.page, Screen::Dashboard);
        assert!(invoke(&mut app, Key::T, shifted, false));
        assert_eq!(app.page, Screen::Macro);
        assert!(invoke(&mut app, Key::PageDown, shifted, false));
        assert!(invoke(&mut app, Key::PageUp, c, false));
        assert_eq!(app.page, Screen::Games);
        assert!(invoke(&mut app, Key::Tab, Modifiers::CTRL, false));
        assert_eq!(app.page, Screen::Macro);
        assert!(invoke(
            &mut app,
            Key::Tab,
            Modifiers::CTRL | Modifiers::SHIFT,
            false
        ));
        assert_eq!(app.page, Screen::Games);
        assert_eq!(app.pending, None);
    }

    #[test]
    fn keyboard_navigation_requires_focus_and_consumes_the_shortcut() {
        let prefs = Preferences::default();
        for (focused, enabled, interrupted) in [
            (false, true, false),
            (true, false, false),
            (true, true, true),
            (true, true, false),
        ] {
            let ctx = Context::default();
            let mut events = vec![Event::Key {
                key: Key::Num2,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Modifiers::COMMAND,
            }];
            if interrupted {
                events.extend([Event::WindowFocused(false), Event::WindowFocused(true)]);
            }
            let input = RawInput {
                focused,
                events,
                ..Default::default()
            };
            let mut matched = false;
            crate::ui::offscreen_frame(&ctx, input, |ui| {
                if !enabled {
                    ui.disable();
                }
                matched |= matches!(navigation(ui, &prefs), Some(TargetPage::Page(13)));
                assert!(navigation(ui, &prefs).is_none());
            });
            assert_eq!(matched, focused && enabled && !interrupted);
        }
    }
    #[test]
    fn mouse_history_buttons_ignore_focus_and_shortcut_preference_but_not_captures() {
        let button = |button, pressed| Event::PointerButton {
            pos: pos2(500., 100.),
            button,
            pressed,
            modifiers: Modifiers::NONE,
        };
        for (focused, shortcuts) in [(false, true), (true, true), (false, false)] {
            let ctx = Context::default();
            let mut app = App::workspace(&ctx);
            app.desk.prefs.data.shortcuts = shortcuts;
            app.go(Screen::Settings);
            let mut text = String::new();
            let mut press = |app: &mut App, events| {
                let input = RawInput {
                    events,
                    ..Default::default()
                };
                crate::ui::offscreen_frame(&ctx, input, |ui| {
                    app.desktop_input(ui);
                    let field = ui.text_edit_singleline(&mut text);
                    if focused {
                        field.request_focus();
                    }
                });
            };
            press(&mut app, vec![]);
            let back = || {
                vec![
                    button(PointerButton::Extra1, true),
                    button(PointerButton::Extra1, false),
                ]
            };
            // A field waiting for a key keeps the page open.
            app.editor.listening = true;
            press(&mut app, back());
            assert_eq!(app.page, Screen::Settings);
            app.editor.listening = false;
            // So does a drag with the main button.
            press(&mut app, vec![button(PointerButton::Primary, true)]);
            press(&mut app, back());
            assert_eq!(app.page, Screen::Settings);
            press(&mut app, vec![button(PointerButton::Primary, false)]);
            press(&mut app, vec![]);

            // A focused field is released first.
            let settle = if focused { 2 } else { 0 };
            press(&mut app, back());
            for _ in 0..settle {
                assert_eq!(app.page, Screen::Settings);
                press(&mut app, vec![]);
            }
            assert_eq!(app.page, Screen::Dashboard);
            press(
                &mut app,
                vec![
                    button(PointerButton::Extra2, true),
                    button(PointerButton::Extra2, false),
                ],
            );
            for _ in 0..settle {
                press(&mut app, vec![]);
            }
            assert_eq!(app.page, Screen::Settings);
        }
    }

    #[test]
    fn a_typed_number_is_kept_when_the_mouse_goes_back() {
        for held in [false, true] {
            let ctx = Context::default();
            let mut app = App::workspace(&ctx);
            app.go(Screen::Settings);
            let mut value = 800_u16;
            let mut at = Pos2::ZERO;
            let mut frame = |app: &mut App, events| {
                let input = RawInput {
                    events,
                    ..Default::default()
                };
                crate::ui::offscreen_frame(&ctx, input, |ui| {
                    app.desktop_input(ui);
                    // Like a real page, the field is gone after leaving.
                    if app.page == Screen::Settings {
                        let field = ui.add(numeric_drag(&mut value, 100..=30000, |f| {
                            f.update_while_editing(false)
                        }));
                        at = field.rect.center();
                    }
                });
                (at, value)
            };
            let (pos, _) = frame(&mut app, vec![]);
            let button = |button, pressed| Event::PointerButton {
                pos,
                button,
                pressed,
                modifiers: Modifiers::NONE,
            };
            frame(
                &mut app,
                vec![
                    Event::PointerMoved(pos),
                    button(PointerButton::Primary, true),
                ],
            );
            frame(&mut app, vec![button(PointerButton::Primary, false)]);
            frame(&mut app, vec![]);
            frame(
                &mut app,
                vec![
                    Event::Key {
                        key: Key::A,
                        physical_key: None,
                        pressed: true,
                        repeat: false,
                        modifiers: Modifiers::COMMAND,
                    },
                    Event::Text("1200".into()),
                ],
            );
            assert_eq!(frame(&mut app, vec![]).1, 800);
            // The pointer is still over the field.
            if held {
                frame(&mut app, vec![button(PointerButton::Extra1, true)]);
                frame(&mut app, vec![]);
                frame(&mut app, vec![button(PointerButton::Extra1, false)]);
            } else {
                frame(
                    &mut app,
                    vec![
                        button(PointerButton::Extra1, true),
                        button(PointerButton::Extra1, false),
                    ],
                );
            }
            frame(&mut app, vec![]);
            let (_, typed) = frame(&mut app, vec![]);
            assert_eq!(app.page, Screen::Dashboard);
            assert_eq!(typed, 1200);
        }
    }

    #[test]
    fn refresh_respects_disabled_navigation_and_waits_for_drag_release() {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        let f5 = |pressed| Event::Key {
            key: Key::F5,
            physical_key: Some(Key::F5),
            pressed,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        let click = |pressed, pos| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        let tick = |app: &App, events| {
            let mut refresh = false;
            let input = RawInput {
                events,
                ..Default::default()
            };
            crate::ui::offscreen_frame(&ctx, input, |ui| {
                ui.allocate_exact_size(vec2(500., 500.), Sense::click_and_drag());
                refresh |= app.refresh_key(ui);
            });
            refresh
        };
        let from = pos2(140., 100.);
        let to = pos2(210., 100.);
        app.desk.prefs.data.shortcuts = false;
        assert!(!tick(&app, vec![f5(true)]));
        app.desk.prefs.data.shortcuts = true;
        tick(
            &app,
            vec![f5(false), Event::PointerMoved(from), click(true, from)],
        );
        tick(&app, vec![Event::PointerMoved(to)]);
        assert!(ctx.dragged_id().is_some());
        assert!(!tick(&app, vec![f5(true)]));
        tick(&app, vec![f5(false)]);
        assert!(!tick(&app, vec![click(false, to), f5(true)]));
        tick(&app, vec![f5(false)]);
        assert!(tick(&app, vec![f5(true)]));
    }

    #[test]
    fn f5_refreshes_unless_text_or_a_recording_shortcut_needs_it() {
        let f5 = |pressed, modifiers| Event::Key {
            key: Key::F5,
            physical_key: Some(Key::F5),
            pressed,
            repeat: false,
            modifiers,
        };
        let own = Some(crate::hotkeys::Chord { usage: 62, mods: 0 });
        for (page, field, listening, shortcut, modifiers, expected) in [
            (Screen::Dashboard, None, false, None, Modifiers::NONE, true),
            (Screen::Settings, None, false, None, Modifiers::NONE, true),
            (
                Screen::Settings,
                Some(false),
                false,
                None,
                Modifiers::NONE,
                true,
            ),
            (
                Screen::Settings,
                Some(true),
                false,
                None,
                Modifiers::NONE,
                false,
            ),
            (Screen::Settings, None, false, None, Modifiers::CTRL, false),
            (Screen::Macro, None, false, None, Modifiers::NONE, true),
            (Screen::Macro, None, true, None, Modifiers::NONE, false),
            (Screen::Macro, None, false, own, Modifiers::NONE, false),
            (Screen::Settings, None, false, own, Modifiers::NONE, true),
        ] {
            let ctx = Context::default();
            let mut app = App::workspace(&ctx);
            app.page = page;
            app.editor.listening = listening;
            app.editor.record.shortcut = shortcut;
            let mut text = String::new();
            let mut frame = |events| {
                let mut refresh = false;
                let input = RawInput {
                    events,
                    ..Default::default()
                };
                crate::ui::offscreen_frame(&ctx, input, |ui| {
                    refresh |= app.refresh_key(ui);
                    match field {
                        Some(true) => ui.text_edit_singleline(&mut text).request_focus(),
                        Some(false) => ui.button("Button").request_focus(),
                        None => (),
                    }
                });
                refresh
            };
            frame(vec![]);
            assert!(!frame(vec![]));
            assert_eq!(frame(vec![f5(true, modifiers)]), expected, "{field:?}");
            assert!(!frame(vec![f5(false, modifiers)]));
        }
    }

    #[test]
    fn fullscreen_exceptions_are_available_in_device_settings_without_hardware() {
        for width in [390., 1200.] {
            let ctx = Context::default();
            crate::ui::style::configure(&ctx);
            let mut app = App::workspace(&ctx);
            let audio = app.automatic_audio_settings().clone();
            for (name, folder) in [
                (None, false),
                (Some("chrome.exe"), false),
                (Some("chrome.exe"), true),
            ] {
                if folder {
                    app.desk
                        .prefs
                        .data
                        .gaming_fullscreen_folders
                        .insert("c:/media".into());
                }
                if let Some(name) = name {
                    app.desk
                        .prefs
                        .data
                        .gaming_fullscreen_exceptions
                        .insert(name.into());
                }
                let saved = app.fullscreen_exceptions().clone();
                let frame = crate::ui::offscreen_frame(
                    &ctx,
                    RawInput {
                        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 1600.))),
                        ..Default::default()
                    },
                    |ui| app.device_preferences(ui),
                );
                let firmware = text_rects(&frame, &crate::i18n::uppercase(tr("Device firmware")));
                let gaming = text_rects(&frame, &crate::i18n::uppercase(tr("Gaming Mode")));
                assert_eq!(firmware.len(), 1);
                assert_eq!(gaming.len(), 1);
                assert!(firmware[0].bottom() < gaming[0].top());
                assert_eq!(
                    text_rects(&frame, tr("Fullscreen exceptions (all devices)")).len(),
                    1
                );
                let save = text_rects(&frame, tr("Save changes"));
                assert_eq!(save.len(), 1);
                #[cfg(windows)]
                {
                    let policy = text_rects(&frame, tr("Restore on focus loss"));
                    assert_eq!(policy.len(), 1);
                    assert!(gaming[0].bottom() < policy[0].top());
                    assert!(save[0].top() - gaming[0].bottom() < 540.);
                }
                #[cfg(not(windows))]
                assert!(save[0].top() - gaming[0].bottom() < 420.);
                assert!(text_rects(&frame, tr("Add application")).is_empty());
                assert_eq!(text_rects(&frame, tr("Add folder")).len(), 1);
                let folders = &app.desk.prefs.data.gaming_fullscreen_folders;
                let list = crate::foreground::gaming::format_rules(&saved, folders);
                assert_eq!(
                    crate::foreground::gaming::parse_lines(&list),
                    Ok((saved.clone(), folders.clone()))
                );
                assert_eq!(&saved, app.fullscreen_exceptions());
                assert_eq!(&audio, app.automatic_audio_settings());
            }
        }
    }

    #[test]
    fn adding_a_fullscreen_folder_keeps_the_draft_local_until_saved() -> Result<()> {
        use crate::foreground::gaming;
        use crate::ui::file_browser::{Browser, Kind};
        use std::collections::BTreeSet;
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("Media Players");
        std::fs::create_dir(&path)?;
        let resolved = path.canonicalize()?;
        let folder = gaming::folder_entry(&resolved).unwrap();
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        app.test_desktop(&dir);
        let (tx, rx) = std::sync::mpsc::channel();
        app.desk.prefs.fullscreen_folder_picker = Browser::Native(Kind::ApplicationFolder, rx);
        tx.send(Ok(Some(resolved))).unwrap();
        let mut draft = "player*".to_owned();
        crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
            app.fullscreen_folder_picker(ui, &mut draft);
        });
        let (names, folders) = gaming::parse_lines(&draft).unwrap();
        assert_eq!(names, BTreeSet::from(["player*".to_owned()]));
        assert_eq!(folders, BTreeSet::from([folder]));
        assert!(app.fullscreen_exceptions().is_empty());
        assert!(app.desk.prefs.data.gaming_fullscreen_folders.is_empty());
        assert!(app.save_fullscreen_exceptions(names.clone(), folders.clone()));
        let mut reopened = App::workspace(&ctx);
        reopened.test_desktop(&dir);
        assert_eq!(reopened.fullscreen_exceptions(), &names);
        assert_eq!(reopened.desk.prefs.data.gaming_fullscreen_folders, folders);
        Ok(())
    }

    #[test]
    fn gaming_focus_policy_defaults_to_hold_and_round_trips() {
        let mut prefs = Preferences::default();
        assert!(!prefs.gaming_return_on_focus_loss);
        prefs.gaming_return_on_focus_loss = true;
        let bytes = serde_json::to_vec(&prefs).unwrap();
        assert!(
            Preferences::decode(Some(&bytes))
                .unwrap()
                .gaming_return_on_focus_loss
        );
    }

    #[cfg(windows)]
    #[test]
    fn gaming_focus_policy_is_saved_without_a_connected_device() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = App::workspace(&Context::default());
        app.test_desktop(&dir);
        assert!(!app.gaming_return_on_focus_loss());
        assert!(app.save_gaming_return_on_focus_loss(true));
        let mut reopened = App::workspace(&Context::default());
        reopened.test_desktop(&dir);
        assert!(reopened.gaming_return_on_focus_loss());
        assert!(reopened.save_gaming_return_on_focus_loss(false));
        assert!(!reopened.gaming_return_on_focus_loss());
    }

    #[test]
    fn fullscreen_exceptions_are_desktop_preferences_and_round_trip() {
        let mut prefs = Preferences::default();
        assert!(prefs.gaming_fullscreen_exceptions.is_empty());
        assert!(prefs.gaming_fullscreen_folders.is_empty());
        assert!(
            serde_json::to_value(&prefs)
                .unwrap()
                .get("gaming_fullscreen_exceptions")
                .is_none()
        );
        prefs
            .gaming_fullscreen_exceptions
            .insert("chrome.exe".into());
        prefs.gaming_fullscreen_exceptions.insert("firefox".into());
        prefs.gaming_fullscreen_exceptions.insert("safari".into());
        prefs.gaming_fullscreen_folders.insert("c:/media".into());
        prefs.gaming_fullscreen_folders.insert("/opt/media".into());
        let bytes = serde_json::to_vec(&prefs).unwrap();
        let decoded = Preferences::decode(Some(&bytes)).unwrap();
        assert_eq!(
            decoded.gaming_fullscreen_exceptions,
            prefs.gaming_fullscreen_exceptions
        );
        assert_eq!(
            decoded.gaming_fullscreen_folders,
            prefs.gaming_fullscreen_folders
        );
        let mut invalid = prefs.clone();
        invalid.gaming_fullscreen_folders.insert("relative".into());
        assert!(Preferences::decode(Some(&serde_json::to_vec(&invalid).unwrap())).is_err());
        prefs
            .gaming_fullscreen_exceptions
            .insert("steamwebhelper.exe*".into());
        let bytes = serde_json::to_vec(&prefs).unwrap();
        assert_eq!(
            Preferences::decode(Some(&bytes))
                .unwrap()
                .gaming_fullscreen_exceptions,
            prefs.gaming_fullscreen_exceptions
        );
        prefs.gaming_fullscreen_exceptions.insert("*".into());
        let bytes = serde_json::to_vec(&prefs).unwrap();
        assert!(Preferences::decode(Some(&bytes)).is_err());
    }

    #[test]
    fn automatic_audio_preferences_are_opt_in_and_round_trip() {
        use crate::catalog::levels::outputs::automatic::Entry;
        let mut prefs = Preferences::decode(Some(b"{}")).unwrap();
        assert!(!prefs.automatic_audio.playback.active());
        assert!(!prefs.automatic_audio.capture.active());
        assert!(!prefs.automatic_audio.gaming_playback.active());
        assert!(!prefs.automatic_audio.gaming_capture.active());
        assert!(!prefs.automatic_audio.gaming_enabled());
        assert!(!prefs.automatic_audio.keep_after_gaming);
        assert!(
            !serde_json::to_string(&prefs)
                .unwrap()
                .contains("automatic_audio")
        );
        prefs.automatic_audio.playback.enabled = true;
        prefs.automatic_audio.playback.order.push(Entry {
            key: [7; 32],
            label: "Example headphones".into(),
            pid: None,
            hs80: false,
        });
        prefs.automatic_audio.gaming_playback = prefs.automatic_audio.playback.clone();
        // Existing preferences have no master field and preserve their opt-in.
        assert!(prefs.automatic_audio.gaming_enabled());
        prefs.automatic_audio.gaming_enabled = Some(false);
        prefs.automatic_audio.keep_after_gaming = true;
        let encoded = serde_json::to_vec(&prefs).unwrap();
        let decoded = Preferences::decode(Some(&encoded)).unwrap();
        assert_eq!(decoded.automatic_audio, prefs.automatic_audio);
        assert!(decoded.automatic_audio.playback.active());
        assert!(!decoded.automatic_audio.capture.active());
        assert!(!decoded.automatic_audio.gaming_enabled());
        assert!(decoded.automatic_audio.gaming_playback.active());
        assert!(
            decoded
                .automatic_audio
                .gaming_rules()
                .iter()
                .all(|rules| !rules.active())
        );
    }

    #[test]
    fn color_swatches_round_trip_and_older_files_load_empty() {
        let default = Preferences::default();
        let json = serde_json::to_string(&default).unwrap();
        assert!(
            !json.contains("color_swatches"),
            "the empty swatch book stays out of default files"
        );
        let mut prefs = Preferences {
            color_swatches: vec![[1, 2, 3], [250, 128, 0]],
            ..Default::default()
        };
        let encoded = serde_json::to_vec(&prefs).unwrap();
        let decoded = Preferences::decode(Some(&encoded)).unwrap();
        assert_eq!(decoded.color_swatches, prefs.color_swatches);
        let older = Preferences::decode(Some(b"{}")).unwrap();
        assert!(older.color_swatches.is_empty());
        prefs.color_swatches = (0..=timeline::MAX_SWATCHES as u8)
            .map(|i| [i, i, i])
            .collect();
        let too_many = serde_json::to_vec(&prefs).unwrap();
        assert!(Preferences::decode(Some(&too_many)).is_err());
    }

    fn studio_room_frame(
        app: &mut App,
        ctx: &Context,
        size: Vec2,
        events: Vec<Event>,
    ) -> FullOutput {
        crate::ui::offscreen_frame(
            ctx,
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
                events,
                ..Default::default()
            },
            |ui| app.gamer_room(ui),
        )
    }
    fn text_rects(frame: &FullOutput, label: &str) -> Vec<Rect> {
        frame
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                Shape::Text(text) if text.galley.text() == label => {
                    Some(text.visual_bounding_rect())
                }
                _ => None,
            })
            .collect()
    }

    #[test]
    fn studio_shell_draws_two_control_rows_above_three_ordered_columns() {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        app.open_studio(crate::studio::Output::Dock);
        let frame = studio_room_frame(&mut app, &ctx, vec2(1280., 800.), vec![]);
        let one = |label: &str| {
            let mut found = text_rects(&frame, label);
            assert_eq!(found.len(), 1, "{label} should render exactly once");
            found.pop().unwrap()
        };
        // The shell also has a layer toggle. The column heading is drawn last.
        let layers = text_rects(&frame, "EFFECT LAYERS")
            .pop()
            .expect("the layer column heading renders");
        assert_eq!(text_rects(&frame, "ADD EFFECT").len(), 1);
        // The shell page no longer carries the extra lighting cards.
        let full_ctx = Context::default();
        let mut full_app = App::workspace(&full_ctx);
        let full = crate::ui::offscreen_frame(&full_ctx, RawInput::default(), |ui| {
            full_app.gamer_room(ui)
        });
        assert!(text_rects(&full, "LIGHTING SCENES").is_empty());
        assert!(text_rects(&full, "WI-FI LIGHTS").is_empty());
        // Three column headings, left to right: layer list, timeline, properties.
        let timeline = one("TIMELINE");
        let right = one(&crate::i18n::uppercase(tr(
            crate::studio::Kind::Gradient.label()
        )));
        assert!(
            layers.left() < timeline.left() && timeline.left() < right.left(),
            "{layers:?} {timeline:?} {right:?}"
        );
        // Row A carries the selector, name field, undo/redo, preview and device
        // selector, all above the columns; row B carries the tools and zoom.
        let chrome = one("New timeline");
        let device = one("Device");
        assert!(text_rects(&frame, "Undo").len() == 1);
        assert!(text_rects(&frame, "Redo").len() == 1);
        assert!(text_rects(&frame, "Play preview").len() == 1);
        assert!(text_rects(&frame, "Design offline").len() == 1);
        let selector = one("Selector");
        assert!(text_rects(&frame, "Pen").len() == 1);
        assert!(text_rects(&frame, "Paint Bucket").len() == 1);
        assert!(text_rects(&frame, "Clear Selection").len() == 1);
        assert_eq!(text_rects(&frame, tr("Fit all")).len(), 1);
        assert!(text_rects(&frame, "?").len() == 1);
        for row in [chrome, device] {
            assert!(row.bottom() < layers.top(), "{row:?} is in the top band");
        }
        assert!(
            selector.bottom() < layers.top(),
            "row B sits above the columns: {selector:?} {layers:?}"
        );
        // The canvas background sits in the middle column, below both rows.
        let canvas = frame
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                Shape::Rect(rect) if rect.fill == Color32::from_gray(45) => Some(rect.rect),
                _ => None,
            })
            .expect("the canvas background renders");
        assert!(canvas.left() > layers.right() && canvas.right() < right.left());
        assert!(canvas.top() > selector.bottom());
        // Save moved out of the top band to the bottom of the right column.
        let save = one(tr("Save"));
        assert!(
            save.top() > canvas.top(),
            "Save no longer renders in the top band: {save:?} vs canvas {canvas:?}"
        );
        assert!(
            save.left() > canvas.right() && save.left() <= right.left() + 12.,
            "Save belongs to the right column: {save:?} vs canvas {canvas:?} column {right:?}"
        );
    }

    #[test]
    fn a_full_studio_toolbar_never_pushes_the_device_picker_or_save_offscreen() {
        use crate::catalog::{scenes::Panel, units::Unit};
        let previous = Language::current();
        let mut missing = Vec::new();
        for &lang in Language::ALL {
            lang.activate();
            let ctx = Context::default();
            crate::ui::style::configure(&ctx);
            let mut app = App::workspace(&ctx);
            let pid = 0x28d;
            let unit = Unit::new(pid, b"keyboard", 1);
            app.hardware.connected = vec![pid];
            app.hardware.arrivals.insert(pid, unit);
            app.studio
                .test_panel(pid, unit, Panel::static_sample(pid, 5));
            let target = crate::studio::Output::Product(pid);
            app.open_studio(target);
            for size in [vec2(920., 630.), vec2(1280., 800.)] {
                let mut frame = FullOutput::default();
                for _ in 0..3 {
                    frame = crate::ui::offscreen_frame(
                        &ctx,
                        RawInput {
                            screen_rect: Some(Rect::from_min_size(
                                Pos2::ZERO,
                                size / ctx.zoom_factor(),
                            )),
                            ..Default::default()
                        },
                        |root| {
                            fit_window(root);
                            let bounds = root.max_rect().with_min_y(138.);
                            app.gamer_room(&mut child(root, bounds, "room"));
                        },
                    );
                }
                for label in [
                    crate::ui::studio::output_name(target),
                    tr("Quick selections"),
                    tr("Save"),
                ] {
                    if !frame.shapes.iter().any(|s| {
                        matches!(&s.shape, Shape::Text(t)
                        if t.galley.text() == label && !t.galley.elided
                            && s.clip_rect.expand(1.).contains_rect(t.visual_bounding_rect())
                            && ctx.content_rect().contains_rect(t.visual_bounding_rect()))
                    }) {
                        missing.push((lang, size, label.to_owned()));
                    }
                }
            }
        }
        previous.activate();
        assert!(missing.is_empty(), "Clipped controls: {missing:?}");
    }

    #[test]
    fn studio_properties_can_be_hidden_without_losing_save_at_minimum_width() {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        // Above the threshold the right column renders inline.
        let wide = studio_room_frame(&mut app, &ctx, vec2(1001., 800.), vec![]);
        assert_eq!(text_rects(&wide, "Reset effect").len(), 1);
        assert!(text_rects(&wide, "Properties").is_empty());

        // Closing Properties should move Save to the toolbar, and opening
        // it again should restore the footer without duplicating the button.
        let size = vec2(920., 630.);
        let open = studio_room_frame(&mut app, &ctx, size, vec![]);
        assert_eq!(text_rects(&open, "Reset effect").len(), 1);
        assert_eq!(text_rects(&open, "Opacity").len(), 1);
        let toggle = text_rects(&open, "Properties");
        assert_eq!(toggle.len(), 1);
        let at = toggle[0].center();
        let button = |pressed| Event::PointerButton {
            pos: at,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        studio_room_frame(
            &mut app,
            &ctx,
            size,
            vec![Event::PointerMoved(at), button(true)],
        );
        studio_room_frame(&mut app, &ctx, size, vec![button(false)]);
        let closed = studio_room_frame(&mut app, &ctx, size, vec![]);
        assert!(text_rects(&closed, "Reset effect").is_empty());
        let save = text_rects(&closed, tr("Save"));
        assert_eq!(save.len(), 1);
        assert!(save[0].bottom() < size.y);
        let toggle = text_rects(&closed, "Properties");
        assert_eq!(toggle.len(), 1);
        let at = toggle[0].center();
        studio_room_frame(
            &mut app,
            &ctx,
            size,
            vec![Event::PointerMoved(at), button(true)],
        );
        studio_room_frame(&mut app, &ctx, size, vec![button(false)]);
        let reopened = studio_room_frame(&mut app, &ctx, size, vec![]);
        assert_eq!(text_rects(&reopened, "Reset effect").len(), 1);
        assert_eq!(text_rects(&reopened, "Opacity").len(), 1);
        assert_eq!(text_rects(&reopened, tr("Save")).len(), 1);
    }
}
