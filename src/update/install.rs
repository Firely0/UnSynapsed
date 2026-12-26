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

pub(super) fn destination() -> Result<PathBuf> {
    let path = std::env::current_exe().context("Could not locate the running app.")?;
    ensure!(
        path.file_name().is_some_and(
            |s| s == format!("{}{}", crate::APP_NAME, std::env::consts::EXE_SUFFIX).as_str()
        ) && path.symlink_metadata()?.is_file(),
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
        if let Err(error) = self.replace() {
            eprintln!("Update stopped: {error:#}");
            // This only relaunches the original program after a successful rollback.
            if sha256(&target)? != self.original {
                return Err(error);
            }
            let mut previous = unsynapsed_base::launcher::child_command(target);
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

    pub(super) fn replace(&mut self) -> Result<()> {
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
        let installed = fs::rename(&next, target);
        if installed.is_ok() && self.launch().is_ok() {
            // The old image remains locked on Windows until this process exits.
            // Its replacement finishes cleanup after acknowledging startup.
            #[cfg(unix)]
            self.dir.disable_cleanup(false);
            return Ok(());
        }
        // If restoring fails, the last working executable must survive TempDir::drop.
        if let Err(e) = fs::rename(&old, target) {
            return Err(e)
                .with_context(|| format!("Previous executable retained at {}", old.display()));
        }
        self.dir.disable_cleanup(false);
        anyhow::bail!("The new version failed to start. Restored the previous version.")
    }

    fn launch(&self) -> Result<()> {
        let mut command = unsynapsed_base::launcher::child_command(&self.target);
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
