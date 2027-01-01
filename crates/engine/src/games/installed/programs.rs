//! Explicit application discovery from local desktop registration metadata.
//! Never execute a shortcut, desktop command, installer or application.
use super::{Identity, Install, MAX_GAMES, Results, clean, folder, title};
#[cfg(target_os = "linux")]
use std::path::Path;
use std::path::PathBuf;

fn helper(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    name.split(|c: char| !c.is_ascii_alphanumeric())
        .any(|word| {
            matches!(
                word,
                "setup"
                    | "install"
                    | "installer"
                    | "uninstall"
                    | "uninstaller"
                    | "updater"
                    | "redist"
                    | "driver"
                    | "drivers"
                    | "helper"
                    | "bootstrapper"
            )
        })
        || name.starts_with("unins")
        || name.starts_with("vc_redist")
        || name.ends_with("setup")
        || name.ends_with("installer")
        || name.ends_with("uninstall")
}

fn add(results: &mut Results, label: &str, file: PathBuf, icon: Option<PathBuf>) {
    if results.games.len() >= MAX_GAMES {
        results.truncated = true;
        return;
    }
    let Some(label) = title(label) else { return };
    if helper(&label)
        || !clean(&file)
        || file.file_stem().and_then(|n| n.to_str()).is_none_or(helper)
    {
        return;
    }
    let Ok(file) =
        crate::launcher::resolve(&file).and_then(|file| crate::launcher::application(&file))
    else {
        return;
    };
    let Some(parent) = file.parent() else { return };
    // Prefer storefront metadata to generic launcher registrations, including
    // a Steam install whose exact executable has not been selected yet.
    if results.games.iter().any(|g| {
        g.executable
            .as_ref()
            .is_some_and(|p| crate::programs::same_path(p, &file))
            || (g.store != "Applications"
                && file
                    .ancestors()
                    .skip(1)
                    .any(|p| crate::programs::same_path(p, &g.folder)))
    }) {
        return;
    }
    results.games.push(Install {
        title: label,
        store: "Applications",
        identity: Identity::Program,
        folder: parent.to_owned(),
        executable: Some(file),
        cover: None,
        icon,
    });
}

/// Suppress a generic companion registration only when its primary executable
/// was also discovered in the same directory. Standalone launchers remain
/// selectable, and saved/manual associations are not part of this filter.
pub(super) fn prune_companions(results: &mut Results) {
    use std::collections::BTreeSet;
    let paths: Vec<_> = results
        .games
        .iter()
        .filter(|g| g.store == "Applications")
        .filter_map(|g| g.executable.clone())
        .collect();
    let companions: BTreeSet<_> = paths
        .iter()
        .filter(|path| {
            let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
                return false;
            };
            let lower = stem.to_ascii_lowercase();
            let primary = ["launcher", "helper", "updater", "bootstrapper"]
                .into_iter()
                .find_map(|suffix| lower.strip_suffix(suffix))
                .map(|name| stem[..name.len()].trim_end_matches([' ', '-', '_', '.']))
                .filter(|name| !name.is_empty());
            primary.is_some_and(|primary| {
                paths.iter().any(|other| {
                    *path != other
                        && path
                            .parent()
                            .zip(other.parent())
                            .is_some_and(|(a, b)| crate::programs::same_path(a, b))
                        && other
                            .file_stem()
                            .and_then(|name| name.to_str())
                            .is_some_and(|name| {
                                if cfg!(windows) {
                                    name.eq_ignore_ascii_case(primary)
                                } else {
                                    name == primary
                                }
                            })
                        && path.extension() == other.extension()
                })
            })
        })
        .cloned()
        .collect();
    results.games.retain(|g| {
        g.store != "Applications"
            || g.executable
                .as_ref()
                .is_none_or(|path| !companions.contains(path))
    });
}

#[cfg(windows)]
pub(super) fn scan(results: &mut Results) {
    use super::{env, files, ordinary};
    let mut dirs: Vec<_> = ["APPDATA", "ProgramData"]
        .into_iter()
        .filter_map(env::var_os)
        .map(|p| PathBuf::from(p).join("Microsoft/Windows/Start Menu/Programs"))
        .map(|p| (p, 0))
        .collect();
    let mut visited = 0;
    while let Some((dir, depth)) = dirs.pop() {
        if visited >= 8192 || results.games.len() >= MAX_GAMES {
            results.truncated = true;
            break;
        }
        if !folder(&dir) {
            continue;
        }
        for entry in files(&dir) {
            visited += 1;
            if visited >= 8192 || results.games.len() >= MAX_GAMES {
                results.truncated = true;
                break;
            }
            if !ordinary(&entry) {
                continue;
            }
            if entry.is_dir() && depth < 5 {
                dirs.push((entry, depth + 1));
            } else if entry
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("lnk"))
                && let Some(label) = entry.file_stem().and_then(|n| n.to_str())
                && !helper(label)
                && let Ok(file) = crate::launcher::inspect_shortcut(&entry)
            {
                add(results, label, file, None);
            }
        }
    }
    app_paths(results);
}

#[cfg(windows)]
fn app_paths(results: &mut Results) {
    use std::{os::windows::ffi::OsStringExt, ptr};
    use windows_sys::Win32::System::Registry::*;
    for hive in [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE] {
        for view in [KEY_WOW64_32KEY, KEY_WOW64_64KEY] {
            let mut key = ptr::null_mut();
            // SAFETY: read-only key, NUL-terminated constant; closed below.
            if unsafe {
                RegOpenKeyExW(
                    hive,
                    windows_sys::core::w!(
                        "SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\App Paths"
                    ),
                    0,
                    KEY_READ | view,
                    &mut key,
                )
            } != 0
            {
                continue;
            }
            for index in 0..2048 {
                if results.games.len() >= MAX_GAMES {
                    results.truncated = true;
                    break;
                }
                let mut name = [0u16; 256];
                let mut length = name.len() as u32;
                // SAFETY: lengths describe the actual output buffers.
                if unsafe {
                    RegEnumKeyExW(
                        key,
                        index,
                        name.as_mut_ptr(),
                        &mut length,
                        ptr::null_mut(),
                        ptr::null_mut(),
                        ptr::null_mut(),
                        ptr::null_mut(),
                    )
                } != 0
                {
                    break;
                }
                let mut data = [0u16; 4096];
                let mut bytes = std::mem::size_of_val(&data) as u32;
                // SAFETY: default REG_SZ value only; no expansion or command parsing.
                if unsafe {
                    RegGetValueW(
                        key,
                        name.as_ptr(),
                        ptr::null(),
                        RRF_RT_REG_SZ,
                        ptr::null_mut(),
                        data.as_mut_ptr().cast(),
                        &mut bytes,
                    )
                } != 0
                {
                    continue;
                }
                let Some(end) = data.iter().position(|n| *n == 0) else {
                    continue;
                };
                let file = PathBuf::from(std::ffi::OsString::from_wide(&data[..end]));
                let Some(name) = name.get(..length as usize) else {
                    continue;
                };
                let candidate = PathBuf::from(std::ffi::OsString::from_wide(name));
                if let Some(label) = candidate.file_stem().and_then(|n| n.to_str()) {
                    add(results, label, file, None);
                }
            }
            // SAFETY: successful read-only open above.
            unsafe { RegCloseKey(key) };
        }
    }
}

#[cfg(any(test, target_os = "linux"))]
fn desktop_entry(data: &str) -> Option<(&str, &str, Option<&str>)> {
    let (mut name, mut exec, mut icon) = (None, None, None);
    let mut active = false;
    let mut application = false;
    for line in data.lines().map(str::trim) {
        if line.starts_with('[') {
            if active {
                break;
            }
            active = line == "[Desktop Entry]";
        } else if active && let Some((key, value)) = line.split_once('=') {
            match key {
                "Type" => application = value == "Application",
                "Hidden" | "NoDisplay" | "Terminal" if value == "true" => return None,
                "Name" => name = Some(value),
                "Exec" => exec = Some(value),
                "Icon" => icon = Some(value),
                _ => (),
            }
        }
    }
    if !application {
        return None;
    }
    let command = exec?;
    // Only parse the first literal executable. No shell syntax, variables,
    // escapes, URI handlers or wrappers. Never expand or execute arguments.
    let binary = if let Some(quoted) = command.strip_prefix('"') {
        let (file, rest) = quoted.split_once('"')?;
        if !rest.is_empty() && !rest.starts_with(char::is_whitespace) {
            return None;
        }
        file
    } else {
        command.split_whitespace().next()?
    };
    if binary.is_empty()
        || binary.contains(['$', '%', '\\', '\"', '\'', ';', '|', '&', '<', '>', '`'])
        || matches!(
            binary.rsplit('/').next()?,
            "env"
                | "sh"
                | "bash"
                | "zsh"
                | "fish"
                | "flatpak"
                | "snap"
                | "wine"
                | "wine64"
                | "python"
                | "python3"
                | "xdg-open"
        )
    {
        return None;
    }
    Some((name?, binary, icon))
}

#[cfg(target_os = "linux")]
pub(super) fn scan(results: &mut Results) {
    use super::{env, files, ordinary, read};
    let home = env::var_os("HOME").map(PathBuf::from);
    let mut roots: Vec<_> = env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| home.as_ref().map(|p| p.join(".local/share")))
        .into_iter()
        .collect();
    roots.extend(env::split_paths(
        &env::var_os("XDG_DATA_DIRS").unwrap_or_else(|| "/usr/local/share:/usr/share".into()),
    ));
    let mut seen = std::collections::BTreeSet::new();
    let mut visited = 0;
    for root in roots.into_iter().take(32).filter(|p| clean(p)) {
        let dir = root.join("applications");
        if !folder(&dir) {
            continue;
        }
        for entry in files(&dir) {
            visited += 1;
            if visited >= 8192 || results.games.len() >= MAX_GAMES {
                results.truncated = true;
                return;
            }
            if !entry.extension().is_some_and(|e| e == "desktop")
                || !seen.insert(entry.file_name().map(ToOwned::to_owned))
            {
                continue;
            }
            let Some(data) = read(&entry) else { continue };
            let Some((label, binary, icon)) = desktop_entry(&data) else {
                continue;
            };
            let path = Path::new(binary);
            let file = if path.is_absolute() {
                Some(path.to_owned())
            } else if path.components().count() == 1 {
                env::var_os("PATH")
                    .into_iter()
                    .flat_map(|p| env::split_paths(&p).collect::<Vec<_>>())
                    .take(64)
                    .filter(|p| clean(p))
                    .map(|p| p.join(path))
                    .find(|p| p.is_file())
            } else {
                None
            };
            let Some(file) = file else { continue };
            let icon = icon.and_then(|name| {
                let p = PathBuf::from(name);
                if clean(&p) && ordinary(&p) && p.is_file() {
                    return Some(p);
                }
                if p.components().count() != 1 {
                    return None;
                }
                [
                    root.clone(),
                    PathBuf::from("/usr/share"),
                    PathBuf::from("/usr/local/share"),
                ]
                .into_iter()
                .flat_map(|base| {
                    [
                        "icons/hicolor/128x128/apps",
                        "icons/hicolor/64x64/apps",
                        "icons/hicolor/48x48/apps",
                        "icons/hicolor/256x256/apps",
                        "pixmaps",
                    ]
                    .into_iter()
                    .map(move |sub| base.join(sub))
                })
                .map(|dir| dir.join(format!("{name}.png")))
                .find(|p| clean(p) && ordinary(p) && p.is_file())
            });
            add(results, label, file, icon);
        }
    }
}

#[cfg(target_os = "macos")]
pub(super) fn scan(results: &mut Results) {
    use super::{bundle, env, files, ordinary};
    let mut dirs = vec![
        (PathBuf::from("/Applications"), 0),
        (PathBuf::from("/System/Applications"), 0),
    ];
    if let Some(home) = env::var_os("HOME") {
        dirs.push((PathBuf::from(home).join("Applications"), 0));
    }
    let mut visited = 0;
    while let Some((dir, depth)) = dirs.pop() {
        if !folder(&dir) {
            continue;
        }
        for app in files(&dir) {
            visited += 1;
            if visited >= 8192 || results.games.len() >= MAX_GAMES {
                results.truncated = true;
                return;
            }
            if !ordinary(&app) || !app.is_dir() {
                continue;
            }
            if app
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("app"))
            {
                if let Some(label) = app.file_stem().and_then(|n| n.to_str())
                    && let Some(file) = bundle::binary(&app)
                {
                    add(results, label, file, bundle::icon(&app));
                }
            } else if depth < 2 {
                dirs.push((app, depth + 1));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn companion_filter_keeps_standalone_launchers_and_other_installations() {
        let mut results = Results::default();
        for file in [
            "Apps/Editor/EditorLauncher.exe",
            "Apps/Editor/Editor.exe",
            "Apps/Other/EditorLauncher.exe",
            "Apps/Steam/SteamLauncher.exe",
        ] {
            let exe = PathBuf::from(file);
            results.games.push(Install {
                title: file.into(),
                store: "Applications",
                identity: Identity::Program,
                folder: exe.parent().unwrap().to_owned(),
                executable: Some(exe),
                cover: None,
                icon: None,
            });
        }
        prune_companions(&mut results);
        assert_eq!(results.games.len(), 3);
        assert!(
            !results
                .games
                .iter()
                .any(|g| g.title == "Apps/Editor/EditorLauncher.exe")
        );
        assert!(
            results
                .games
                .iter()
                .any(|g| g.title == "Apps/Other/EditorLauncher.exe")
        );
        assert!(
            results
                .games
                .iter()
                .any(|g| g.title == "Apps/Steam/SteamLauncher.exe")
        );
    }

    #[test]
    fn installer_and_helper_names_are_not_suggestions() {
        for name in [
            "Game Setup",
            "unins000",
            "Driver Installer",
            "vc_redist.x64",
            "AppHelper setup",
        ] {
            assert!(helper(name), "{name}");
        }
        for name in ["Game", "Visual Studio Code", "Firefox"] {
            assert!(!helper(name), "{name}");
        }
    }

    #[test]
    fn generic_application_registration_does_not_duplicate_a_store_game() -> anyhow::Result<()> {
        let (_dir, root) = super::super::tests::temp()?;
        let file = root.join("editor.exe");
        #[cfg(windows)]
        let magic = b"MZfixture";
        #[cfg(target_os = "linux")]
        let magic = b"\x7fELFfixture";
        #[cfg(target_os = "macos")]
        let magic = b"\xca\xfe\xba\xbefixture";
        std::fs::write(&file, magic)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o700))?;
        }
        let mut results = Results::default();
        add(&mut results, "Editor", file.clone(), None);
        assert_eq!(results.games.len(), 1);
        add(&mut results, "Same executable", file.clone(), None);
        assert_eq!(results.games.len(), 1);
        results.games[0].store = "Steam";
        results.games[0].identity = Identity::Steam(123);
        results.games[0].executable = None;
        add(&mut results, "Editor", file, None);
        assert_eq!(results.games.len(), 1);
        Ok(())
    }

    #[test]
    fn desktop_metadata_never_resolves_shell_or_hidden_entries() {
        let data = "[Desktop Entry]\nType=Application\nName=Editor\nExec=\"/opt/My Editor/editor\" %F\nIcon=editor\n";
        assert_eq!(
            desktop_entry(data),
            Some(("Editor", "/opt/My Editor/editor", Some("editor")))
        );
        for exec in [
            "sh -c evil",
            "env foo=1 editor",
            "flatpak run a",
            "$HOME/editor",
            "wine game.exe",
        ] {
            assert!(
                desktop_entry(&format!(
                    "[Desktop Entry]\nType=Application\nName=Editor\nExec={exec}"
                ))
                .is_none()
            );
        }
        assert!(desktop_entry(&format!("{data}Hidden=true")).is_none());
    }
}
