//! Local configuration paths, file locking and integrity checks.
use anyhow::{Context, Result, ensure};
use std::{
    fs,
    io::{BufWriter, Write},
    path::{Path, PathBuf},
};

/// Names the settings folder. The executable has the same name.
pub const APP_NAME: &str = "UnSynapsed";

pub const ISOLATED: bool = cfg!(any(test, feature = "test-support"));

// Loading a blank editor also loads unrelated preferences (including saved
// lights). Keep even these implicit reads in an empty, private test folder.
// Tests that share data between threads pass a specific path explicitly.
#[cfg(any(test, feature = "test-support"))]
pub fn directory() -> Result<PathBuf> {
    thread_local! {
        static ROOT: std::io::Result<tempfile::TempDir> = tempfile::tempdir();
    }
    ROOT.with(|dir| {
        dir.as_ref()
            .map(|folder| folder.path().join(APP_NAME))
            .map_err(|err| anyhow::anyhow!("Cannot isolate test storage: {err}"))
    })
}

#[test]
fn test_directories_are_private_to_each_thread() {
    let own = directory().unwrap();
    assert_eq!(own, directory().unwrap());
    let other = std::thread::spawn(|| directory().unwrap()).join().unwrap();
    assert_ne!(own, other);
    assert!(!other.parent().unwrap().exists());
}

#[cfg(not(any(test, feature = "test-support")))]
pub fn directory() -> Result<PathBuf> {
    Ok(directories::BaseDirs::new()
        .ok_or_else(|| anyhow::anyhow!("No configuration folder"))?
        .config_local_dir()
        .join(APP_NAME))
}

pub fn exports() -> Result<PathBuf> {
    Ok(directory()?.join("exports"))
}

/// Serialize cooperating writers across the compare-and-replace sequence.
/// Keep the lock file's identity stable even when the data file is replaced.
pub fn lock(path: &Path) -> Result<fs::File> {
    let parent = path.parent().context("Missing settings folder")?;
    fs::create_dir_all(parent)?;
    let mut name = path
        .file_name()
        .context("Missing settings filename")?
        .to_owned();
    name.push(".lock");
    let file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(parent.join(name))?;
    file.try_lock()
        .context("Could not lock settings. Close other instances and retry")?;
    Ok(file)
}

/// A library and its desktop preferences can change in one operation.
/// Standalone saves must keep an interrupted operation recoverable.
pub fn pending_workspace(path: &Path) -> PathBuf {
    path.with_file_name("workspace.pending.json")
}

pub fn lock_workspace_file(path: &Path) -> Result<fs::File> {
    let guard = lock(path)?;
    ensure!(
        !pending_workspace(path).try_exists()?,
        "A workspace save was interrupted. Reopen UnSynapsed to finish it."
    );
    Ok(guard)
}

pub fn read_optional(path: &Path) -> Result<Option<Vec<u8>>> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

// The caller holds the sibling lock. Also compare the source bytes immediately
// before replacement to catch edits by other tools while staging the write.
/// Keep JSON punctuation and individual fields from becoming separate disk
/// writes. Flush explicitly so that a short final write fails before sync,
/// validation or replacement of the original file.
pub fn write_pretty_json(
    writer: impl Write,
    data: &(impl serde::Serialize + ?Sized),
) -> Result<()> {
    let mut buffered = BufWriter::with_capacity(64 * 1024, writer);
    serde_json::to_writer_pretty(&mut buffered, data)?;
    buffered.flush()?;
    Ok(())
}

pub fn persist_checked(
    path: &Path,
    original: Option<&[u8]>,
    data: &(impl serde::Serialize + ?Sized),
) -> Result<()> {
    let mut temp =
        tempfile::NamedTempFile::new_in(path.parent().context("Missing settings folder")?)?;
    write_pretty_json(&mut temp, data)?;
    temp.as_file().sync_all()?;
    let staged = fs::read(temp.path())?;
    if let Some(bytes) = original {
        replace_existing(temp, path, bytes, || {
            std::thread::sleep(std::time::Duration::from_millis(12))
        })?;
    } else {
        temp.persist_noclobber(path)?;
    }
    ensure!(fs::read(path)? == staged, "Could not verify the saved file");
    Ok(())
}

fn replace_existing(
    temp: tempfile::NamedTempFile,
    path: &Path,
    original: &[u8],
    wait_for_reader: impl FnOnce(),
) -> Result<()> {
    let unchanged = || -> Result<()> {
        ensure!(
            fs::read(path)? == original,
            "Local data changed. Reopen the app before saving"
        );
        Ok(())
    };
    unchanged()?;
    if let Err(err) = temp.persist(path) {
        // A Windows reader without FILE_SHARE_DELETE can briefly prevent
        // replacement (access denied or sharing violation). Retry once while
        // holding the sibling lock, and recheck for edits made during the wait.
        if !cfg!(windows) || !matches!(err.error.raw_os_error(), Some(5 | 32)) {
            return Err(err.into());
        }
        wait_for_reader();
        unchanged()?;
        err.file.persist(path)?;
    }
    Ok(())
}

#[test]
fn buffered_json_matches_the_journal_and_propagates_flush_errors() -> Result<()> {
    #[derive(Default)]
    struct Sink {
        bytes: Vec<u8>,
        writes: usize,
        fail_flush: bool,
    }

    impl Write for Sink {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.writes += 1;
            self.bytes.write(bytes)
        }

        fn flush(&mut self) -> std::io::Result<()> {
            if self.fail_flush {
                return Err(std::io::ErrorKind::StorageFull.into());
            }
            Ok(())
        }
    }

    let rows = vec![("Macro", "日本語", 10u32); 8192];
    let mut sink = Sink::default();
    write_pretty_json(&mut sink, &rows)?;
    assert_eq!(sink.bytes, serde_json::to_vec_pretty(&rows)?);
    assert!((2..32).contains(&sink.writes));
    sink.fail_flush = true;
    let err = write_pretty_json(&mut sink, &rows[..1]).unwrap_err();
    assert_eq!(
        err.downcast_ref::<std::io::Error>().unwrap().kind(),
        std::io::ErrorKind::StorageFull
    );
    Ok(())
}

#[cfg(windows)]
#[test]
fn a_busy_settings_file_is_rechecked_before_replacement() -> Result<()> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::{FILE_SHARE_READ, FILE_SHARE_WRITE};
    let root = tempfile::tempdir()?;
    let path = root.path().join("settings.json");
    let _lock = lock(&path)?;
    for edit in [false, true] {
        fs::write(&path, "1")?;
        let mut temp = tempfile::NamedTempFile::new_in(root.path())?;
        temp.write_all(b"2")?;
        let reader = fs::OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .open(&path)?;
        let saved = replace_existing(temp, &path, b"1", || {
            drop(reader);
            if edit {
                fs::write(&path, "3").unwrap();
            }
        });
        if edit {
            assert!(
                saved
                    .unwrap_err()
                    .to_string()
                    .contains("Local data changed")
            );
            assert_eq!(fs::read(&path)?, b"3");
        } else {
            saved?;
            assert_eq!(fs::read(&path)?, b"2");
        }
    }
    Ok(())
}

pub fn sha256(path: &Path) -> Result<[u8; 32]> {
    use ring::digest;
    use std::io::Read;
    let mut input = fs::File::open(path)?;
    let mut hash = digest::Context::new(&digest::SHA256);
    let mut buffer = [0; 64 * 1024];
    loop {
        let n = input.read(&mut buffer)?;
        if n == 0 {
            return Ok(hash.finish().as_ref().try_into().unwrap());
        }
        hash.update(&buffer[..n]);
    }
}

#[test]
fn lock_follows_the_path_across_replacements() -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = root.path().join("new/settings.json");
    let held = lock(&path)?;
    fs::write(&path, "one")?;
    tempfile::NamedTempFile::new_in(path.parent().unwrap())?.persist(&path)?;
    assert!(lock(&path).is_err());
    let _other = lock(&path.with_file_name("labels.json"))?;
    drop(held);
    let _again = lock(&path)?;
    Ok(())
}

pub fn local(path: &Path) -> bool {
    if !path.is_absolute() {
        return false;
    }
    #[cfg(windows)]
    {
        use std::path::{Component, Prefix};
        let Some(Component::Prefix(p)) = path.components().next() else {
            return false;
        };
        let Prefix::Disk(drive) = p.kind() else {
            return false;
        };
        let root = [u16::from(drive), 58, 92, 0];
        // SAFETY: root is a NUL-terminated absolute drive root.
        matches!(
            unsafe { windows_sys::Win32::Storage::FileSystem::GetDriveTypeW(root.as_ptr()) },
            2 | 3 | 5 | 6
        ) && path
            .components()
            .all(|p| !matches!(p,Component::Normal(name) if name.to_string_lossy().contains(':')))
    }
    #[cfg(not(windows))]
    {
        true
    }
}
