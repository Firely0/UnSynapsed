//! Process and foreground links. Keep only configured names or paths and never run an
//! executable. A failed scan is unknown rather than a game exit.
use crate::{
    model::Slot,
    programs::{basename, process_path, same_path},
    wake::Wake,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::mpsc,
    time::{Duration, Instant},
};
pub mod installed;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
pub mod wayland;
/// A named, local input profile is separate from an onboard slot.
/// Only an explicit review of an exact program and input plan grants playback.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalKeys {
    /// The profile editor's stable ID. Usually the model itself, except for
    /// devices with both a dedicated and a separate catalog profile editor.
    pub model: u16,
    pub profile: String,
}
impl LocalKeys {
    /// Check slot conflicts against the whole product, keeping profiles and
    /// their approval tied to the exact editor above.
    pub fn device_model(&self) -> u16 {
        crate::catalog::Product::catalog_model(self.model).unwrap_or(self.model)
    }
}
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Gallery classification is independent of process matching and profile grants.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Category {
    Game,
    Program,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Game {
    /// Older libraries have no category. The UI can infer it from local discoveries.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub category: Option<Category>,
    // Absent in existing libraries. Keep the original process-lifetime behavior.
    pub while_focused: bool,
    pub local_dpi: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub local_approval: Option<[u8; 32]>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub program: Option<PathBuf>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub package: Option<installed::PackageApp>,
    /// Storefront provenance for the gallery only, never a launch target or grant.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub discovery_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cover: Option<[u8; 32]>,
    pub removed: bool,
    pub devices: BTreeMap<u16, Slot>,
    // Only explicit picks from the device directory may switch without a
    // linked library profile. Removing a local copy must not grant this.
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    pub direct_slots: BTreeSet<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub keyboard: Option<LocalKeys>,
    /// Preserve the original first pick for existing desktop settings.
    /// Extra keyboards and keypads share one exact-program review.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub additional_keyboards: Vec<LocalKeys>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mouse: Option<LocalKeys>,
    pub scenes: BTreeMap<crate::studio::Output, String>,
    /// Saved device lighting and Studio scenes use independent name spaces.
    /// An existing input-only link must not start changing lighting.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub profile_lighting: BTreeMap<crate::studio::Output, String>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub audio: crate::catalog::game_audio::Rules,
}
impl Game {
    /// Do not write a local executable path into a macro. Resolve exactly
    /// one approved program again when a shortcut is invoked.
    pub fn shortcut_id(&self) -> Option<[u8; 32]> {
        use ring::digest::{SHA256, digest};
        let program = self.program.as_ref()?;
        if self.removed || !program.is_absolute() {
            return None;
        }
        let bytes = serde_json::to_vec(&("local-switch-v1", program, &self.package)).ok()?;
        digest(&SHA256, &bytes).as_ref().try_into().ok()
    }

    /// Ordinary link edits cannot grant permission or revive a removed link.
    pub fn retain_approval(&mut self, previous: Option<&Self>) {
        self.local_approval = previous
            .filter(|old| {
                !self.removed
                    && !old.removed
                    && self.program == old.program
                    && self.package == old.package
                    && self.keyboard == old.keyboard
                    && self.additional_keyboards == old.additional_keyboards
                    && self.mouse == old.mouse
                    && self.local_dpi == old.local_dpi
            })
            .and_then(|old| old.local_approval);
    }
    pub fn new_link() -> Self {
        Self {
            while_focused: true,
            ..Self::default()
        }
    }
    pub fn matches_focus(&self, key: &str, path: &Path) -> bool {
        !self.removed
            && match &self.program {
                Some(program) => same_path(program, path),
                None => path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| key.eq_ignore_ascii_case(n)),
            }
    }
    pub fn title<'a>(&'a self, key: &'a str) -> &'a str {
        if self.title.is_empty() {
            self.filename(key)
        } else {
            &self.title
        }
    }
    pub fn filename<'a>(&'a self, key: &'a str) -> &'a str {
        self.program
            .as_deref()
            .and_then(Path::file_name)
            .and_then(|s| s.to_str())
            .unwrap_or(key)
    }
    /// A name-only rule listens for all copies of that executable. Two specific
    /// programs may share a filename when their resolved paths differ.
    pub fn unique_key(&self, name: &str, games: &Games) -> Result<String> {
        let mut collision = false;
        for (key, game) in games {
            if game.filename(key).eq_ignore_ascii_case(name) {
                let (Some(new), Some(old)) = (&self.program, &game.program) else {
                    anyhow::bail!(
                        "A link already uses {name}. Choose an exact file for both programs, or edit the existing link."
                    )
                };
                ensure!(
                    !same_path(old, new),
                    "This application is already in Linked Games. Check Removed games too."
                );
                collision = true;
            }
        }
        Ok(if collision {
            self.executable(name)
        } else {
            name.into()
        })
    }
    pub fn keyboard_inputs(&self) -> impl Iterator<Item = &LocalKeys> {
        self.keyboard.iter().chain(&self.additional_keyboards)
    }
    pub fn set_keyboards(&mut self, keys: impl IntoIterator<Item = LocalKeys>) {
        let mut keys = keys.into_iter();
        self.keyboard = keys.next();
        self.additional_keyboards = keys.collect();
    }
    pub fn local_inputs(&self) -> impl Iterator<Item = &LocalKeys> {
        self.keyboard_inputs().chain(&self.mouse)
    }
    pub fn uses_local_device(&self, model: u16) -> bool {
        self.local_inputs().any(|k| k.device_model() == model)
    }
    fn has_outputs(&self) -> bool {
        !self.devices.is_empty()
            || !self.scenes.is_empty()
            || !self.profile_lighting.is_empty()
            || !self.audio.is_empty()
    }
    pub fn linked(&self) -> bool {
        !self.removed && (self.has_outputs() || self.local_inputs().next().is_some())
    }
    pub fn executable(&self, name: &str) -> String {
        self.program
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| name.into())
    }
    pub fn target(&mut self, input: &str) -> Result<String> {
        let input = input.trim().trim_matches('"');
        let path = Path::new(input);
        let resolved = if input.contains(['\\', '/']) {
            let file = crate::launcher::resolve(path)?;
            #[cfg(target_os = "macos")]
            let file = if file
                .extension()
                .is_some_and(|v| v.eq_ignore_ascii_case("app"))
            {
                installed::bundle::binary(&file)
                    .context("Choose the main executable in Contents/MacOS")?
            } else {
                file
            };
            #[cfg(target_os = "linux")]
            let file = linux::application(&file)?;
            #[cfg(not(target_os = "linux"))]
            let file = crate::launcher::application(&file)?;
            Some(file)
        } else {
            None
        };
        let name = basename(
            resolved
                .as_deref()
                .unwrap_or(path)
                .to_str()
                .context("Choose an application with a readable file name.")?,
        )
        .context("Enter an executable name.")?;
        if self.program != resolved || self.package.is_some() {
            self.local_approval = None;
        }
        self.program = resolved;
        self.package = None;
        Ok(name)
    }
    pub fn valid(&self, name: &str) -> bool {
        let mut models = BTreeSet::new();
        let valid_profile =
            |s: &str| !s.trim().is_empty() && s.len() <= 1024 && !s.chars().any(char::is_control);
        self.title.len() <= 256
            && !self.title.chars().any(char::is_control)
            && self
                .discovery_id
                .as_deref()
                .is_none_or(installed::valid_discovery_id)
            && self.audio.iter().all(|(&model, item)| item.valid(model))
            && self.devices.values().all(|s| (1..=8).contains(&s.id))
            && self.direct_slots.iter().all(|model| {
                self.devices
                    .get(model)
                    .is_some_and(|s| valid_profile(&s.label))
                    && !self.uses_local_device(*model)
            })
            && (!self.local_dpi || self.mouse.is_some())
            && (self.keyboard.is_some() || self.additional_keyboards.is_empty())
            && self.local_inputs().all(|k| {
                self.program.is_some()
                    && valid_profile(&k.profile)
                    && models.insert(k.device_model())
            })
            && self.profile_lighting.iter().all(|(target, profile)| {
                !self.scenes.contains_key(target) && valid_profile(profile)
            })
            && self.package.as_ref().is_none_or(|app| {
                self.program
                    .as_deref()
                    .is_some_and(|file| app.identifies(file))
            })
            && match &self.program {
                Some(p) => {
                    p.is_absolute()
                        && p.to_str().is_some_and(|v| {
                            v.len() <= 4096 && basename(v).is_some_and(|n| name == n || name == v)
                        })
                }
                None => basename(name).as_deref() == Some(name),
            }
    }
}
pub type Games = BTreeMap<String, Game>;

/// The focused application takes precedence over background launch rules.
/// Never reorder the process history or count a focus change as a launch.
pub fn effective(games: &Games, running: &[String], focus: Option<&Path>) -> Vec<String> {
    let mut result: Vec<_> = running
        .iter()
        .filter(|key| {
            games
                .get(*key)
                .is_some_and(|g| !g.removed && !g.while_focused)
        })
        .cloned()
        .collect();
    if let Some(path) = focus {
        result.extend(
            games
                .iter()
                .filter(|(key, g)| g.while_focused && g.matches_focus(key, path))
                .map(|(key, _)| key.clone()),
        );
    }
    result
}

#[cfg(windows)]
fn list(mut visit: impl FnMut(&str, u32, Option<&Path>)) -> Option<()> {
    use windows_sys::Win32::{
        Foundation::{CloseHandle, ERROR_NO_MORE_FILES, GetLastError, INVALID_HANDLE_VALUE},
        System::Diagnostics::ToolHelp::*,
    };
    // SAFETY: The snapshot belongs to this thread. Each call uses the
    // documented structure size and only reads the fixed filename field.
    unsafe {
        let h = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if h == INVALID_HANDLE_VALUE {
            return None;
        }
        let mut e = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut ok = Process32FirstW(h, &mut e);
        while ok != 0 {
            let len = e
                .szExeFile
                .iter()
                .position(|c| *c == 0)
                .unwrap_or(e.szExeFile.len());
            if let Ok(s) = String::from_utf16(&e.szExeFile[..len]) {
                visit(&s, e.th32ProcessID, None);
            }
            ok = Process32NextW(h, &mut e);
        }
        let end = GetLastError();
        CloseHandle(h);
        (end == ERROR_NO_MORE_FILES).then_some(())
    }
}
#[cfg(target_os = "linux")]
fn list(mut visit: impl FnMut(&str, u32, Option<&Path>)) -> Option<()> {
    for entry in std::fs::read_dir("/proc").ok()?.flatten() {
        if let Some(pid) = entry.file_name().to_str().and_then(|s| s.parse().ok())
            && let Some(path) = process_path(pid)
            && let Some(name) = path.file_name().and_then(|n| n.to_str())
        {
            visit(name, pid, Some(&path));
        }
    }
    Some(())
}
#[cfg(target_os = "macos")]
fn list(mut visit: impl FnMut(&str, u32, Option<&Path>)) -> Option<()> {
    unsafe extern "C" {
        fn proc_listallpids(buf: *mut std::ffi::c_void, size: i32) -> i32;
    }
    // SAFETY: libproc takes lengths in bytes. Bound the returned process
    // count and use the final path component only for matching.
    unsafe {
        let count = proc_listallpids(std::ptr::null_mut(), 0);
        if !(1..=1000000).contains(&count) {
            return None;
        }
        let mut pids = vec![0i32; count as usize + 64];
        let n = proc_listallpids(pids.as_mut_ptr().cast(), (pids.len() * 4) as i32);
        if n <= 0 || n as usize >= pids.len() {
            return None;
        }
        for pid in &pids[..n as usize] {
            if let Some(path) = process_path(*pid)
                && let Some(name) = path.file_name().and_then(|s| s.to_str())
            {
                visit(name, *pid as u32, Some(&path));
            }
        }
    }
    Some(())
}

#[derive(Default)]
pub struct Monitor {
    next: Option<Instant>,
    pending: Option<mpsc::Receiver<Option<BTreeSet<String>>>>,
    watch: BTreeSet<String>,
    paths: BTreeMap<String, PathBuf>,
    pub stats: BTreeMap<String, (u64, u64)>,
    serial: u64,
    pub failed: bool,
    /// Two consecutive misses tolerate transient permission and process races.
    last: BTreeSet<String>,
    pub running: Vec<String>,
}

// Match the name-only rules in Game::matches_focus and Game::unique_key.
// Unicode folding would merge distinct links such as Ärena and ärena.
fn process_key(filename: &str) -> String {
    filename.to_ascii_lowercase()
}

impl Monitor {
    fn observe(&mut self, found: BTreeSet<String>) {
        self.running
            .retain(|n| self.watch.contains(n) && (found.contains(n) || self.last.contains(n)));
        for name in found.intersection(&self.watch) {
            if !self.running.contains(name) {
                self.running.push(name.clone());
                self.serial = self.serial.saturating_add(1);
                let (last, count) = self.stats.entry(name.clone()).or_default();
                *last = self.serial;
                *count = count.saturating_add(1);
            }
        }
        self.last = found;
    }
    /// When to poll again without other input, or never with no games.
    pub fn interval(&self) -> Option<Duration> {
        (!self.watch.is_empty()).then_some(Duration::from_millis(600))
    }
    /// `wake` runs once a scan has a result to collect.
    pub fn poll(&mut self, wake: &Wake, games: &Games) {
        let mut watch = BTreeSet::new();
        let mut paths = BTreeMap::new();
        for (name, g) in games.iter().filter(|(_, g)| !g.removed) {
            watch.insert(name.clone());
            if let Some(p) = &g.program {
                paths.insert(name.clone(), p.clone());
            }
        }
        if self.watch != watch || self.paths != paths {
            self.watch = watch;
            self.running
                .retain(|name| self.paths.get(name) == paths.get(name));
            self.paths = paths;
            self.pending = None;
            self.last.retain(|name| self.watch.contains(name));
            self.running.retain(|n| self.watch.contains(n));
            self.next = None;
        }
        if self.watch.is_empty() {
            self.failed = false;
            return;
        }
        if let Some(rx) = &self.pending {
            match rx.try_recv() {
                Ok(Some(found)) => {
                    self.failed = false;
                    self.observe(found);
                }
                Err(mpsc::TryRecvError::Empty) => return,
                _ => self.failed = true,
            }
            self.pending = None;
        }
        if self.next.is_some_and(|t| t > Instant::now()) {
            return;
        }
        self.next = Some(Instant::now() + Duration::from_millis(950));
        let mut watch: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for key in &self.watch {
            watch
                .entry(process_key(games[key].filename(key)))
                .or_default()
                .push(key.clone());
        }
        let paths = self.paths.clone();
        let (tx, rx) = mpsc::channel();
        let wake = wake.clone();
        self.pending = Some(rx);
        std::thread::spawn(move || {
            let mut found = BTreeSet::new();
            let ok = list(|name, _pid, path| {
                let Some(keys) = watch.get(&process_key(name)) else {
                    return;
                };
                #[cfg(windows)]
                let handle_path = keys
                    .iter()
                    .any(|n| paths.contains_key(n))
                    .then(|| process_path(_pid))
                    .flatten();
                #[cfg(windows)]
                let path = path.or(handle_path.as_deref());
                for n in keys {
                    if paths
                        .get(n)
                        .is_none_or(|expected| path.is_some_and(|p| same_path(expected, p)))
                    {
                        found.insert(n.clone());
                    }
                }
            });
            let _ = tx.send(ok.map(|_| found));
            wake.now();
        });
    }
}

/// Only the user-initiated picker requests a list of application names.
/// Never include window titles, arguments, or directories in this list.
pub fn running_programs() -> Result<Vec<String>> {
    let mut names = BTreeSet::new();
    list(|n, _, _| {
        if let Some(name) = basename(n)
            && !name.eq_ignore_ascii_case("UnSynapsed.exe")
            && !name.eq_ignore_ascii_case("UnSynapsed")
        {
            if cfg!(windows) && !name.to_ascii_lowercase().ends_with(".exe") {
                return;
            }
            names.insert(name);
        }
    })
    .context("Could not list running programs")?;
    let mut names = names.into_iter().collect::<Vec<_>>();
    names.sort_by_cached_key(|s| s.to_lowercase());
    Ok(names)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn old_links_keep_their_lighting_and_new_links_cannot_claim_the_same_output_twice() {
        use crate::studio::Output;
        let mut g: Game = serde_json::from_str(r#"{"while_focused":true}"#).unwrap();
        assert!(g.profile_lighting.is_empty());
        assert!(
            serde_json::to_value(&g)
                .unwrap()
                .get("profile_lighting")
                .is_none()
        );
        g.profile_lighting
            .insert(Output::Product(0xa4), "Game".into());
        assert!(g.linked() && g.valid("demo.exe"));
        let bytes = serde_json::to_vec(&g).unwrap();
        assert_eq!(serde_json::from_slice::<Game>(&bytes).unwrap(), g);
        g.scenes.insert(Output::Product(0xa4), "Another".into());
        assert!(!g.valid("demo.exe"));
    }

    #[test]
    fn background_names_match_foreground_and_link_collision_rules() {
        let game = Game::default();
        let name = "Ärena.exe";
        let games = Games::from([(name.into(), game.clone())]);
        for (running, matches) in [("ÄRENA.EXE", true), ("ärena.exe", false)] {
            assert_eq!(game.unique_key(running, &games).is_err(), matches);
            assert_eq!(game.matches_focus(name, Path::new(running)), matches);
            assert_eq!(process_key(name) == process_key(running), matches);
        }
    }

    #[test]
    fn exact_files_with_the_same_name_do_not_overlap() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let base = dir.path();
        let name = "arena.exe";
        let game = |part: &str| Game {
            program: Some(base.join(part).join(name)),
            ..Default::default()
        };
        let a = game("games");
        let b = game("tools");
        let mut games = Games::from([(name.into(), a.clone())]);
        let key = b.unique_key(name, &games)?;
        assert!(key != name && b.valid(&key));
        assert_eq!(b.filename(&key), name);
        games.insert(key, b.clone());
        assert!(b.unique_key(name, &games).is_err());
        assert!(Game::default().unique_key(name, &games).is_err());
        assert!(a.unique_key(name, &games).is_err());
        assert!(!same_path(
            a.program.as_ref().unwrap(),
            b.program.as_ref().unwrap()
        ));
        Ok(())
    }
    #[test]
    fn dropped_documents_cannot_be_treated_as_games() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let file = temp.path().join("demo.exe");
        std::fs::write(&file, "A document")?;
        assert!(Game::default().target(file.to_str().unwrap()).is_err());
        Ok(())
    }
    #[test]
    fn linked_input_roster_is_unique_and_requires_one_review() -> Result<()> {
        let key = |model| LocalKeys {
            model,
            profile: "Arena".into(),
        };
        let legacy: Game = serde_json::from_str(r#"{"keyboard":{"model":515,"profile":"Arena"}}"#)?;
        assert_eq!(legacy.keyboard, Some(key(0x203)));
        assert!(!serde_json::to_string(&legacy)?.contains("additional_keyboards"));
        let mut game = Game {
            program: Some(std::env::temp_dir().join("app.exe")),
            mouse: Some(key(0x53)),
            local_approval: Some([9; 32]),
            ..legacy
        };
        let earlier = game.clone();
        game.set_keyboards([key(0x203), key(0x22b)]);
        game.retain_approval(Some(&earlier));
        assert_eq!(game.local_approval, None);
        assert_eq!(
            game.local_inputs().map(|k| k.model).collect::<Vec<_>>(),
            [0x203, 0x22b, 0x53]
        );
        assert!(game.valid("app.exe"));
        assert_eq!(
            serde_json::from_str::<Game>(&serde_json::to_string(&game)?)?,
            game
        );
        for model in [0x203, 0x53] {
            game.additional_keyboards[0] = key(model);
            assert!(!game.valid("app.exe"));
        }
        game.keyboard = None;
        assert!(!game.valid("app.exe"));
        game.set_keyboards([key(0x22b)]);
        assert!(game.valid("app.exe"));
        Ok(())
    }
    #[test]
    fn input_approval_survives_display_edits_but_never_moves_to_another_link() {
        let approved = Game {
            program: Some(std::env::temp_dir().join("app.exe")),
            mouse: Some(LocalKeys {
                model: 42,
                profile: "Play".into(),
            }),
            local_approval: Some([7; 32]),
            ..Game::new_link()
        };
        let mut renamed = approved.clone();
        renamed.title = "Game".into();
        renamed.retain_approval(Some(&approved));
        assert_eq!(renamed.local_approval, approved.local_approval);
        for mut changed in [
            Game {
                program: Some(std::env::temp_dir().join("other/app.exe")),
                ..approved.clone()
            },
            Game {
                mouse: None,
                ..approved.clone()
            },
            Game {
                local_dpi: true,
                ..approved.clone()
            },
            Game {
                removed: true,
                ..approved.clone()
            },
        ] {
            changed.retain_approval(Some(&approved));
            assert_eq!(changed.local_approval, None);
        }
        renamed.retain_approval(None);
        assert_eq!(renamed.local_approval, None);
    }
    #[test]
    fn foreground_links_follow_alt_tab_without_changing_legacy_launch_order() -> Result<()> {
        let a = std::env::temp_dir().join("work").join("app.exe");
        let b = std::env::temp_dir().join("play").join("app.exe");
        let old: Game = serde_json::from_str(r#"{"title":"Legacy"}"#)?;
        assert!(!old.while_focused && !old.local_dpi);
        let game = |file: &Path| Game {
            program: Some(file.into()),
            ..Game::new_link()
        };
        let games = Games::from([
            ("legacy.exe".into(), old),
            ("app.exe".into(), game(&a)),
            ("other".into(), game(&b)),
            ("editor.exe".into(), Game::new_link()),
            (
                "paused.exe".into(),
                Game {
                    removed: true,
                    ..Game::new_link()
                },
            ),
        ]);
        let running = vec!["app.exe".into(), "legacy.exe".into(), "other".into()];
        for (window, active) in [(&a, "app.exe"), (&b, "other"), (&a, "app.exe")] {
            assert_eq!(
                effective(&games, &running, Some(window)),
                ["legacy.exe", active]
            );
        }
        for window in [
            None,
            Some(Path::new("elsewhere/app.exe")),
            Some(Path::new("paused.exe")),
        ] {
            assert_eq!(effective(&games, &running, window), ["legacy.exe"]);
        }
        assert_eq!(
            effective(&games, &[], Some(Path::new("Editor.exe"))),
            ["editor.exe"]
        );
        Ok(())
    }
    #[test]
    fn idle_polling_tracks_the_last_enabled_game() {
        let mut games = Games::from([("game.exe".into(), Game::default())]);
        let (tx, rx) = mpsc::channel();
        let mut monitor = Monitor {
            next: Some(Instant::now() + Duration::from_secs(60)),
            watch: BTreeSet::from(["game.exe".into()]),
            pending: Some(rx),
            ..Default::default()
        };
        let wake = Wake::default();
        monitor.poll(&wake, &games);
        assert_eq!(monitor.interval(), Some(Duration::from_millis(600)));
        tx.send(Some(monitor.watch.clone())).unwrap();
        monitor.poll(&wake, &games);
        assert_eq!(monitor.running, ["game.exe"]);
        games.get_mut("game.exe").unwrap().removed = true;
        monitor.poll(&wake, &games);
        assert!(monitor.running.is_empty());
        assert_eq!(monitor.interval(), None);
    }

    #[test]
    fn launch_order_survives_alt_tab_and_ends_only_after_confirmed_exit() {
        let a = "one".to_string();
        let b = "two".to_string();
        let mut m = Monitor {
            watch: BTreeSet::from([a.clone(), b.clone()]),
            ..Default::default()
        };
        m.observe(BTreeSet::from([b.clone()]));
        m.observe(m.watch.clone());
        assert_eq!(m.running, [b.clone(), a]);
        m.observe(BTreeSet::from([b.clone()]));
        assert_eq!(m.running.len(), 2);
        m.observe(BTreeSet::from([b.clone()]));
        assert_eq!(m.running, [b]);
    }
}
