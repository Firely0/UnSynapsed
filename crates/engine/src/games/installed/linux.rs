//! Read only local game metadata. Ignore commands, arguments, URIs and runner
//! hooks. A result preselects the game file for review, never its launcher.
use super::{Install, MAX_GAMES, Results, clean, env, files, folder, ordinary, read, title};
use std::path::{Path, PathBuf};

pub(super) fn scan(results: &mut Results, home: &Path) {
    let xdg = |name, fallback| {
        env::var_os(name)
            .map(PathBuf::from)
            .filter(|p| clean(p))
            .unwrap_or_else(|| home.join(fallback))
    };
    scan_dirs(
        results,
        home,
        &xdg("XDG_CONFIG_HOME", ".config"),
        &xdg("XDG_DATA_HOME", ".local/share"),
    );
}

fn scan_dirs(results: &mut Results, home: &Path, config: &Path, data: &Path) {
    let flatpak = home.join(".var/app");
    let faugus = flatpak.join("io.github.Faugus.faugus-launcher");
    let lutris = flatpak.join("net.lutris.Lutris");
    // Both projects have shipped with game manifests in each XDG location.
    for dir in [
        data.to_owned(),
        config.to_owned(),
        faugus.join("data"),
        faugus.join("config"),
    ] {
        results.faugus(home, &dir.join("faugus-launcher"));
    }
    for (config, data) in [
        (config, data),
        (&lutris.join("config"), &lutris.join("data")),
    ] {
        for dir in [config, data] {
            results.lutris(
                home,
                &dir.join("lutris/games"),
                &data.join("lutris/coverart"),
            );
        }
    }
}

impl Results {
    fn faugus(&mut self, home: &Path, root: &Path) {
        if !folder(root) {
            return;
        }
        let Some(data) = read(&root.join("games.json")) else {
            return;
        };
        let Ok(games) = serde_json::from_str::<Vec<serde_json::Value>>(&data) else {
            return;
        };
        for game in games.into_iter().take(8192) {
            if self.games.len() >= MAX_GAMES {
                self.truncated = true;
                return;
            }
            let field = |key: &str| game.get(key).and_then(|v| v.as_str());
            if let Some(exe) = field("path")
                && let Some(path) = executable(home, exe, None, field("prefix"))
                && let Some(mut item) = installation("Faugus Launcher", field("title"), path)
            {
                item.cover = field("gameid").and_then(|id| cover(&root.join("covers"), id, "png"));
                self.games.push(item);
            }
        }
    }

    fn lutris(&mut self, home: &Path, dir: &Path, covers: &Path) {
        if !folder(dir) {
            return;
        }
        for file in files(dir) {
            if self.games.len() >= MAX_GAMES {
                self.truncated = true;
                return;
            }
            if matches!(
                file.extension().and_then(|ext| ext.to_str()),
                Some("yml" | "yaml")
            ) && let Some(data) = read(&file)
                && let Some(item) = lutris_game(home, &file, covers, &data)
            {
                self.games.push(item);
            }
        }
    }
}

fn cover(dir: &Path, id: &str, extension: &str) -> Option<PathBuf> {
    if id.is_empty() || id.contains('/') {
        return None;
    }
    let file = dir.join(format!("{id}.{extension}"));
    (clean(&file) && folder(dir) && ordinary(&file) && file.is_file()).then_some(file)
}

fn installation(store: &'static str, label: Option<&str>, path: PathBuf) -> Option<Install> {
    let parent = path.parent()?;
    if !clean(&path) || !folder(parent) || !ordinary(&path) || !path.is_file() {
        return None;
    }
    let executable = crate::games::linux::application(&path).ok()?;
    Some(Install {
        store,
        identity: super::Identity::Program,
        title: label
            .and_then(title)
            .or_else(|| title(path.file_stem()?.to_str()?))?,
        folder: parent.to_owned(),
        executable: Some(executable),
        cover: None,
        icon: None,
    })
}

fn executable(
    home: &Path,
    exe: &str,
    working_dir: Option<&str>,
    prefix: Option<&str>,
) -> Option<PathBuf> {
    let expand = |s: &str| {
        ["~/", "$HOME/", "${HOME}/"]
            .into_iter()
            .find_map(|p| s.strip_prefix(p).map(|rest| home.join(rest)))
            .unwrap_or_else(|| PathBuf::from(s))
    };
    if exe.is_empty() || exe.starts_with("//") || exe.contains("://") {
        return None;
    }
    if exe.as_bytes().get(1) == Some(&b':') {
        let windows = exe.replace('\\', "/");
        let (drive, name) = windows.split_once(":/")?;
        if name.starts_with('/') {
            return None;
        }
        return match drive {
            "c" | "C" => Some(expand(prefix?).join("drive_c").join(name)),
            "z" | "Z" => Some(Path::new("/").join(name)),
            _ => None,
        };
    }
    let path = expand(exe);
    if path.is_absolute() {
        return Some(path);
    }
    let base = working_dir.filter(|s| !s.is_empty()).or(prefix)?;
    Some(expand(base).join(path))
}

// Lutris uses PyYAML block mappings. Read just direct scalar fields of
// "game", including quoted paths and long paths wrapped onto deeper lines.
// Do not resolve YAML anchors, tags, merge keys or arbitrary environment data.
fn lutris_game(home: &Path, file: &Path, covers: &Path, data: &str) -> Option<Install> {
    let mut lines = data.lines().peekable();
    lines.find(|s| s.trim_end() == "game:")?;
    let mut indent = None;
    let (mut exe, mut working_dir, mut prefix) = (None, None, None);
    while let Some(line) = lines.next() {
        let text = line.trim_start();
        if text.is_empty() || text.starts_with('#') {
            continue;
        }
        let depth = line.len() - text.len();
        if depth == 0 {
            break;
        }
        if depth != *indent.get_or_insert(depth) {
            continue;
        }
        let Some((key, raw)) = text.split_once(':') else {
            continue;
        };
        let field = match key {
            "exe" => &mut exe,
            "working_dir" => &mut working_dir,
            "prefix" => &mut prefix,
            _ => continue,
        };
        let mut raw = raw.trim().to_owned();
        while let Some(next) = lines.next_if(|s| s.len() - s.trim_start().len() > depth) {
            raw.push(' ');
            raw.push_str(next.trim());
        }
        if field.is_some() {
            return None;
        }
        *field = match raw.as_bytes().first() {
            Some(b'"') => Some(serde_json::from_str::<String>(&raw).ok()?),
            Some(b'\'') => Some(
                raw.strip_prefix('\'')?
                    .strip_suffix('\'')?
                    .replace("''", "'"),
            ),
            Some(b'!' | b'&' | b'*' | b'|' | b'>' | b'{' | b'[') => return None,
            _ if raw.is_empty() || raw == "null" || raw == "~" => None,
            _ => Some(
                raw.split_once(" #")
                    .map_or(raw.as_str(), |(s, _)| s)
                    .trim_end()
                    .to_owned(),
            ),
        };
    }
    let path = executable(home, &exe?, working_dir.as_deref(), prefix.as_deref())?;
    let stem = file.file_stem()?.to_str()?;
    let slug = stem
        .rsplit_once('-')
        .filter(|(_, stamp)| stamp.len() == 10 && stamp.bytes().all(|n| n.is_ascii_digit()))
        .map_or(stem, |(slug, _)| slug);
    let mut game = installation("Lutris", Some(&slug.replace('-', " ")), path)?;
    game.cover = cover(covers, slug, "jpg");
    Some(game)
}

#[cfg(test)]
mod tests;
