//! Local installed-game discovery for the gallery and explicit picker. Read local store manifests, never
//! command lines or launch URIs. Opening a result still requires a user choice.
#[cfg(any(test, target_os = "macos"))]
pub(super) mod bundle;
#[cfg(any(windows, test))]
mod gog;
#[cfg(target_os = "linux")]
mod linux;
mod package;
mod programs;
#[cfg(any(windows, test))]
mod riot;
pub use package::PackageApp;
use std::{
    collections::{BTreeMap, BTreeSet},
    env, fs,
    io::Read,
    path::{Component, Path, PathBuf},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Install {
    pub title: String,
    pub store: &'static str,
    pub identity: Identity,
    pub folder: PathBuf,
    pub executable: Option<PathBuf>,
    pub cover: Option<PathBuf>,
    pub icon: Option<PathBuf>,
}
impl Install {
    /// Stable gallery identity, independent of the executable chosen by the user.
    /// This is not a trusted identity for process matching or input permissions.
    pub fn discovery_id(&self) -> String {
        use ring::digest::{SHA256, digest};
        let path = |p: &Path| {
            let text = p.to_string_lossy();
            if cfg!(windows) {
                text.replace('/', "\\").to_ascii_lowercase()
            } else {
                text.into_owned()
            }
        };
        let folder = path(&self.folder);
        let (kind, location, detail) = match &self.identity {
            Identity::Steam(id) => ("steam", folder, id.to_string()),
            Identity::Gog(id) => ("gog", folder, id.to_string()),
            Identity::Riot(product) => ("riot", folder, (*product).into()),
            Identity::Windows(app) => ("package", String::new(), app.aumid.to_ascii_lowercase()),
            Identity::Program => (
                "program",
                self.executable.as_deref().map_or(folder, path),
                self.title.to_lowercase(),
            ),
        };
        let bytes = serde_json::to_vec(&(self.store, kind, location, detail))
            .expect("discovery identity contains only strings");
        digest(&SHA256, &bytes)
            .as_ref()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    }
}

pub fn valid_discovery_id(id: &str) -> bool {
    id.len() == 64
        && id
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// The removed gallery can restore these even when the store is unavailable.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct HiddenGame {
    pub title: String,
    pub store: String,
}

impl HiddenGame {
    pub fn valid(&self) -> bool {
        !self.title.is_empty()
            && self.title.len() <= 256
            && !self.title.chars().any(char::is_control)
            && self.store.len() <= 128
            && !self.store.chars().any(char::is_control)
    }
}

pub type HiddenGames = BTreeMap<String, HiddenGame>;

/// A folder-only Steam discovery retains its app ID. It can share the
/// directory with another game, or even with a separate executable pick.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Identity {
    Steam(u32),
    Gog(u64),
    Riot(&'static str),
    Program,
    Windows(PackageApp),
}
#[derive(Debug, Default)]
pub struct Results {
    pub games: Vec<Install>,
    pub truncated: bool,
    pub windows_unavailable: bool,
    /// GDK package identities observed in the explicit worker scan.
    pub game_packages: BTreeSet<String>,
}
const MAX_GAMES: usize = 2048;
const MAX_BYTES: u64 = 1024 * 1024;
const EPIC: &str = "Epic Games";

#[cfg(any(windows, target_os = "macos", test))]
fn helper(stem: &str) -> bool {
    ["launcher", "helper", "bootstrapper", "updater"]
        .iter()
        .any(|kind| stem.contains(kind))
}

fn clean(p: &Path) -> bool {
    crate::storage::local(p)
        && p.components().all(|c| !matches!(c, Component::ParentDir))
        && p.to_str()
            .is_some_and(|s| s.len() <= 4096 && !s.chars().any(char::is_control))
}

fn ordinary(path: &Path) -> bool {
    let Ok(meta) = path.symlink_metadata() else {
        return false;
    };
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes()
            & windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT
            != 0
        {
            return false;
        }
    }
    !meta.is_symlink() && (meta.is_dir() || meta.is_file())
}
fn folder(path: &Path) -> bool {
    clean(path)
        && path
            .ancestors()
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .all(ordinary)
        && path.is_dir()
}
fn read(file: &Path) -> Option<String> {
    if !ordinary(file) || !file.is_file() {
        return None;
    }
    let mut s = String::new();
    let n = fs::File::open(file)
        .ok()?
        .take(MAX_BYTES + 1)
        .read_to_string(&mut s)
        .ok()?;
    (n <= MAX_BYTES as usize).then_some(s)
}
fn files(dir: &Path) -> impl Iterator<Item = PathBuf> {
    fs::read_dir(dir)
        .into_iter()
        .flatten()
        .take(8192)
        .flatten()
        .map(|e| e.path())
}
fn title(s: &str) -> Option<String> {
    let s = s.trim();
    (!s.is_empty() && s.chars().count() <= 64 && !s.chars().any(char::is_control))
        .then(|| s.to_string())
}
// Steam writes one quoted key/value pair per line. Only read fields at the
// proper object depth, so a nested option cannot override the install path.
fn kv(s: &str) -> impl Iterator<Item = (usize, String, String)> + '_ {
    let mut depth = 0usize;
    s.lines().filter_map(move |line| {
        let line = line.trim();
        match line {
            "{" => {
                depth += 1;
                return None;
            }
            "}" => {
                depth = depth.saturating_sub(1);
                return None;
            }
            _ => (),
        }
        let (key, raw) = line.strip_prefix('"')?.split_once('"')?;
        let value = serde_json::from_str::<String>(raw.trim()).ok()?;
        Some((depth, key.to_ascii_lowercase(), value))
    })
}
fn art(cache: &Path, id: &str) -> Option<PathBuf> {
    if !folder(cache) {
        return None;
    }
    let valid = |path: &Path| ordinary(path) && path.is_file();
    for file in [
        format!("{id}_header.jpg"),
        format!("{id}_library_600x900.jpg"),
    ] {
        let p = cache.join(file);
        if valid(&p) {
            return Some(p);
        }
    }
    let root = cache.join(id);
    if !folder(&root) {
        return None;
    }
    let mut found = None;
    for sub in std::iter::once(root.clone()).chain(files(&root).take(32)) {
        if !ordinary(&sub) || !sub.is_dir() {
            continue;
        }
        for name in [
            "library_header.jpg",
            "library_hero.jpg",
            "library_capsule.jpg",
        ] {
            let file = sub.join(name);
            if valid(&file) {
                if name == "library_header.jpg" {
                    return Some(file);
                }
                found.get_or_insert(file);
            }
        }
    }
    found
}
fn steam_icon(cache: &Path, id: &str) -> Option<PathBuf> {
    if !folder(cache) {
        return None;
    }
    let flat = cache.join(format!("{id}_icon.jpg"));
    if ordinary(&flat) && flat.is_file() {
        return Some(flat);
    }
    let root = cache.join(id);
    if !folder(&root) {
        return None;
    }
    for dir in std::iter::once(root.clone()).chain(files(&root).take(32)) {
        if folder(&dir) {
            for name in ["icon.jpg", "icon.png"] {
                let file = dir.join(name);
                if ordinary(&file) && file.is_file() {
                    return Some(file);
                }
            }
        }
    }
    None
}

fn manifest(path: &Path, common: &Path, cache: &Path) -> Option<Install> {
    let id = path
        .file_name()?
        .to_str()?
        .strip_prefix("appmanifest_")?
        .strip_suffix(".acf")?;
    let app = id.parse::<u32>().ok().filter(|&v| v != 0)?;
    let data = read(path)?;
    let fields: BTreeMap<_, _> = kv(&data)
        .filter(|(d, k, _)| {
            *d == 1 && matches!(k.as_str(), "name" | "appid" | "installdir" | "stateflags")
        })
        .map(|(_, k, v)| (k, v))
        .collect();
    if fields.get("appid")? != id || fields.get("stateflags")?.parse::<u32>().ok()? & 4 == 0 {
        return None;
    }
    let leaf = fields.get("installdir")?;
    if leaf.contains(['/', '\\', ':'])
        || !matches!(
            Path::new(leaf).components().next(),
            Some(Component::Normal(_))
        )
    {
        return None;
    }
    let dir = common.join(leaf);
    if !folder(&dir) {
        return None;
    }
    Some(Install {
        title: title(fields.get("name")?)?,
        store: "Steam",
        identity: Identity::Steam(app),
        folder: dir,
        executable: None,
        cover: art(cache, id),
        icon: steam_icon(cache, id),
    })
}
impl Results {
    fn steam(&mut self, root: &Path) {
        let apps = root.join("steamapps");
        if !folder(&apps) {
            return;
        }
        let mut libraries = BTreeSet::from([apps.clone()]);
        if let Some(data) = read(&apps.join("libraryfolders.vdf")) {
            for (depth, k, v) in kv(&data) {
                if (depth == 2 && k == "path") || (depth == 1 && k.parse::<u16>().is_ok()) {
                    libraries.insert(PathBuf::from(v).join("steamapps"));
                }
            }
        }
        let cache = root.join("appcache/librarycache");
        for dir in libraries.into_iter().take(32).filter(|p| folder(p)) {
            let common = dir.join("common");
            for file in files(&dir) {
                if self.games.len() >= MAX_GAMES {
                    self.truncated = true;
                    return;
                }
                if let Some(game) = manifest(&file, &common, &cache) {
                    self.games.push(game);
                }
            }
        }
    }

    #[cfg(any(windows, target_os = "macos", test))]
    fn epic(&mut self, dir: &Path) {
        if !folder(dir) {
            return;
        }
        for file in files(dir) {
            if self.games.len() >= MAX_GAMES {
                self.truncated = true;
                return;
            }
            if file.extension().is_some_and(|ext| ext == "item")
                && let Some(s) = read(&file)
                && let Some(game) = epic_manifest(&s)
            {
                self.games.push(game);
            }
        }
    }
    fn finish(&mut self) {
        let location = |g: &Install| {
            let path = g.executable.as_ref().unwrap_or(&g.folder).to_string_lossy();
            if cfg!(windows) {
                path.replace('/', "\\").to_ascii_lowercase()
            } else {
                path.into_owned()
            }
        };
        // Different titles under one wrapper are separate folder choices.
        // Re-reading the same listing alone must not make it ambiguous.
        let mut listings = BTreeMap::<_, BTreeSet<_>>::new();
        for game in self
            .games
            .iter()
            .filter(|g| g.store == EPIC && g.executable.is_some())
        {
            listings
                .entry(location(game))
                .or_default()
                .insert(game.title.clone());
        }
        // Duplicate records from different library roots prefer a local
        // image, without turning a shared launcher into an executable.
        self.games.sort_by_key(|game| {
            (
                !matches!(game.identity, Identity::Riot(_)),
                game.cover.is_none(),
                game.icon.is_none(),
            )
        });
        let mut seen = BTreeSet::new();
        self.games.retain_mut(|g| {
            if g.store == EPIC
                && listings
                    .get(&location(g))
                    .is_some_and(|titles| titles.len() > 1)
            {
                g.executable = None;
            }
            let manual = (g.store == EPIC && g.executable.is_none()).then(|| g.title.clone());
            seen.insert((location(g), g.identity.clone(), manual))
        });
        // Only merge cross-store program records with both the same
        // resolved path and title. Different titles sharing a wrapper and
        // package/app IDs remain independent choices.
        let mut programs = BTreeSet::new();
        self.games.retain(|game| {
            game.executable.is_none()
                || matches!(&game.identity, Identity::Windows(_) | Identity::Steam(_))
                || programs.insert((location(game), game.title.to_lowercase()))
        });
        self.games.sort_by_cached_key(|i| {
            (
                i.title.to_lowercase(),
                i.store,
                i.folder.clone(),
                i.executable.clone(),
                i.identity.clone(),
            )
        });
    }
}
#[cfg(any(windows, target_os = "macos", test))]
fn epic_manifest(s: &str) -> Option<Install> {
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "PascalCase")]
    struct Epic {
        display_name: String,
        install_location: PathBuf,
        launch_executable: PathBuf,
        #[serde(default, rename = "bIsIncompleteInstall")]
        incomplete: bool,
    }
    let item: Epic = serde_json::from_str(s.trim_start_matches('\u{feff}')).ok()?;
    let dir = item.install_location;
    let exe = item.launch_executable;
    if item.incomplete
        || !exe.components().all(|p| matches!(p, Component::Normal(_)))
        || exe.as_os_str().is_empty()
        || !folder(&dir)
    {
        return None;
    }
    let file = dir.join(exe);
    #[cfg(target_os = "macos")]
    let file = if file
        .extension()
        .is_some_and(|v| v.eq_ignore_ascii_case("app"))
    {
        bundle::binary(&file)?
    } else {
        file
    };
    if !clean(&file) || !folder(file.parent()?) || !ordinary(&file) || !file.is_file() {
        return None;
    }
    let stem = file.file_stem()?.to_str()?.to_ascii_lowercase();
    Some(Install {
        title: title(&item.display_name)?,
        store: EPIC,
        identity: Identity::Program,
        folder: dir,
        executable: (!helper(&stem)).then_some(file),
        cover: None,
        icon: None,
    })
}
#[cfg(windows)]
fn steam_install() -> Option<PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_SZ, RegGetValueW};
    let mut data = [0u16; 4096];
    let mut bytes = std::mem::size_of_val(&data) as u32;
    // SAFETY: these are NUL-terminated registry names. The output buffer
    // remains alive for the entire call, and its size is measured in bytes.
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            windows_sys::core::w!("Software\\Valve\\Steam"),
            windows_sys::core::w!("SteamPath"),
            RRF_RT_REG_SZ,
            std::ptr::null_mut(),
            data.as_mut_ptr().cast(),
            &mut bytes,
        )
    };
    if status != 0 {
        return None;
    }
    let n = data.iter().position(|c| *c == 0)?;
    Some(std::ffi::OsString::from_wide(&data[..n]).into())
}
/// Automatic discovery excludes ordinary registered Windows applications.
/// The explicit picker can still find them. A GDK manifest is a local game
/// declaration; ordinary app packages cannot be classified by their name.
pub fn discover_games() -> Results {
    let mut results = discover();
    results.games.retain(automatic_game);
    results
}

fn automatic_game(game: &Install) -> bool {
    if !matches!(&game.identity, Identity::Windows(_)) {
        return true;
    }
    let manifest = game.folder.join("MicrosoftGame.config");
    ordinary(&manifest) && manifest.is_file()
}

/// Explicit Add Games & Programs picker. Keep ordinary applications out of
/// automatic gallery discovery.
pub fn discover_picker() -> Results {
    let mut results = discover();
    programs::scan(&mut results);
    programs::prune_companions(&mut results);
    results.finish();
    results.game_packages = results
        .games
        .iter()
        .filter(|g| matches!(&g.identity, Identity::Windows(_)) && automatic_game(g))
        .map(Install::discovery_id)
        .collect();
    results
}

pub fn is_program(game: &Install) -> bool {
    game.store == "Applications"
        || matches!(
            &game.identity,
            Identity::Windows(_) | Identity::Steam(431960 | 227260 | 993090)
        )
}

pub fn discover() -> Results {
    let mut results = Results::default();
    #[cfg(windows)]
    {
        if let Some(steam) = steam_install()
            .or_else(|| env::var_os("ProgramFiles(x86)").map(|p| PathBuf::from(p).join("Steam")))
        {
            results.steam(&steam);
        }
        if let Some(data) = env::var_os("ProgramData") {
            let data = PathBuf::from(data);
            results.epic(&data.join("Epic/EpicGamesLauncher/Data/Manifests"));
            riot::scan(&mut results, &data.join("Riot Games"));
        }
        gog::scan(&mut results);
        if results.games.len() < MAX_GAMES {
            results.windows_unavailable = package::scan(&mut results).is_err();
        }
    }
    #[cfg(target_os = "linux")]
    if let Some(home) = env::var_os("HOME").map(PathBuf::from) {
        for dir in [
            ".local/share/Steam",
            ".var/app/com.valvesoftware.Steam/.local/share/Steam",
            ".steam/steam",
        ] {
            results.steam(&home.join(dir));
        }
        linux::scan(&mut results, &home);
    }
    #[cfg(target_os = "macos")]
    {
        if let Some(home) = env::var_os("HOME").map(PathBuf::from) {
            results.steam(&home.join("Library/Application Support/Steam"));
        }
        results.epic(Path::new(
            "/Users/Shared/Epic Games/EpicGamesLauncher/Data/Manifests",
        ));
    }
    results.finish();
    results
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::Result;
    pub(super) fn temp() -> Result<(tempfile::TempDir, PathBuf)> {
        let d = tempfile::tempdir()?;
        #[cfg(windows)]
        let p = d.path().to_owned();
        #[cfg(not(windows))]
        let p = d.path().canonicalize()?;
        Ok((d, p))
    }
    #[test]
    fn scan_uses_installed_games_and_their_local_art_across_libraries() -> Result<()> {
        let (_d, root) = temp()?;
        let apps = root.join("steamapps");
        let other = root.join("Library B");
        let library = other.join("steamapps");
        let cache = root.join("appcache/librarycache/55/hash");
        fs::create_dir_all(&apps)?;
        fs::create_dir_all(&cache)?;
        fs::create_dir_all(library.join("common/Demo"))?;
        fs::write(
            apps.join("libraryfolders.vdf"),
            format!(
                "\"libraryfolders\"\n{{\n\"1\"\n{{\n\"path\" {}\n}}\n}}",
                serde_json::to_string(&other)?
            ),
        )?;
        let metadata = r#""AppState"
{
    "appid" "55"
    "name" "Demo \"β\""
    "StateFlags" "6"
    "installdir" "Demo"
    "nested"
    {
        "name" "Not a title"
    }
}"#;
        let path = library.join("appmanifest_55.acf");
        fs::write(&path, metadata)?;
        fs::write(cache.join("library_header.jpg"), b"")?;
        fs::write(cache.join("icon.jpg"), b"")?;
        let mut r = Results::default();
        r.steam(&root);
        r.steam(&root);
        #[cfg(windows)]
        {
            let mut same = Install {
                title: "Alternate path".into(),
                store: "Steam",
                identity: Identity::Steam(55),
                folder: r.games[0].folder.clone(),
                executable: None,
                cover: None,
                icon: None,
            };
            let path = same
                .folder
                .to_string_lossy()
                .replace('\\', "/")
                .to_ascii_lowercase();
            same.folder = path.into();
            assert!(crate::programs::same_path(&r.games[0].folder, &same.folder));
            r.games.push(same);
        }
        r.finish();
        assert_eq!(r.games.len(), 1);
        let g = &r.games[0];
        assert_eq!(g.title, "Demo \"β\"");
        assert_eq!(g.folder, library.join("common/Demo"));
        assert_eq!(
            g.cover.as_deref(),
            Some(cache.join("library_header.jpg").as_path())
        );
        assert_eq!(g.icon, Some(cache.join("icon.jpg")));
        for m in [
            metadata.replace("\"6\"", "\"1\""),
            metadata.replace("55", "5"),
            metadata.replace("\"Demo\"", "\"..\""),
        ] {
            fs::write(&path, m)?;
            assert!(manifest(&path, &library.join("common"), &cache).is_none());
        }
        Ok(())
    }
    #[test]
    fn two_steam_titles_and_two_programs_in_one_folder_remain_distinct() -> Result<()> {
        let (_d, root) = temp()?;
        let apps = root.join("steamapps");
        let dir = apps.join("common/Shared");
        fs::create_dir_all(&dir)?;
        for id in [11, 12] {
            let manifest = format!(
                r#""AppState"
{{
    "appid" "{id}"
    "name" "Collection"
    "StateFlags" "4"
    "installdir" "Shared"
}}"#
            );
            fs::write(apps.join(format!("appmanifest_{id}.acf")), manifest)?;
        }
        for exe in ["one.exe", "two.exe"] {
            fs::write(dir.join(exe), b"MZfixture")?;
            let item = serde_json::json!({
                "DisplayName":"Collection","InstallLocation":dir,"LaunchExecutable":exe
            });
            fs::write(root.join(format!("{exe}.item")), item.to_string())?;
        }
        let mut results = Results::default();
        for _ in 0..2 {
            results.steam(&root);
            results.epic(&root);
        }
        results.finish();
        let games = results.games;
        assert_eq!(games.len(), 4);
        assert_eq!(games[0].executable, Some(dir.join("one.exe")));
        assert_eq!(games[1].executable, Some(dir.join("two.exe")));
        assert_eq!(games[2].identity, Identity::Steam(11));
        assert_eq!(games[3].identity, Identity::Steam(12));
        assert!(games[2..].iter().all(|g| g.executable.is_none()));
        Ok(())
    }

    #[test]
    fn automatic_discovery_deduplicates_same_game_but_excludes_generic_windows_apps() -> Result<()>
    {
        let (_d, root) = temp()?;
        let mut results = Results::default();
        for (store, identity, exe) in [
            ("GOG", Identity::Gog(42), "game.exe"),
            ("Epic Games", Identity::Program, "game.exe"),
            ("Epic Games", Identity::Program, "other.exe"),
        ] {
            results.games.push(Install {
                title: "Game".into(),
                store,
                identity,
                folder: root.clone(),
                executable: Some(root.join(exe)),
                cover: None,
                icon: None,
            });
        }
        results.finish();
        assert_eq!(results.games.len(), 2);
        let mut app = results.games[0].clone();
        app.identity = Identity::Windows(PackageApp {
            aumid: "Fixture_8abcdefgh1234!Game".into(),
            full_name: "Fixture_1.0.0.0_x64__8abcdefgh1234".into(),
        });
        assert!(!automatic_game(&app));
        fs::write(root.join("MicrosoftGame.config"), "<Game/>")?;
        assert!(automatic_game(&app));
        Ok(())
    }

    #[test]
    fn epic_shared_programs_and_helpers_leave_each_title_for_review() -> Result<()> {
        let (_d, root) = temp()?;
        let dir = root.join("Collection");
        fs::create_dir_all(&dir)?;
        for (title, exe) in [
            ("First", "common.exe"),
            ("Second", "common.exe"),
            ("Third", "Launcher.exe"),
            ("Fourth", "Helper.exe"),
            ("Fifth", "main.exe"),
        ] {
            fs::write(dir.join(exe), b"MZfixture")?;
            let item = serde_json::json!({
                "DisplayName":title,"InstallLocation":dir,"LaunchExecutable":exe
            });
            fs::write(root.join(format!("{title}.item")), item.to_string())?;
        }
        let mut results = Results::default();
        results.epic(&root);
        results.epic(&root);
        results.finish();
        assert_eq!(results.games.len(), 5);
        for item in results.games {
            assert_eq!(item.folder, dir);
            assert_eq!(
                item.executable,
                (item.title == "Fifth").then(|| dir.join("main.exe"))
            );
        }
        Ok(())
    }

    #[test]
    fn epic_uses_only_the_relative_program_under_its_game_directory() -> Result<()> {
        let (_d, root) = temp()?;
        let dir = root.join("Game");
        fs::create_dir_all(&dir)?;
        fs::write(dir.join("run.exe"), b"")?;
        fs::write(root.join("other.exe"), b"")?;
        let mut m = serde_json::json!({"DisplayName":"A","InstallLocation":dir,"LaunchExecutable":"run.exe","LaunchCommand":"untrusted"});
        let path = root.join("game.item");
        fs::write(&path, m.to_string())?;
        let mut r = Results::default();
        r.epic(&root);
        assert_eq!(r.games.len(), 1);
        assert_eq!(r.games[0].executable.as_ref(), Some(&dir.join("run.exe")));
        for s in ["../other.exe", "run.exe --arg", ""] {
            m["LaunchExecutable"] = s.into();
            assert!(epic_manifest(&m.to_string()).is_none());
        }
        Ok(())
    }
}
