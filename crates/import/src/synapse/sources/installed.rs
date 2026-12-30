use super::{Library, MAX_FILES, directory, entries, extension, vendors};
use std::{
    env,
    ffi::OsStr,
    path::{Component, Path, PathBuf},
};

#[derive(Default)]
struct Sources(Vec<Library>, Vec<String>);

impl Sources {
    fn synapse4(&mut self, root: &Path, mac: bool) {
        if let Some(db) = app_engine(root, mac) {
            let title = if mac {
                "Synapse 4 · macOS"
            } else {
                "Synapse 4"
            };
            self.add(title, vec![db]);
        }
    }

    fn dirs(&mut self, root: &Path) -> Vec<PathBuf> {
        self.scan(root, true, |_| true)
    }

    fn files(&mut self, root: &Path, relative: &str, kinds: &[&str]) -> Vec<PathBuf> {
        folder(root, relative)
            .map(|dir| self.scan(&dir, false, |p| extension(p, kinds)))
            .unwrap_or_default()
    }

    fn scan(&mut self, root: &Path, dirs: bool, accept: impl Fn(&Path) -> bool) -> Vec<PathBuf> {
        match entries(root, dirs, accept) {
            Ok(paths) => paths,
            Err(error) => {
                self.1.push(format!("{}: {error:#}", root.display()));
                Vec::new()
            }
        }
    }

    fn add(&mut self, title: &str, paths: Vec<PathBuf>) {
        if !paths.is_empty() && self.0.len() < 256 && self.0.iter().all(|s| s.paths != paths) {
            self.0.push(Library {
                title: title.to_owned(),
                paths,
            });
        }
    }

    fn first(&mut self, title: &str, root: &Path, names: &[&str]) {
        if let Some(path) = names.iter().find_map(|name| file(root, name)) {
            self.add(title, vec![path]);
        }
    }

    fn accounts(&mut self, root: &Path, title: &str, subdir: &str) {
        let mut n = 0;
        for account in self.dirs(root) {
            let paths = self.files(&account, subdir, &["xml"]);
            if !paths.is_empty() {
                n += 1;
                self.add(&format!("{title} · Account {n}"), paths);
            }
        }
    }

    fn program_data(&mut self, root: &Path, user: Option<&OsStr>) {
        if let Some(accounts) = folder(root, "Razer/Razer Central/Accounts") {
            self.accounts(&accounts, "Synapse 3", "Emily3/Macros");
        }
        if let Some(accounts) = folder(root, "Razer/Synapse/Accounts") {
            self.accounts(&accounts, "Synapse 2", "Macros");
        }
        if let Some(migration) = folder(root, "Razer/Razer Synapse3 Data") {
            for (i, backup) in self.dirs(&migration).into_iter().rev().take(32).enumerate() {
                self.accounts(
                    &backup,
                    &format!("Synapse 3 backup {}", i + 1),
                    "Emily3/Macros",
                );
            }
        }
        self.first(
            "SteelSeries GG",
            root,
            &[
                "SteelSeries/GG/apps/engine/db/database.db",
                "SteelSeries/GG/db/database.db",
            ],
        );
        self.first(
            "SteelSeries Engine 3",
            root,
            &["SteelSeries/SteelSeries Engine 3/db/database.db"],
        );
        self.core_legacy(root, user, "Glorious CORE 1");
    }

    fn core_legacy(&mut self, root: &Path, user: Option<&OsStr>, title: &str) {
        // Do not scan other users' NeDB files in the machine-wide store.
        if let Some(name) = user
            && matches!(Path::new(name).components().next(), Some(Component::Normal(part)) if part == name)
            && let Some(users) = folder(root, "Glorious Core/userdata")
            && let Some(dir) = folder(&users, Path::new(name))
        {
            self.first(title, &dir, &["data/MacroDB.db"]);
        }
    }

    fn logitech(&mut self, root: &Path, mac: bool) {
        let ghub = if mac {
            [
                "lghub/settings.db",
                "LGHUB/settings.db",
                "lghub/settings.json",
                "LGHUB/settings.json",
            ]
        } else {
            [
                "LGHUB/settings.db",
                "LGHUB/settings.json",
                "lghub/settings.db",
                "lghub/settings.json",
            ]
        };
        self.first("Logitech G HUB", root, &ghub);
        let mut profiles = self.files(root, "Logitech/Logitech Gaming Software/profiles", &["xml"]);
        profiles.extend(self.files(
            root,
            "Logitech/G-Series Software/Keyboard/Profiles",
            &["lgp"],
        ));
        if mac {
            profiles.extend(self.files(root, "Logitech/Gaming/profiles", &["xml"]));
            profiles.extend(self.files(root, "Logitech/G-Series Software", &["lgp"]));
        }
        self.add("Logitech Gaming Software", profiles);
        for subdir in [
            "Logitech/Logitech Gaming Software/Logitech Gaming Software/On-Board Profiles",
            "Logitech/Logitech Gaming Software/On-Board Profiles",
        ] {
            if let Some(dir) = folder(root, subdir) {
                let mut data = self.files(&dir, "", &["dat"]);
                for model in self.dirs(&dir) {
                    if data.len() >= MAX_FILES {
                        break;
                    }
                    data.extend(self.files(&model, "", &["dat"]));
                }
                self.add("Logitech Gaming Software · Onboard backups", data);
            }
        }
    }

    fn roaming(&mut self, root: &Path, user: Option<&OsStr>) {
        for (dir, name) in [
            ("Corsair/CUE5", "iCUE 5"),
            ("Corsair/CUE4", "iCUE 4"),
            ("Corsair/CUE", "CUE / iCUE"),
        ] {
            if let Some(cue) = folder(root, dir) {
                let mut data = self.files(&cue, "profiles", &["cueprofiledata", "cueprofile"]);
                for lib in [
                    "actions",
                    "hardware-actions",
                    "headset-actions",
                    "gamepad-actions",
                ] {
                    data.extend(file(&cue, &format!("libraries/{lib}.cuelibrary")));
                }
                self.add(&format!("Corsair {name}"), data);
            }
        }
        let mut legacy = self.files(root, "Corsair/HID/Profiles", &["prf"]);
        legacy.extend(self.files(root, "Corsair/HID/Actions", &["act"]));
        self.add("Corsair HID", legacy);
        self.first(
            "SteelSeries Engine 2",
            root,
            &["SteelSeries/SteelSeries Engine/SS.db"],
        );
        self.first("ROCCAT Swarm", root, &["ROCCAT/SWARM/macro/macro_list.dat"]);
        self.first(
            "Turtle Beach Swarm II",
            root,
            &["Turtle Beach/Swarm II/Macro/macro_list.dat"],
        );
        self.first(
            "Glorious CORE",
            root,
            &["Glorious Core/datastore/Macros.json"],
        );
        self.core_legacy(root, user, "Glorious CORE 2 · Legacy");
        self.first(
            "Glorious CORE · Legacy",
            root,
            &["Glorious Core/data/MacroDB.db"],
        );
    }

    fn mac_shared(&mut self, root: &Path) {
        self.first(
            "SteelSeries GG",
            root,
            &[
                "SteelSeries GG/apps/engine/data/db/database.db",
                "SteelSeries GG/db/database.db",
            ],
        );
        self.first(
            "SteelSeries Engine 3",
            root,
            &["SteelSeries Engine 3/db/database.db"],
        );
    }
}

// Each component below a known application data root must be an actual
// directory. In particular, don't follow a junction in an account folder.
fn folder(root: &Path, relative: impl AsRef<Path>) -> Option<PathBuf> {
    let mut dir = root.to_owned();
    for component in relative.as_ref().components() {
        let Component::Normal(part) = component else {
            return None;
        };
        dir.push(part);
        if !directory(&dir) {
            return None;
        }
    }
    Some(dir)
}

fn file(root: &Path, name: &str) -> Option<PathBuf> {
    let suffix = Path::new(name);
    let path = folder(root, suffix.parent()?)?.join(suffix.file_name()?);
    vendors::regular(&path).then_some(path)
}

// The named database and the dashboard cache are siblings below one
// AppEngine profile. Either may exist without the other.
fn profile_data(root: &Path, mac: bool) -> Option<(PathBuf, &'static Path)> {
    if !root.is_absolute() || !directory(root) {
        return None;
    }
    let relative = Path::new(if mac {
        super::super::MAC_STORE_PATH
    } else {
        super::super::STORE_PATH
    });
    let profile = relative.parent()?.parent()?;
    Some((folder(root, profile)?, relative.strip_prefix(profile).ok()?))
}

pub(in crate::synapse) fn app_engine(root: &Path, mac: bool) -> Option<PathBuf> {
    let (profile, origin) = profile_data(root, mac)?;
    let db = folder(&profile, origin)?;
    super::database_folder(&db).then_some(db)
}

pub(in crate::synapse) fn app_cache(root: &Path, mac: bool) -> Option<PathBuf> {
    let (profile, _) = profile_data(root, mac)?;
    folder(&profile, "Service Worker/CacheStorage")
}

pub fn installed() -> Vec<Library> {
    installed_with_warnings().0
}

pub fn installed_with_warnings() -> (Vec<Library>, Vec<String>) {
    let root = |name| {
        env::var_os(name)
            .map(PathBuf::from)
            .filter(|p| p.is_absolute() && directory(p))
    };
    let mut sources = Sources::default();
    if cfg!(windows) {
        let user = env::var_os("USERNAME");
        if let Some(local) = root("LOCALAPPDATA") {
            sources.synapse4(&local, false);
            sources.logitech(&local, false);
        }
        if let Some(shared) = root("PROGRAMDATA").or_else(|| root("ALLUSERSPROFILE")) {
            sources.program_data(&shared, user.as_deref());
        }
        if let Some(roaming) = root("APPDATA") {
            sources.roaming(&roaming, user.as_deref());
        }
    } else if let Some(home) = root("HOME") {
        if cfg!(target_os = "macos") {
            sources.synapse4(&home, true);
            #[cfg(target_os = "macos")]
            if let Some(db) = super::super::mac_store::installed() {
                sources.add("Synapse 2", vec![db]);
            }
            if let Some(support) = folder(&home, "Library/Application Support") {
                sources.logitech(&support, true);
                sources.roaming(&support, env::var_os("USER").as_deref());
            }
            sources.first("Glorious CORE 1", &home, &["Glorious Core/data/MacroDB.db"]);
            sources.mac_shared(Path::new("/Library/Application Support"));
        }
        if let Some(config) = root("XDG_CONFIG_HOME").or_else(|| folder(&home, ".config")) {
            sources.first(
                "SteelSeries Engine 2",
                &config,
                &["SteelSeries/SteelSeries Engine/Database/SS.db"],
            );
        }
    }
    sources.0.sort_by(|a, b| a.title.cmp(&b.title));
    (sources.0, sources.1)
}

#[cfg(test)]
mod tests;
