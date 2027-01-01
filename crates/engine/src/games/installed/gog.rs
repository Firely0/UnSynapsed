//! Read GOG's local installation records and game metadata; never run tasks,
//! command lines or installers. A primary file is only an editor suggestion.
use super::{Identity, Install, clean, folder, ordinary, read, title};
#[cfg(windows)]
use super::{MAX_GAMES, Results};
use std::path::{Component, Path, PathBuf};

fn installation(dir: &Path, id: u64) -> Option<Install> {
    if !folder(dir) || id == 0 {
        return None;
    }
    let data = read(&dir.join(format!("goggame-{id}.info")))?;
    let value: serde_json::Value =
        serde_json::from_str(data.trim_start_matches('\u{feff}')).ok()?;
    let game_id = value.get("gameId")?;
    if game_id.as_u64().or_else(|| game_id.as_str()?.parse().ok()) != Some(id) {
        return None;
    }
    let name = title(value.get("name")?.as_str()?)?;
    let executable = value
        .get("playTasks")
        .and_then(serde_json::Value::as_array)
        .and_then(|tasks| {
            let mut primary = tasks.iter().filter(|task| {
                task.get("isPrimary").and_then(serde_json::Value::as_bool) == Some(true)
                    && task.get("type").and_then(serde_json::Value::as_str) == Some("FileTask")
            });
            let path = primary.next()?.get("path")?.as_str()?;
            if primary.next().is_some() {
                return None;
            }
            let relative = PathBuf::from(path.replace('\\', "/"));
            if !relative
                .components()
                .all(|c| matches!(c, Component::Normal(_)))
                || !relative
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
            {
                return None;
            }
            let file = dir.join(relative);
            let stem = file.file_stem()?.to_str()?.to_ascii_lowercase();
            (clean(&file)
                && file.parent().is_some_and(folder)
                && ordinary(&file)
                && file.is_file()
                && !super::helper(&stem)
                && !stem.starts_with("unins")
                && !matches!(stem.as_str(), "setup" | "install" | "installer"))
            .then_some(file)
        });
    let cover = ["jpg", "png"]
        .into_iter()
        .map(|ext| dir.join(format!("goggame-{id}.{ext}")))
        .find(|path| ordinary(path) && path.is_file());
    Some(Install {
        title: name,
        store: "GOG",
        identity: Identity::Gog(id),
        folder: dir.to_owned(),
        executable,
        cover,
        icon: None,
    })
}

#[cfg(windows)]
pub(super) fn scan(results: &mut Results) {
    use std::{os::windows::ffi::OsStringExt, ptr};
    use windows_sys::Win32::System::Registry::*;
    for view in [KEY_WOW64_32KEY, KEY_WOW64_64KEY] {
        let mut key = ptr::null_mut();
        // SAFETY: NUL-terminated constant, read-only handle closed below.
        if unsafe {
            RegOpenKeyExW(
                HKEY_LOCAL_MACHINE,
                windows_sys::core::w!("SOFTWARE\\GOG.com\\Games"),
                0,
                KEY_READ | view,
                &mut key,
            )
        } != 0
        {
            continue;
        }
        for index in 0..8192 {
            if results.games.len() >= MAX_GAMES {
                results.truncated = true;
                break;
            }
            let mut name = [0u16; 256];
            let mut length = name.len() as u32;
            // SAFETY: output buffers are valid for their declared lengths.
            let status = unsafe {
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
            };
            if status != 0 {
                break;
            }
            let Some(name) = name.get(..length as usize + 1) else {
                continue;
            };
            let Ok(id) = String::from_utf16_lossy(&name[..name.len() - 1]).parse::<u64>() else {
                continue;
            };
            let mut data = [0u16; 4096];
            let mut bytes = std::mem::size_of_val(&data) as u32;
            // SAFETY: subkey is NUL-terminated, output capacity is in bytes.
            if unsafe {
                RegGetValueW(
                    key,
                    name.as_ptr(),
                    windows_sys::core::w!("path"),
                    RRF_RT_REG_SZ,
                    ptr::null_mut(),
                    data.as_mut_ptr().cast(),
                    &mut bytes,
                )
            } != 0
            {
                continue;
            }
            let Some(end) = data.iter().position(|&n| n == 0) else {
                continue;
            };
            let dir = PathBuf::from(std::ffi::OsString::from_wide(&data[..end]));
            if let Some(game) = installation(&dir, id) {
                results.games.push(game);
            }
        }
        // SAFETY: key was successfully opened above and is no longer used.
        unsafe { RegCloseKey(key) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::Result;
    use std::fs;

    #[test]
    fn only_a_matching_gog_record_and_one_safe_primary_file_are_used() -> Result<()> {
        let (_temp, dir) = super::super::tests::temp()?;
        fs::write(dir.join("game.exe"), b"fixture")?;
        let path = dir.join("goggame-123.info");
        let mut data = serde_json::json!({
            "gameId": "123",
            "name": "Fixture",
            "playTasks": [{"type": "FileTask", "isPrimary": true, "path": "game.exe"}]
        });
        fs::write(&path, data.to_string())?;
        let game = installation(&dir, 123).unwrap();
        assert_eq!(game.executable, Some(dir.join("game.exe")));
        assert_eq!(game.identity, Identity::Gog(123));
        data["playTasks"][0]["path"] = "../game.exe".into();
        fs::write(&path, data.to_string())?;
        assert!(installation(&dir, 123).unwrap().executable.is_none());
        data["gameId"] = "999".into();
        fs::write(&path, data.to_string())?;
        assert!(installation(&dir, 123).is_none());
        Ok(())
    }
}
