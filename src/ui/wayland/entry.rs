//! A portable build can lack a desktop-file ID. Only an explicit click
//! may add or remove this user's hidden entry. Registering the ID on the
//! session bus is separate from approving any shortcut or screen share.
use crate::{hotkeys::wayland::APP_ID, ui::desktop};
use anyhow::{Context as _, Result, ensure};
use std::path::Path;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(super) enum Entry {
    #[default]
    Missing,
    Present,
    Different,
    Failed,
}

impl Entry {
    pub(super) fn update(request: Option<bool>) -> Self {
        if unsynapsed_engine::TEST_SUPPORT {
            return Self::Failed;
        }
        let Some(base) = directories::BaseDirs::new() else {
            return Self::Failed;
        };
        let Ok(exe) = crate::update::launch_path() else {
            return Self::Failed;
        };
        manage(
            base.data_dir(),
            &exe,
            crate::update::launch_argument(),
            request,
        )
        .unwrap_or(Self::Failed)
    }
}

fn manage(
    data: &Path,
    exe: &Path,
    arg: Option<&'static str>,
    request: Option<bool>,
) -> Result<Entry> {
    ensure!(
        data.is_absolute() && exe.is_absolute(),
        "Unsupported executable path"
    );
    let name = exe.to_str().context("Unsupported executable path")?;
    // The desktop entry specification also disallows '=' in the executable.
    ensure!(
        !name.chars().any(|c| c.is_control() || c == '='),
        "Unsupported executable path"
    );
    let command = desktop::desktop_exec(name, arg);
    let entry = format!(
        "[Desktop Entry]\nType=Application\nName=UnSynapsed\nExec={command}\nTerminal=false\nNoDisplay=true\n"
    );
    let path = data.join("applications").join(format!("{APP_ID}.desktop"));
    Ok(match desktop::personal_entry(&path, &entry, request)? {
        Some(true) => Entry::Present,
        Some(false) => Entry::Missing,
        None => Entry::Different,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, os::unix::fs::symlink};

    #[test]
    fn registration_is_reversible_and_never_edits_a_packaged_or_relocated_entry() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        let launcher = Path::new("/home/local user/10%/UnSynapsed.AppImage");
        let set = |op| manage(root, launcher, Some("--appimage-extract-and-run"), op);
        assert_eq!(set(None)?, Entry::Missing);
        assert!(!root.join("applications").exists());
        assert_eq!(set(Some(true))?, Entry::Present);
        let file = root.join("applications/io.github.remesis.UnSynapsed.desktop");
        let id = crate::native_viewport().app_id;
        if crate::foreground::LINUX_SESSION.wayland {
            assert_eq!(
                id.as_deref(),
                file.file_stem().and_then(|name| name.to_str())
            );
        } else {
            assert!(id.is_none());
        }
        let contents = fs::read_to_string(&file)?;
        assert!(contents.contains(
            "Exec=\"/home/local user/10%%/UnSynapsed.AppImage\" --appimage-extract-and-run\n"
        ));
        assert!(contents.contains("\nNoDisplay=true\n"));
        assert!(!root.join("autostart").exists());
        assert_eq!(set(None)?, Entry::Present);
        for op in [None, Some(false), Some(true)] {
            assert_eq!(
                manage(root, Path::new("/new/location"), None, op)?,
                Entry::Different
            );
        }
        assert_eq!(fs::read_to_string(&file)?, contents);
        assert_eq!(set(Some(false))?, Entry::Missing);
        let target = root.join("other");
        fs::write(&target, &contents)?;
        symlink(&target, &file)?;
        assert_eq!(set(Some(false))?, Entry::Different);
        assert_eq!(set(Some(true))?, Entry::Different);
        assert!(file.is_symlink());
        assert_eq!(fs::read_to_string(target)?, contents);
        Ok(())
    }

    #[test]
    fn malformed_launcher_path_and_simulated_desktop_cannot_register() {
        let dir = tempfile::tempdir().unwrap();
        for path in [
            "relative",
            "/x\nExec=should-not-launch",
            "/tab\there",
            "/opt/v=1/app",
        ] {
            assert!(manage(dir.path(), Path::new(path), None, Some(true)).is_err());
        }
        assert!(!dir.path().join("applications").exists());
        assert_eq!(Entry::update(Some(true)), Entry::Failed);
    }
}
