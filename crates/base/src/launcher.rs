//! Launch actions are approved locally in the shortcut editor. No input
//! comes from a profile import, macro row, URL handler or device string.
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
pub mod properties;
#[cfg(any(unix, test))]
mod reaper;
#[cfg(windows)]
mod shortcut;
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

/// The local integration override belongs to this launch only. In
/// particular, a program opened by a binding must not inherit its token.
pub const API_ENV: [&str; 3] = [
    "UNSYNAPSED_API",
    "UNSYNAPSED_API_PORT",
    "UNSYNAPSED_API_TOKEN",
];

pub fn child_command(program: impl AsRef<std::ffi::OsStr>) -> Command {
    let mut child = Command::new(program);
    for name in API_ENV {
        child.env_remove(name);
    }
    child
}

#[test]
fn launched_programs_drop_only_the_integration_override() {
    use std::ffi::OsStr;
    let mut child = child_command("fixture");
    child.env("LC_ALL", "C");
    let env = child
        .get_envs()
        .collect::<std::collections::BTreeMap<_, _>>();
    for key in [
        "UNSYNAPSED_API",
        "UNSYNAPSED_API_PORT",
        "UNSYNAPSED_API_TOKEN",
    ] {
        assert_eq!(env.get(OsStr::new(key)), Some(&None));
    }
    assert_eq!(env[OsStr::new("LC_ALL")], Some(OsStr::new("C")));
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Launch {
    Program { file: PathBuf, revision: [u8; 32] },
    Website(String),
}
fn website(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("https://") else {
        return false;
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let host = match authority.split_once(':') {
        Some((host, port)) if port.parse::<u16>().is_ok_and(|n| n > 0) => host,
        Some(_) => return false,
        None => authority,
    };
    !host.is_empty()
        && host.len() <= 253
        && host.split('.').all(|s| {
            (1..=63).contains(&s.len())
                && !s.starts_with('-')
                && !s.ends_with('-')
                && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
        && url.len() <= 4096
        && url
            .bytes()
            .all(|b| b.is_ascii_graphic() && !b"\\\"<>".contains(&b))
}

fn local_path(path: &Path) -> bool {
    if !path.is_absolute()
        || path.file_name().is_none()
        || path
            .to_str()
            .is_none_or(|s| s.len() > 4096 || s.chars().any(char::is_control))
    {
        return false;
    }
    #[cfg(windows)]
    {
        use std::path::{Component, Prefix};
        matches!(path.components().next(),Some(Component::Prefix(c)) if matches!(c.kind(),Prefix::Disk(_)))
            && path.components().all(
                |p| !matches!(p,Component::Normal(name) if name.to_string_lossy().contains(':')),
            )
    }
    #[cfg(not(windows))]
    {
        true
    }
}

fn executable_path(path: &Path) -> bool {
    local_path(path)
        && (!cfg!(windows)
            || path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("exe")))
}
pub fn binary(path: &Path) -> Result<PathBuf> {
    #[cfg(target_os = "macos")]
    if path.extension().is_some_and(|e| e == "app") {
        let folder = path.join("Contents/MacOS");
        let mut candidates = fs::read_dir(folder)?
            .flatten()
            .map(|f| f.path())
            .filter(|p| p.is_file());
        let first = candidates.next().context("Choose a Mac application")?;
        ensure!(
            candidates.next().is_none(),
            "Choose the main executable in Contents/MacOS"
        );
        return Ok(first);
    }
    Ok(path.to_owned())
}

/// Inspect a direct local Start menu shortcut without resolving it through
/// the shell, launching it, or granting any shortcut permissions.
#[cfg(windows)]
pub fn inspect_shortcut(path: &Path) -> Result<PathBuf> {
    shortcut::application_path(path)
}

pub fn resolve(path: &Path) -> Result<PathBuf> {
    resolve_local(path, executable_path)
}

fn resolve_local(path: &Path, accepts: impl Fn(&Path) -> bool) -> Result<PathBuf> {
    ensure!(
        accepts(path),
        "Choose the full local path to an application."
    );
    ensure!(crate::storage::local(path), "Choose a local drive.");
    let resolved = fs::canonicalize(path).context("Application not found")?;
    #[cfg(windows)]
    let resolved = resolved
        .to_str()
        .and_then(|s| s.strip_prefix(r"\\?\"))
        .map(PathBuf::from)
        .unwrap_or(resolved);
    ensure!(
        accepts(&resolved) && crate::storage::local(&resolved),
        "Choose a local application"
    );
    Ok(resolved)
}
pub fn application(file: &Path) -> Result<PathBuf> {
    let path = binary(file)?;
    let m = path.symlink_metadata()?;
    ensure!(m.is_file() && m.len() > 4, "Choose a local executable.");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        ensure!(
            m.permissions().mode() & 0o111 != 0,
            "File is not executable"
        );
    }
    let mut magic = [0u8; 4];
    fs::File::open(&path)?.read_exact(&mut magic)?;
    #[cfg(windows)]
    ensure!(&magic[..2] == b"MZ", "Choose an .exe application.");
    #[cfg(target_os = "linux")]
    ensure!(&magic == b"\x7fELF", "Choose an ELF application.");
    #[cfg(target_os = "macos")]
    ensure!(
        matches!(
            u32::from_be_bytes(magic),
            0xcafebabe | 0xcafebabf | 0xcffaedfe | 0xfeedfacf
        ),
        "Choose a Mac application."
    );
    Ok(path)
}
fn revision(file: &Path) -> Result<[u8; 32]> {
    let path = application(file)?;
    ensure!(
        path.metadata()?.len() <= 2 * 1024 * 1024 * 1024,
        "Choose a local executable up to 2 GiB."
    );
    crate::storage::sha256(&path)
}
impl Launch {
    pub fn approve(input: &str, web: bool) -> Result<Self> {
        let input = input.trim();
        if web {
            ensure!(
                website(input),
                "Enter a complete HTTPS address without embedded credentials."
            );
            return Ok(Self::Website(input.to_owned()));
        }
        let path = Path::new(input.trim_matches('"'));
        #[cfg(windows)]
        let file = shortcut::application_path(path)?;
        #[cfg(not(windows))]
        let file = resolve(path)?;
        Ok(Self::Program {
            revision: revision(&file)?,
            file,
        })
    }
    // Preference validation must not open files at startup.
    pub fn valid(&self) -> bool {
        match self {
            Self::Program { file, revision } => executable_path(file) && *revision != [0; 32],
            Self::Website(url) => website(url),
        }
    }
    pub fn display(&self) -> String {
        match self {
            Self::Program { file, .. } => file.display().to_string(),
            Self::Website(url) => url.clone(),
        }
    }
    pub fn label(&self) -> String {
        match self {
            Self::Program { file, .. } => format!(
                "Launch {}",
                file.file_name().unwrap_or_default().to_string_lossy()
            ),
            Self::Website(url) => format!(
                "Open {}",
                url.trim_start_matches("https://")
                    .split(['/', '?', '#'])
                    .next()
                    .unwrap_or_default()
            ),
        }
    }
    fn verify(&self) -> Result<()> {
        ensure!(self.valid(), "Review this shortcut again.");
        if let Self::Program {
            file,
            revision: expected,
        } = self
        {
            ensure!(
                resolve(file)? == *file && revision(file)? == *expected,
                "Application changed. Reselect it in App Shortcuts."
            );
        }
        Ok(())
    }
    pub fn open(&self) -> Result<()> {
        self.open_if(|| true)
    }
    /// A saved shortcut can be revoked while we verify a large executable.
    /// Recheck its approval immediately before handing it to the OS.
    pub fn open_if(&self, still_approved: impl FnOnce() -> bool) -> Result<()> {
        self.verify()?;
        if !still_approved() {
            return Ok(());
        }
        match self {
            Self::Website(url) => open_url(url),
            Self::Program { file, .. } => {
                #[cfg(target_os = "macos")]
                if file.extension().is_some_and(|e| e == "app") {
                    return spawn(child_command("/usr/bin/open").arg(file));
                }
                spawn(
                    child_command(file)
                        .current_dir(file.parent().context("Missing application folder")?),
                )
            }
        }
    }
}
fn spawn(cmd: &mut Command) -> Result<()> {
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(unix)]
    reaper::spawn(cmd)?;
    // Windows closes the process handle on drop. The program keeps running.
    #[cfg(not(unix))]
    drop(cmd.spawn()?);
    Ok(())
}
#[cfg(windows)]
pub fn lighting_settings() -> Result<()> {
    open_url("ms-settings:personalization-lighting")
}
#[cfg(windows)]
fn open_url(url: &str) -> Result<()> {
    use windows_sys::Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL};
    let arg: Vec<u16> = url.encode_utf16().chain([0]).collect();
    let result = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            windows_sys::core::w!("open"),
            arg.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        )
    };
    ensure!(result as isize > 32, "Could not open the link");
    Ok(())
}
#[cfg(not(windows))]
fn open_url(url: &str) -> Result<()> {
    let browser = if cfg!(target_os = "macos") {
        "/usr/bin/open"
    } else {
        "/usr/bin/xdg-open"
    };
    spawn(child_command(browser).arg(url))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn websites_are_separate_from_programs_and_imported_text() {
        for s in [
            "javascript:void(0)",
            "http://example.org",
            "file:///C:/app.exe",
            "https://",
            "https://u@host",
            "https://x y",
            "https://x:0",
            "https://x:65536",
            "https://x\\y",
            "https://x/\"a",
            "https://x\nurl",
        ] {
            assert!(Launch::approve(s, true).is_err(), "{s}");
        }
        let l =
            Launch::approve("https://example.org:443/path?q=hello%20there#detail", true).unwrap();
        assert_eq!(l.label(), "Open example.org:443");
        assert!(l.verify().is_ok());
        assert!(Launch::approve("https://example.org", false).is_err());
    }
    #[test]
    fn no_scripts_arguments_or_silent_file_replacement() -> Result<()> {
        let t = tempfile::tempdir()?;
        let file = t.path().join("viewer.exe");
        fs::write(&file, b"echo test")?;
        assert!(Launch::approve(file.to_str().unwrap(), false).is_err());
        assert!(Launch::approve("viewer.exe --args", false).is_err());
        let mut header = if cfg!(windows) {
            *b"MZxx"
        } else if cfg!(target_os = "macos") {
            [0xcf, 0xfa, 0xed, 0xfe]
        } else {
            *b"\x7fELF"
        };
        fs::write(&file, [&header[..], b"fixture"].concat())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&file, fs::Permissions::from_mode(0o700))?;
        }
        let entry = Launch::approve(file.to_str().unwrap(), false)?;
        entry.verify()?;
        header.reverse();
        fs::write(&file, [&header[..], b"changed"].concat())?;
        assert!(entry.verify().is_err());
        assert!(
            entry
                .open_if(|| panic!("Changed application reached dispatch"))
                .is_err()
        );
        Ok(())
    }
}
