//! Desktop-wide exceptions for automatic fullscreen Gaming Mode, Smart Polling and audio.
//! Keep raw fullscreen observations available to independent features.
use std::collections::BTreeSet;

pub const MAX_EXCEPTIONS: usize = 128;

/// An application identity can contain '*' (zero or more characters), but
/// never a path. Keep saved names portable across desktop platforms.
fn application_name(input: &str) -> Option<String> {
    let name = input.trim().to_lowercase();
    (!matches!(name.as_str(), "" | "." | ".." | ".exe")
        && !name.chars().all(|c| c == '*')
        && name.encode_utf16().count() <= 255
        && !name.contains(['\\', '/', ':', '?', '"', '<', '>', '|'])
        && !name.chars().any(char::is_control))
    .then_some(name)
}

pub fn valid(names: &BTreeSet<String>) -> bool {
    names.len() <= MAX_EXCEPTIONS
        && names
            .iter()
            .all(|name| application_name(name).as_ref() == Some(name))
}

/// Normalize absolute directory and image paths without walking the disk.
/// Windows uses slash separators and case-insensitive keys, including
/// ordinary and verbatim drive paths. Unix paths remain case-sensitive.
fn path_key(input: &str, windows: bool) -> Option<String> {
    if input.is_empty() || input.len() > 32767 || input.chars().any(char::is_control) {
        return None;
    }
    let input = if windows {
        input.replace('\\', "/").to_lowercase()
    } else {
        input.to_owned()
    };
    let input = input
        .strip_prefix("//?/")
        .filter(|_| windows)
        .unwrap_or(&input);
    let (root, rest) = if windows {
        let bytes = input.as_bytes();
        if bytes.len() < 3 || !bytes[0].is_ascii_alphabetic() || &bytes[1..3] != b":/" {
            return None;
        }
        (&input[..3], &input[3..])
    } else {
        // A saved Windows path cannot become a Unix exclusion.
        (
            "/",
            input.strip_prefix('/').filter(|s| !s.starts_with('/'))?,
        )
    };
    let mut key = root.to_owned();
    for component in rest.split('/').filter(|s| !s.is_empty() && *s != ".") {
        if component == ".." || windows && component.contains([':', '*', '?', '"', '<', '>', '|']) {
            return None;
        }
        if !key.ends_with('/') {
            key.push('/');
        }
        key.push_str(component);
    }
    Some(key)
}

/// Accept a chosen local absolute directory. Store a portable string so
/// preferences copied to another OS can retain inactive foreign paths.
pub fn folder_entry(path: &std::path::Path) -> Option<String> {
    path_key(path.to_str()?, cfg!(windows))
}

pub fn valid_rules(names: &BTreeSet<String>, folders: &BTreeSet<String>) -> bool {
    valid(names)
        && folders.len() <= MAX_EXCEPTIONS - names.len()
        && folders.iter().all(|folder| {
            [false, true]
                .into_iter()
                .any(|windows| path_key(folder, windows).as_ref() == Some(folder))
        })
}

/// Parse the entire editor atomically. The error is a one-based line
/// number, including blank lines. Exact duplicates and folder /* aliases
/// collapse into the same saved rule without touching the filesystem.
pub fn parse_lines(text: &str) -> Result<(BTreeSet<String>, BTreeSet<String>), usize> {
    let mut names = BTreeSet::new();
    let mut folders = BTreeSet::new();
    for (index, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let line_number = index + 1;
        let quoted = line.starts_with('"') && line.ends_with('"') && line.len() >= 2;
        let line = if quoted {
            &line[1..line.len() - 1]
        } else {
            line
        };
        // A trailing separator + '*' is a recursive folder alias. The
        // separator must remain, particularly on a drive root like E:/.
        let windows = line.as_bytes().get(1) == Some(&b':')
            || line.starts_with(r"\\?\")
            || line.starts_with("//?/");
        let folder = if !quoted && (line.ends_with("/*") || windows && line.ends_with(r"\*")) {
            &line[..line.len() - 1]
        } else {
            line
        };
        if windows || folder.starts_with('/') {
            if !quoted && folder.contains('*') {
                return Err(line_number);
            }
            let key = path_key(folder, windows).ok_or(line_number)?;
            folders.insert(key);
        } else {
            let name = application_name(line).ok_or(line_number)?;
            names.insert(name);
        }
        if names.len() + folders.len() > MAX_EXCEPTIONS {
            return Err(line_number);
        }
    }
    Ok((names, folders))
}

/// Reopen existing persisted rules in the text editor. Quoting unusual
/// Unix directory names preserves literal trailing spaces or a final '*'.
pub fn format_rules(names: &BTreeSet<String>, folders: &BTreeSet<String>) -> String {
    names
        .iter()
        .cloned()
        .chain(folders.iter().map(|folder| {
            let display = if path_key(folder, true).is_some() {
                folder.replace('/', "\\")
            } else {
                folder.clone()
            };
            if display.trim() != display || display.contains('*') {
                format!("\"{display}\"")
            } else {
                display
            }
        }))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Glob matching is anchored to the entire application identity. Only '*'
/// has a special meaning, and a pattern never matches a filesystem path.
fn matches_name(name: &str, pattern: &str) -> bool {
    let Some((prefix, remaining)) = pattern.split_once('*') else {
        return name == pattern;
    };
    let Some(name) = name.strip_prefix(prefix) else {
        return false;
    };
    let (middle, suffix) = remaining.rsplit_once('*').unwrap_or(("", remaining));
    let Some(mut name) = name.strip_suffix(suffix) else {
        return false;
    };
    for part in middle.split('*').filter(|part| !part.is_empty()) {
        let Some((_, rest)) = name.split_once(part) else {
            return false;
        };
        name = rest;
    }
    true
}

#[derive(Default)]
struct Exceptions {
    names: BTreeSet<String>,
    folders: BTreeSet<String>,
    return_on_focus_loss: bool,
    policy_revision: u64,
}

static EXCEPTIONS: std::sync::LazyLock<std::sync::RwLock<Exceptions>> =
    std::sync::LazyLock::new(Default::default);

/// Publish only checked, saved desktop preferences, shared by all workers.
pub fn replace(names: &BTreeSet<String>, folders: &BTreeSet<String>, return_on_focus_loss: bool) {
    if valid_rules(names, folders) {
        let native_folders = folders
            .iter()
            .filter(|folder| path_key(folder, cfg!(windows)).is_some())
            .cloned()
            .collect();
        let mut saved = EXCEPTIONS.write().unwrap_or_else(|e| e.into_inner());
        let policy_revision = if saved.return_on_focus_loss != return_on_focus_loss {
            saved.policy_revision.wrapping_add(1)
        } else {
            saved.policy_revision
        };
        *saved = Exceptions {
            names: names.clone(),
            folders: native_folders,
            return_on_focus_loss,
            policy_revision,
        };
    }
}

pub fn has_folders() -> bool {
    !EXCEPTIONS
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .folders
        .is_empty()
}

fn inside(executable: &str, folder: &str) -> bool {
    executable
        .strip_prefix(folder)
        .is_some_and(|rest| !rest.is_empty() && (folder.ends_with('/') || rest.starts_with('/')))
}

fn allows_path(path: Option<&std::path::Path>, folders: &BTreeSet<String>, windows: bool) -> bool {
    folders.is_empty()
        || path
            .and_then(std::path::Path::to_str)
            .and_then(|path| path_key(path, windows))
            .is_some_and(|path| !folders.iter().any(|folder| inside(&path, folder)))
}

fn allows(full: bool, name: &str, exceptions: &BTreeSet<String>) -> bool {
    // When exclusions are enabled, a failed process-name query cannot
    // authorize fullscreen activation. An empty list preserves old behavior.
    full && (exceptions.is_empty()
        || (!name.is_empty() && {
            let name = name.to_lowercase();
            !exceptions
                .iter()
                .any(|pattern| matches_name(&name, pattern))
        }))
}

/// Filter a single observation without changing the raw fullscreen result.
pub fn decision(observation: Option<&super::FullscreenObservation>) -> Option<bool> {
    let observation = observation?;
    Some(observation.full && allowed(&observation.name, observation.executable.as_deref()))
}

fn allowed(name: &str, path: Option<&std::path::Path>) -> bool {
    let exceptions = EXCEPTIONS.read().unwrap_or_else(|e| e.into_inner());
    allows(true, name, &exceptions.names) && allows_path(path, &exceptions.folders, cfg!(windows))
}

#[cfg(windows)]
pub(super) fn session_allowed(name: &str, path: &std::path::Path) -> bool {
    allowed(name, Some(path))
}

/// The saved desktop policy also governs retained device workspaces.
pub fn return_on_focus_loss() -> bool {
    !cfg!(windows)
        || EXCEPTIONS
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .return_on_focus_loss
}

/// The revision lets consumers discard held sessions after a policy change.
#[cfg(windows)]
pub fn focus_policy() -> (bool, u64) {
    let saved = EXCEPTIONS.read().unwrap_or_else(|e| e.into_inner());
    (saved.return_on_focus_loss, saved.policy_revision)
}

/// For automatic Gaming Mode, use the same global policy as polling and audio.
/// Keep active() as the raw focus-only gate for unrelated scoped input.
pub fn automatic_active() -> Option<bool> {
    super::polling_active().map(|(full, _)| full)
}

pub fn active() -> Option<bool> {
    decision(super::polling_observation(has_folders()).as_ref())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bulk_exceptions_parse_windows_paths_names_and_wildcards() {
        let input = " Chrome.EXE \r\nsteamwebhelper.exe*\n\nchrome.exe\n";
        let input = format!(
            "{input}{}\n{}\n{}\n{}\n{}",
            r"C:\Program Files (x86)\Steam\*",
            r"E:\*",
            r"D:\SteamLibrary",
            r"c:\program files (x86)\steam",
            "/opt/Media",
        );
        let (names, folders) = parse_lines(&input).unwrap();
        assert_eq!(
            names,
            BTreeSet::from(["chrome.exe".into(), "steamwebhelper.exe*".into()])
        );
        assert_eq!(
            folders,
            BTreeSet::from([
                "c:/program files (x86)/steam".into(),
                "e:/".into(),
                "d:/steamlibrary".into(),
                "/opt/Media".into(),
            ])
        );
        assert!(valid_rules(&names, &folders));
        let windows_folders = folders
            .iter()
            .filter(|folder| path_key(folder, true).is_some())
            .cloned()
            .collect();
        for path in [
            r"E:\Any\Game.exe",
            r"D:\SteamLibrary\bin\Game.exe",
            r"C:\Program Files (x86)\Steam\steam.exe",
        ] {
            assert!(!allows_path(
                Some(std::path::Path::new(path)),
                &windows_folders,
                true,
            ));
        }
        assert!(allows_path(
            Some(std::path::Path::new(r"D:\SteamLibrary2\Game.exe")),
            &windows_folders,
            true,
        ));
        assert_eq!(
            parse_lines(&format_rules(&names, &folders)),
            Ok((names.clone(), folders))
        );
        assert!(!allows(true, "STEAMWEBHELPER.EXE", &names));
        assert!(!allows(true, "steamwebhelper.exe-helper", &names));
        assert!(allows(true, "notsteamwebhelper.exe", &names));
        assert!(matches_name("my-game-helper.exe", "my*game*.exe"));
        assert!(!matches_name("my-game-helper.exe2", "my*game*.exe"));
        assert!(matches_name("player.exe", "*.exe"));
        assert_eq!(parse_lines("chrome.exe\n\nC:relative"), Err(3));
        assert_eq!(parse_lines("chrome.exe\n*"), Err(2));
        assert_eq!(parse_lines(r"C:\Games\*\bin"), Err(1));
        assert_eq!(parse_lines(""), Ok((BTreeSet::new(), BTreeSet::new())));
        let oversized = (0..=MAX_EXCEPTIONS)
            .map(|n| format!("{n}.exe"))
            .collect::<Vec<_>>()
            .join("\n");
        assert_eq!(parse_lines(&oversized), Err(MAX_EXCEPTIONS + 1));
    }

    #[test]
    fn bulk_exceptions_round_trip_literal_unix_folders() {
        let folders = BTreeSet::from(["/opt/*".into(), "/opt/space ".into()]);
        let names = BTreeSet::new();
        assert_eq!(
            parse_lines(&format_rules(&names, &folders)),
            Ok((names, folders))
        );
    }

    #[test]
    fn folder_exceptions_cover_descendants_not_similar_prefixes() {
        let folder = path_key(r"C:\Media\Shows\", true).unwrap();
        assert_eq!(folder, "c:/media/shows");
        assert_eq!(
            path_key(r"\\?\C:\MEDIA\Shows\.", true).as_deref(),
            Some(folder.as_str())
        );
        let folders = BTreeSet::from([folder]);
        for exe in [
            r"C:\Media\Shows\player.exe",
            r"c:\media\shows\bin\player.exe",
        ] {
            assert!(!allows_path(
                Some(std::path::Path::new(exe)),
                &folders,
                true,
            ));
        }
        assert!(allows_path(
            Some(std::path::Path::new(r"C:\Media\Shows2\player.exe")),
            &folders,
            true,
        ));
        assert!(!allows_path(None, &folders, true));
        assert!(!allows_path(
            Some(std::path::Path::new(r"Shows\player.exe")),
            &folders,
            true,
        ));
        assert!(allows_path(None, &BTreeSet::new(), true));
    }

    #[test]
    fn unix_folder_exceptions_preserve_case_and_validate_portable_settings() {
        let folders = BTreeSet::from(["/opt/Media".into()]);
        assert!(!allows_path(
            Some(std::path::Path::new("/opt/Media/bin/player")),
            &folders,
            false,
        ));
        assert!(allows_path(
            Some(std::path::Path::new("/opt/media/bin/player")),
            &folders,
            false,
        ));
        assert!(allows_path(
            Some(std::path::Path::new("/opt/MediaBackup/player")),
            &folders,
            false,
        ));
        assert!(!allows_path(None, &folders, false));
        assert!(inside("/bin/player", "/"));
        assert!(!inside("/opt/Media", "/opt/Media"));
        assert!(valid_rules(
            &BTreeSet::from(["player.exe".into()]),
            &BTreeSet::from(["/opt/Media".into(), "c:/media".into()]),
        ));
        assert!(!valid_rules(
            &BTreeSet::new(),
            &BTreeSet::from(["/opt/../media".into()]),
        ));
        assert!(!valid_rules(
            &BTreeSet::new(),
            &BTreeSet::from(["relative".into()]),
        ));
        assert!(path_key("c:/media", false).is_none());
        assert!(path_key("/opt/media", true).is_none());
        let names = (0..MAX_EXCEPTIONS).map(|n| format!("{n}.exe")).collect();
        assert!(!valid_rules(&names, &folders));
    }

    #[test]
    fn fullscreen_exceptions_accept_native_names_and_portable_settings() {
        for name in [
            "firefox",
            "org.gnome.Totem",
            "Safari",
            "Google Chrome",
            "game.exe",
        ] {
            assert_eq!(application_name(name), Some(name.to_lowercase()));
        }
        for invalid in ["", ".", "..", ".exe", "*", "/usr/bin/vlc", "a/b"] {
            assert_eq!(application_name(invalid), None);
        }
        let names = BTreeSet::from([
            "firefox".to_owned(),
            "org.gnome.totem".to_owned(),
            "safari".to_owned(),
            "google chrome".to_owned(),
            "game.exe".to_owned(),
        ]);
        assert!(valid(&names));
        for name in [
            "Firefox",
            "org.gnome.Totem",
            "Safari",
            "Google Chrome",
            "GAME.EXE",
        ] {
            assert!(!allows(true, name, &names));
        }
        assert!(allows(true, "firefox-esr", &names));
        assert!(allows(true, "game2.exe", &names));
        assert!(!allows(true, "", &names));
    }

    #[test]
    fn fullscreen_exceptions_are_exact_case_insensitive_executables() {
        let exceptions = BTreeSet::from(["chrome.exe".to_owned(), "vlc.exe".to_owned()]);
        assert!(valid(&exceptions));
        assert_eq!(application_name(" Chrome.EXE "), Some("chrome.exe".into()));
        for invalid in ["", ".exe", "*", "a/b.exe", "C:\\a.exe"] {
            assert_eq!(application_name(invalid), None);
        }
        assert!(!valid(&BTreeSet::from(["Chrome.EXE".into()])));
        assert!(!allows(true, "CHROME.EXE", &exceptions));
        assert!(!allows(true, "vlc.exe", &exceptions));
        assert!(allows(true, "chrome-game.exe", &exceptions));
        assert!(!allows(false, "game.exe", &exceptions));
        assert!(!allows(true, "", &exceptions));
        assert!(allows(true, "", &BTreeSet::new()));
        assert!(allows(true, "game.exe", &exceptions));
        let too_many = (0..=MAX_EXCEPTIONS).map(|n| format!("{n}.exe")).collect();
        assert!(!valid(&too_many));
    }
}
