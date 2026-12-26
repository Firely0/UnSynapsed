//! Optional Wayland ScreenCast v4 display choice. The marker is private to
//! this installation, outside profiles, scenes and exports. It never contains
//! a session handle, PipeWire node, display name or screen content.
mod storage;
use anyhow::{Result, anyhow, ensure};
use ring::rand::{SecureRandom, SystemRandom};
use std::{
    ffi::{CStr, CString},
    fs::File,
    io::{self, Read, Seek, Write},
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::{
            ffi::OsStrExt,
            fs::{MetadataExt, PermissionsExt},
        },
    },
    path::{Component, Path, PathBuf},
    sync::{Mutex, MutexGuard},
};

const FILE: &CStr = c".ambient-portal";
const READ: &str = "Could not read the saved Wayland display choice.";
const CHANGE: &str = "Could not change the saved Wayland display choice.";
const LIMIT: usize = 4096;
const MAGIC: &[u8; 4] = b"USW1";
type Generation = [u8; 16];
const HEADER: usize = MAGIC.len() + size_of::<Generation>() + 2;

/// Read the opt-in flag only. A saved restore token is read only by Start.
pub fn remember_display() -> Result<bool> {
    if crate::TEST_SUPPORT || !crate::foreground::LINUX_SESSION.wayland {
        return Ok(false);
    }
    storage::setting(None, |revoked, _| {
        let enabled = enabled(&crate::storage::directory()?)?;
        // A failed Forget still needs cleanup before the user can opt back in.
        ensure!(!enabled || !revoked, READ);
        Ok(enabled)
    })
    .ok_or_else(|| anyhow!(READ))
}

/// Affect subsequent explicit starts. Disabling also forgets the old token
/// and invalidates any pending grant. Existing live sessions still use Stop.
pub fn set_remember_display(remember: bool) -> Result<()> {
    ensure!(
        !crate::TEST_SUPPORT && crate::foreground::LINUX_SESSION.wayland,
        CHANGE
    );
    storage::setting(Some(remember), move |revoked, current| {
        set_if(&crate::storage::directory()?, remember, revoked, current)
    })
    .ok_or_else(|| anyhow!(CHANGE))
}

fn generation() -> Result<Generation> {
    let mut value = [0; 16];
    SystemRandom::new()
        .fill(&mut value)
        .map_err(|_| anyhow!(CHANGE))?;
    Ok(value)
}

fn valid(value: &str) -> bool {
    value.len() <= LIMIT && !value.trim().is_empty() && !value.chars().any(char::is_control)
}

// Pin each path component by descriptor. Refuse links at any depth, including
// a redirected configuration folder. Opening an unexpected FIFO must not wait.
fn open_at(parent: &File, name: &CStr, flags: i32) -> io::Result<File> {
    let flags = flags | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC | libc::O_NOCTTY;
    // SAFETY: name is terminated, parent stays live, and any newly created
    // regular file is private from the first instant it exists.
    let fd = unsafe {
        libc::openat(
            parent.as_raw_fd(),
            name.as_ptr(),
            flags,
            0o600 as libc::mode_t,
        )
    };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: successful openat transfers sole ownership of the descriptor.
    Ok(unsafe { File::from_raw_fd(fd) })
}

// Serialize short local operations. The directory lock also coordinates
// other instances across Forget / re-enable without a persistent lock file.
static ACCESS: Mutex<()> = Mutex::new(());
struct Folder {
    dir: File,
    _access: MutexGuard<'static, ()>,
}

impl Folder {
    fn open(path: &Path, create: bool) -> Result<Option<Self>> {
        let access = ACCESS.lock().map_err(|_| anyhow!(CHANGE))?;
        let mut components = path.components();
        ensure!(components.next() == Some(Component::RootDir), READ);
        let mut dir = File::open("/")?;
        for component in components {
            let Component::Normal(name) = component else {
                return Err(anyhow!(READ));
            };
            let name = CString::new(name.as_bytes())?;
            let child = || open_at(&dir, &name, libc::O_RDONLY | libc::O_DIRECTORY);
            dir = match child() {
                Ok(directory) => directory,
                Err(e) if e.kind() == io::ErrorKind::NotFound => {
                    if !create {
                        return Ok(None);
                    }
                    // SAFETY: create only this single component under the held directory.
                    if unsafe { libc::mkdirat(dir.as_raw_fd(), name.as_ptr(), 0o700) } != 0 {
                        let error = io::Error::last_os_error();
                        if error.kind() != io::ErrorKind::AlreadyExists {
                            return Err(error.into());
                        }
                    }
                    child()?
                }
                Err(e) => return Err(e.into()),
            };
        }
        // SAFETY: geteuid takes no arguments and cannot fail.
        ensure!(dir.metadata()?.uid() == unsafe { libc::geteuid() }, READ);
        dir.try_lock()?;
        Ok(Some(Self {
            dir,
            _access: access,
        }))
    }

    fn record(&self, flags: i32) -> Result<Option<File>> {
        let file = match open_at(&self.dir, FILE, flags) {
            Ok(file) => file,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        let meta = file.metadata()?;
        // SAFETY: geteuid takes no arguments and cannot fail.
        ensure!(
            meta.is_file() && meta.nlink() == 1 && meta.uid() == unsafe { libc::geteuid() },
            READ
        );
        Ok(Some(file))
    }

    fn remove(&self, file: &File) -> Result<()> {
        let Some(entry) = self.record(libc::O_PATH)? else {
            return Ok(());
        };
        let saved = file.metadata()?;
        let now = entry.metadata()?;
        ensure!(saved.dev() == now.dev() && saved.ino() == now.ino(), CHANGE);
        // SAFETY: remove only the checked directory entry under our lock.
        if unsafe { libc::unlinkat(self.dir.as_raw_fd(), FILE.as_ptr(), 0) } != 0 {
            return Err(io::Error::last_os_error().into());
        }
        self.dir.sync_all()?;
        Ok(())
    }
}

// A fixed header makes it possible to check the preference without loading
// any token. Reject truncated writes, oversized records and extra data.
fn header(file: &mut File) -> Result<(Generation, usize)> {
    let meta = file.metadata()?;
    ensure!(meta.mode() & 0o7777 == 0o600, READ);
    let mut magic = [0; MAGIC.len()];
    let mut nonce = Generation::default();
    let mut len = [0; 2];
    file.read_exact(&mut magic)?;
    file.read_exact(&mut nonce)?;
    file.read_exact(&mut len)?;
    let len = usize::from(u16::from_le_bytes(len));
    ensure!(
        magic == *MAGIC && len <= LIMIT && meta.len() == (HEADER + len) as u64,
        READ
    );
    Ok((nonce, len))
}

fn write(
    file: &mut File,
    nonce: Generation,
    token: &str,
    current: &dyn Fn() -> bool,
) -> Result<()> {
    ensure!(token.is_empty() || valid(token), CHANGE);
    ensure!(file.metadata()?.mode() & 0o7777 == 0o600, CHANGE);
    file.rewind()?;
    // If directory lookup, locking or reading stalled, abandon the edit
    // before truncating anything. An in-flight syscall cannot be recalled.
    ensure!(current(), CHANGE);
    file.set_len(0)?;
    file.write_all(MAGIC)?;
    file.write_all(&nonce)?;
    file.write_all(&(token.len() as u16).to_le_bytes())?;
    file.write_all(token.as_bytes())?;
    file.sync_all()?;
    Ok(())
}

fn enabled(path: &Path) -> Result<bool> {
    let Some(folder) = Folder::open(path, false)? else {
        return Ok(false);
    };
    let Some(mut file) = folder.record(libc::O_RDONLY)? else {
        return Ok(false);
    };
    header(&mut file)?;
    Ok(true)
}

#[cfg(test)]
fn set(path: &Path, remember: bool) -> Result<()> {
    set_if(path, remember, false, &|| true)
}

fn set_if(path: &Path, remember: bool, revoked: bool, current: &dyn Fn() -> bool) -> Result<()> {
    ensure!(current(), CHANGE);
    let Some(folder) = Folder::open(path, remember)? else {
        return Ok(());
    };
    ensure!(current(), CHANGE);
    let flags = if remember {
        libc::O_RDONLY
    } else {
        libc::O_PATH
    };
    match (folder.record(flags)?, remember) {
        (None, false) => Ok(()),
        (Some(mut existing), true) => {
            ensure!(!revoked && current(), CHANGE);
            header(&mut existing)?;
            Ok(())
        }
        (Some(existing), false) => {
            ensure!(current(), CHANGE);
            folder.remove(&existing)
        }
        (None, true) => {
            let nonce = generation()?;
            ensure!(current(), CHANGE);
            let mut file = folder
                .record(libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL)?
                .ok_or_else(|| anyhow!(CHANGE))?;
            let result = (|| {
                file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
                write(&mut file, nonce, "", current)?;
                folder.dir.sync_all()?;
                ensure!(current(), CHANGE);
                Ok(())
            })();
            if result.is_err() {
                // A timed-out opt-in must not leave a newly enabled marker.
                folder.remove(&file)?;
            }
            result
        }
    }
}

// No Debug, Clone or serialization. One checkout belongs to one explicit
// portal Start, with no file descriptor or lock held while waiting for consent.
pub(super) struct Choice {
    path: PathBuf,
    nonce: Generation,
    restore: Option<String>,
}

impl Choice {
    pub(super) async fn begin(version: u32) -> Option<Self> {
        if version < 4 || crate::TEST_SUPPORT || !crate::foreground::LINUX_SESSION.wayland {
            return None;
        }
        // Storage is optional. On any failure use the ordinary picker and do
        // not request a persistent grant or send an unconsumed restore token.
        storage::portal(|current| {
            let path = crate::storage::directory().ok()?;
            Self::take_if(&path, current).ok().flatten()
        })
        .await
        .flatten()
    }

    #[cfg(test)]
    pub(super) fn fixture(path: &Path) -> Result<Self> {
        set(path, true)?;
        Self::take(path)?.ok_or_else(|| anyhow!(READ))
    }

    #[cfg(test)]
    fn take(path: &Path) -> Result<Option<Self>> {
        Self::take_if(path, &|| true)
    }

    fn take_if(path: &Path, current: &dyn Fn() -> bool) -> Result<Option<Self>> {
        let Some(folder) = Folder::open(path, false)? else {
            return Ok(None);
        };
        ensure!(current(), READ);
        let Some(mut file) = folder.record(libc::O_RDWR)? else {
            return Ok(None);
        };
        let (_, len) = header(&mut file)?;
        let mut bytes = vec![0; len];
        file.read_exact(&mut bytes)?;
        let nonce = generation()?;
        // Sync consumption before SelectSources, even if it is later denied,
        // cancelled, timed out, or the process exits during the prompt.
        write(&mut file, nonce, "", current)?;
        let restore = String::from_utf8(bytes).ok().filter(|s| valid(s));
        Ok(Some(Self {
            path: path.to_owned(),
            nonce,
            restore,
        }))
    }

    pub(super) fn restore(&self) -> Option<&str> {
        self.restore.as_deref()
    }

    pub(super) fn accepts(&self, replacement: &str) -> bool {
        valid(replacement) && self.restore() != Some(replacement)
    }

    pub(super) async fn save(self, replacement: String) {
        let _ = storage::portal(move |current| self.accepted_if(&replacement, current)).await;
    }

    #[cfg(test)]
    pub(super) fn accepted(self, replacement: &str) -> Result<()> {
        self.accepted_if(replacement, &|| true)
    }

    fn accepted_if(self, replacement: &str, current: &dyn Fn() -> bool) -> Result<()> {
        if !self.accepts(replacement) {
            return Ok(());
        }
        let Some(folder) = Folder::open(&self.path, false)? else {
            return Ok(());
        };
        ensure!(current(), CHANGE);
        let Some(mut file) = folder.record(libc::O_RDWR)? else {
            return Ok(());
        };
        // A second Start, Forget or even Forget followed by re-enable wins.
        if header(&mut file)? == (self.nonce, 0) {
            let result = write(&mut file, generation()?, replacement, current);
            if result.is_err() || !current() {
                // Never leave a late replacement after a stalled write.
                // The generation and directory lock still belong to this grant.
                write(&mut file, generation()?, "", &|| true)?;
            }
            result?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, os::unix::fs::symlink};

    fn marker(path: &Path) -> PathBuf {
        path.join(FILE.to_str().unwrap())
    }

    #[tokio::test]
    async fn default_and_test_builds_never_create_a_preference_or_open_a_real_session() -> Result<()>
    {
        assert!(!remember_display()?);
        assert!(set_remember_display(true).is_err());
        assert!(Choice::begin(6).await.is_none());
        let root = tempfile::tempdir()?;
        let path = root.path().join("missing").join("settings");
        assert!(!enabled(&path)?);
        set(&path, false)?;
        assert!(Choice::take(&path)?.is_none());
        assert!(!path.exists());
        set(&path, true)?;
        assert!(enabled(&path)?);
        assert_eq!(fs::metadata(marker(&path))?.mode() & 0o7777, 0o600);
        assert_eq!(fs::metadata(marker(&path))?.len(), HEADER as u64);
        set(&path, false)?;
        assert_eq!(fs::read_dir(&path)?.count(), 0);
        Ok(())
    }

    #[test]
    fn a_token_is_consumed_before_the_request_and_never_retried_on_denial() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let path = tmp.path();
        Choice::fixture(path)?.accepted("first")?;
        assert!(enabled(path)?);
        let first = Choice::fixture(path)?;
        assert_eq!(first.restore(), Some("first"));
        assert_eq!(fs::metadata(marker(path))?.len(), HEADER as u64);
        drop(first);
        let retry = Choice::fixture(path)?;
        assert!(retry.restore().is_none());
        retry.accepted("second")?;
        let next = Choice::fixture(path)?;
        assert_eq!(next.restore(), Some("second"));
        next.accepted("second")?;
        assert!(Choice::fixture(path)?.restore().is_none());
        Ok(())
    }

    #[test]
    fn a_pending_reply_cannot_override_forget_reenable_or_a_newer_request() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let path = tmp.path();
        let first = Choice::fixture(path)?;
        let newer = Choice::fixture(path)?;
        newer.accepted("newer")?;
        first.accepted("stale")?;
        let pending = Choice::fixture(path)?;
        assert_eq!(pending.restore(), Some("newer"));
        set(path, false)?;
        pending.accepted("late")?;
        assert!(!marker(path).exists());
        let pending = Choice::fixture(path)?;
        set(path, false)?;
        set(path, true)?;
        pending.accepted("late")?;
        assert!(Choice::fixture(path)?.restore().is_none());
        Ok(())
    }

    #[test]
    fn losing_permission_during_the_last_write_rolls_back_a_new_marker_or_token() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let path = tmp.path();
        let file = marker(path);
        // Simulate a deadline or revocation immediately after the last byte.
        let before_marker = || {
            fs::metadata(&file)
                .ok()
                .is_none_or(|m| m.len() < HEADER as u64)
        };
        assert!(set_if(path, true, false, &before_marker).is_err());
        assert!(!file.exists());
        let accepted = Choice::fixture(path)?;
        let before_token = || fs::metadata(&file).is_ok_and(|m| m.len() == HEADER as u64);
        accepted.accepted_if("too late", &before_token)?;
        assert!(enabled(path)?);
        assert!(Choice::take(path)?.unwrap().restore().is_none());
        Ok(())
    }

    #[test]
    fn a_busy_directory_never_discloses_or_consumes_a_token() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let path = tmp.path();
        Choice::fixture(path)?.accepted("reserved")?;
        let other = File::open(path)?;
        other.try_lock()?;
        assert!(Choice::take(path).is_err());
        assert!(set(path, false).is_err());
        drop(other);
        assert_eq!(Choice::fixture(path)?.restore(), Some("reserved"));
        Ok(())
    }

    #[test]
    fn invalid_replacements_and_malformed_records_are_never_sent() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let path = tmp.path();
        for value in ["", "  ", "a\nb", "a\0b", &"x".repeat(LIMIT + 1)] {
            Choice::fixture(path)?.accepted(value)?;
            assert!(Choice::fixture(path)?.restore().is_none());
        }
        Choice::fixture(path)?.accepted(&"x".repeat(LIMIT))?;
        let mut valid = fs::read(marker(path))?;
        assert_eq!(valid.len(), HEADER + LIMIT);
        valid[HEADER] = 0xff;
        fs::write(marker(path), &valid)?;
        assert!(enabled(path)?); // No payload inspection by the checkbox.
        assert!(Choice::fixture(path)?.restore().is_none());
        for invalid in [
            vec![],
            vec![0; HEADER],
            valid[..HEADER].to_vec(),
            vec![0; HEADER + LIMIT + 1],
        ] {
            fs::write(marker(path), invalid)?;
            assert!(Choice::take(path).is_err());
            assert!(enabled(path).is_err());
        }
        set(path, false)?;
        assert!(!enabled(path)?);
        Ok(())
    }

    #[test]
    fn private_marker_rejects_links_redirected_folders_and_loose_permissions() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let path = tmp.path();
        let file = marker(path);
        set(path, true)?;
        fs::set_permissions(&file, fs::Permissions::from_mode(0o644))?;
        assert!(Choice::take(path).is_err());
        assert!(enabled(path).is_err());
        set(path, false)?;
        let other = path.join("unrelated");
        fs::write(&other, b"keep")?;
        for soft in [false, true] {
            if soft {
                symlink(&other, &file)?;
            } else {
                fs::hard_link(&other, &file)?;
            }
            assert!(Choice::take(path).is_err());
            assert!(set(path, true).is_err());
            assert!(set(path, false).is_err());
            assert_eq!(fs::read(&other)?, b"keep");
            fs::remove_file(&file)?;
        }
        let link = path.join("redirect");
        symlink(path, &link)?;
        assert!(set(&link, true).is_err());
        assert!(set(&link.join("child"), true).is_err());
        assert!(!file.exists() && !path.join("child").exists());
        Ok(())
    }
}
