//! Stage beside the portable executable. Replace it only after eframe has
//! returned and the hardware worker has stopped. No shell or elevated helper.
use super::Offer;
use crate::storage::sha256;
use anyhow::{Context, Result, ensure};
use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    process::Stdio,
    sync::mpsc,
    time::Duration,
};
use tempfile::TempDir;

pub struct Staged {
    dir: TempDir,
    target: PathBuf,
    version: String,
    hash: [u8; 32],
    original: [u8; 32],
}

/// Sign-in entries and updates need the persistent file, never the
/// transient mount the AppImage runtime uses to launch AppRun.
pub fn launch_path() -> Result<PathBuf> {
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    if let Some(path) = super::appimage::active() {
        super::appimage::verify(path)?;
        return Ok(path.to_owned());
    }
    std::env::current_exe().context("Could not locate the running app.")
}

pub fn launch_argument() -> Option<&'static str> {
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    {
        super::appimage::launch_argument()
    }
    #[cfg(not(all(target_os = "linux", target_arch = "x86_64")))]
    None
}

fn restart_command(path: &Path) -> std::process::Command {
    let mut command = unsynapsed_base::launcher::child_command(path);
    command.args(launch_argument());
    command
}

pub(super) fn destination() -> Result<PathBuf> {
    let path = launch_path()?;
    let expected = format!("{}{}", crate::APP_NAME, std::env::consts::EXE_SUFFIX);
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    let expected = if super::appimage::active().is_some() {
        super::appimage::ASSET.to_owned()
    } else {
        expected
    };
    ensure!(
        path.file_name().is_some_and(|s| s == expected.as_str())
            && path.symlink_metadata()?.is_file(),
        "Updates require the original portable executable name."
    );
    Ok(path)
}

impl Offer {
    pub(super) fn stage(
        &self,
        target: &Path,
        input: &mut impl Read,
        mut progress: impl FnMut(u64) -> Result<()>,
    ) -> Result<Staged> {
        let original = sha256(target).context("Could not read the installed app.")?;
        let dir = tempfile::Builder::new()
            .prefix(".UnSynapsed-")
            .tempdir_in(target.parent().context("Missing install folder.")?)
            .context("UnSynapsed needs write access to its folder to install updates.")?;
        let next = dir.path().join("next");
        let mut output =
            fs::File::create_new(&next).context("Could not create the update file.")?;
        let mut buf = [0; 64 * 1024];
        let mut count = 0;
        loop {
            let n = input
                .read(&mut buf)
                .context("The download was interrupted.")?;
            if n == 0 {
                break;
            }
            count += n as u64;
            ensure!(
                count <= self.size,
                "The download exceeds the expected size."
            );
            output
                .write_all(&buf[..n])
                .context("Could not save the download.")?;
            progress(count)?;
        }
        ensure!(count == self.size, "The download was incomplete.");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = target.metadata()?.permissions().mode();
            output.set_permissions(fs::Permissions::from_mode(mode & 0o777))?;
        }
        output
            .sync_all()
            .context("Could not finish saving the download.")?;
        drop(output);
        ensure!(
            sha256(&next)? == self.hash,
            "The download failed SHA-256 verification."
        );
        #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
        if super::appimage::active().is_some() {
            super::appimage::verify(&next)?;
        }
        Ok(Staged {
            dir,
            target: target.into(),
            version: self.version.to_string(),
            hash: self.hash,
            original,
        })
    }
}

impl Staged {
    /// No paths or commands from the release are used for installation.
    pub fn restart(mut self) -> Result<()> {
        let target = self.target.clone();
        if let Err(error) = self.replace_with(Self::launch) {
            eprintln!("Update stopped: {error:#}");
            // This only relaunches the original program after a successful rollback.
            if !target.symlink_metadata().is_ok_and(|m| m.is_file())
                || sha256(&target).ok() != Some(self.original)
            {
                return Err(error);
            }
            let mut previous = restart_command(&target);
            previous.arg("--update-failed");
            #[cfg(windows)]
            previous.spawn()?;
            #[cfg(unix)]
            {
                use std::os::unix::process::CommandExt;
                drop(self);
                return Err(previous.exec().into());
            }
        }
        Ok(())
    }

    fn replace_with(&mut self, launch: impl FnOnce(&Self) -> Result<()>) -> Result<()> {
        let next = self.dir.path().join("next");
        let old = self.dir.path().join("previous");
        let target = &self.target;
        ensure!(
            next.symlink_metadata()?.is_file() && sha256(&next)? == self.hash,
            "Staged executable changed"
        );
        ensure!(
            target.symlink_metadata()?.is_file() && sha256(target)? == self.original,
            "Installed executable changed"
        );
        // Windows can rename a running image but cannot overwrite one.
        #[cfg(windows)]
        fs::rename(target, &old)?;
        #[cfg(unix)]
        fs::hard_link(target, &old)?;
        self.dir.disable_cleanup(true);
        let installed = fs::rename(&next, target).context("Could not install the update");
        let expected = if installed.is_ok() {
            self.hash
        } else {
            self.original
        };
        let Err(failure) = installed.and_then(|()| launch(self)) else {
            // The old image remains locked on Windows until this process exits.
            // Its replacement finishes cleanup after acknowledging startup.
            #[cfg(unix)]
            self.dir.disable_cleanup(false);
            return Ok(());
        };
        // If restoring fails, the last working executable must survive TempDir::drop.
        self.restore(&old, expected).with_context(|| {
            format!(
                "{failure:#}. Update files retained at {}",
                self.dir.path().display()
            )
        })?;
        self.dir.disable_cleanup(false);
        Err(failure).context("The update failed. Restored the previous version.")
    }

    fn restore(&self, old: &Path, expected: [u8; 32]) -> Result<()> {
        // Startup can take 45 seconds. Recheck both files after that wait.
        ensure!(
            old.symlink_metadata()?.is_file() && sha256(old)? == self.original,
            "Previous executable changed"
        );
        match self.target.symlink_metadata() {
            Ok(meta) => ensure!(
                meta.is_file() && sha256(&self.target)? == expected,
                "Installed executable changed during the update"
            ),
            // Windows moves the old image before installing the new one.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
        fs::rename(old, &self.target)?;
        Ok(())
    }

    fn launch(&self) -> Result<()> {
        let mut command = restart_command(&self.target);
        #[cfg(windows)]
        command.env("UNSYNAPSED_RETIRED", self.dir.path().file_name().unwrap());
        let mut child = command
            .args(["--after-update", &self.version])
            .stdout(Stdio::piped())
            .spawn()?;
        let mut output = child.stdout.take().unwrap();
        let (send, receive) = mpsc::channel();
        let reader = std::thread::Builder::new().spawn(move || {
            let mut line = [0; 6];
            let _ = send.send(output.read_exact(&mut line).is_ok() && &line == b"READY\n");
        });
        if reader.is_ok() && receive.recv_timeout(Duration::from_secs(45)) == Ok(true) {
            return Ok(());
        }
        let _ = child.kill();
        let _ = child.wait();
        anyhow::bail!("The updated app did not finish starting.")
    }
}

#[cfg(windows)]
fn cleanup_previous() {
    use std::os::windows::fs::MetadataExt;
    let Ok(name) = std::env::var("UNSYNAPSED_RETIRED") else {
        return;
    };
    // Only the exact sibling created by tempfile is eligible. Never follow
    // junctions or recursively delete a directory supplied by another process.
    if !name
        .strip_prefix(".UnSynapsed-")
        .is_some_and(|s| s.len() == 6 && s.bytes().all(|b| b.is_ascii_alphanumeric()))
    {
        return;
    }
    let Ok(target) = destination() else { return };
    let folder = target.with_file_name(name);
    let Ok(meta) = folder.symlink_metadata() else {
        return;
    };
    const REPARSE_POINT: u32 = 0x400;
    if !meta.is_dir() || meta.file_attributes() & REPARSE_POINT != 0 {
        return;
    }
    let old = folder.join("previous");
    for _ in 0..60 {
        std::thread::sleep(Duration::from_millis(100));
        if fs::remove_file(&old).is_ok() {
            let _ = fs::remove_dir(&folder);
            break;
        }
    }
}

pub fn ready() -> std::io::Result<()> {
    let mut out = std::io::stdout().lock();
    out.write_all(b"READY\n")?;
    out.flush()?;
    #[cfg(windows)]
    let _ = std::thread::Builder::new().spawn(cleanup_previous);
    Ok(())
}

#[test]
fn a_changed_install_or_staged_file_stops_before_replacement() -> Result<()> {
    for installed in [true, false] {
        let dir = tempfile::tempdir()?;
        let mut staged = super::test_staged(&dir);
        let next = staged.dir.path().join("next");
        let changed = if installed { &staged.target } else { &next };
        fs::write(changed, b"another build")?;
        let error = staged
            .replace_with(|_| panic!("must not launch after a file changed"))
            .unwrap_err();
        let (expected, original) = if installed {
            ("Installed executable changed", b"another build".as_slice())
        } else {
            ("Staged executable changed", b"old".as_slice())
        };
        assert_eq!(error.to_string(), expected);
        assert_eq!(fs::read(&staged.target)?, original);
        assert!(!staged.dir.path().join("previous").exists());
    }
    Ok(())
}

#[test]
fn a_confirmed_start_keeps_the_new_copy_and_retires_the_old_one() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut staged = super::test_staged(&dir);
    let previous = staged.dir.path().join("previous");
    let target = staged.target.clone();
    let mut started = false;
    staged.replace_with(|candidate| {
        assert_eq!(fs::read(&candidate.target)?, b"next");
        assert_eq!(fs::read(&previous)?, b"old");
        started = true;
        Ok(())
    })?;
    drop(staged);
    assert!(started);
    assert_eq!(fs::read(target)?, b"next");
    // On Windows the new process has to finish cleanup after the old one exits.
    assert_eq!(previous.try_exists()?, cfg!(windows));
    Ok(())
}

#[test]
fn failed_start_restores_the_original_even_if_the_new_file_went_missing() -> Result<()> {
    for moved in [false, true] {
        let dir = tempfile::tempdir()?;
        let mut staged = super::test_staged(&dir);
        let target = staged.target.clone();
        let error = staged
            .replace_with(|candidate| {
                if !moved {
                    anyhow::bail!("simulated startup failure");
                }
                // Exercise the real spawn error without running a program.
                fs::rename(&target, dir.path().join("moved"))?;
                candidate.launch()
            })
            .unwrap_err();
        drop(staged);
        assert!(error.to_string().contains("Restored the previous version"));
        assert_eq!(fs::read(&target)?, b"old");
        if moved {
            let cause = error.downcast_ref::<std::io::Error>().unwrap();
            assert_eq!(cause.kind(), std::io::ErrorKind::NotFound);
            assert_eq!(fs::read(dir.path().join("moved"))?, b"next");
        } else {
            assert!(format!("{error:#}").contains("simulated startup failure"));
        }
    }
    Ok(())
}

#[test]
fn rollback_preserves_files_changed_while_waiting_for_startup() -> Result<()> {
    for change_previous in [false, true] {
        let dir = tempfile::tempdir()?;
        let mut staged = super::test_staged(&dir);
        let previous = staged.dir.path().join("previous");
        let target = staged.target.clone();
        let error = staged
            .replace_with(|_| {
                assert_eq!(fs::read(&target)?, b"next");
                assert_eq!(fs::read(&previous)?, b"old");
                fs::write(if change_previous { &previous } else { &target }, b"other")?;
                anyhow::bail!("startup failure")
            })
            .unwrap_err();
        drop(staged);
        if change_previous {
            assert_eq!(fs::read(&target)?, b"next");
            assert_eq!(fs::read(&previous)?, b"other");
        } else {
            assert_eq!(fs::read(&target)?, b"other");
            assert_eq!(fs::read(&previous)?, b"old");
        }
        assert!(error.to_string().contains("retained"));
        assert!(format!("{error:#}").contains("startup failure"));
    }
    Ok(())
}
