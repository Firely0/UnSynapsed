//! Only the installed Synapse 2 store is eligible for native deserialization.
//! Never hand Core Data a user-selected database, bundle or model URL.
use anyhow::{Result, ensure};
use ring::digest::{self, SHA256};
use std::{
    fs::{Metadata, OpenOptions, Permissions},
    io::{Read, Write},
    os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
};

const STORE: &str = "/Library/Application Support/Razer/Shared/.rzData/RzDataStore";
const MODELS: &str = "/Library/Application Support/Razer/Shared/RzCoreStorage.bundle/Contents/Resources/RzStorageManager.momd";
const CURRENT: &str = "RzCoreStorageMngr45.mom";
const MODEL_LIMIT: usize = 128 * 1024;
const STORE_LIMIT: usize = crate::synapse::store::LIMIT;

// SHA-256 of the compiled model in Synapse Mac v1.87 (RzCoreStorage 1.00.584).
// Pin the data, never load the bundle's executable or resolve vendor classes.
const CURRENT_SHA256: [u8; 32] = [
    0xc7, 0x3d, 0xdb, 0x31, 0x59, 0x6a, 0x69, 0xfa, 0x49, 0x95, 0xd3, 0x51, 0xdd, 0x83, 0x64, 0x47,
    0x74, 0x5d, 0xf0, 0xc4, 0xd3, 0x9b, 0xa9, 0x6b, 0x25, 0x3e, 0xa3, 0x34, 0x39, 0xff, 0xd2, 0x3d,
];
// The same package also includes older models. Verify these as one set in
// descending version order, prefixing each file with its big-endian u32 size.
const LEGACY_SHA256: [u8; 32] = [
    0x7f, 0xe6, 0xf1, 0xd9, 0xdc, 0x08, 0x08, 0x4e, 0x71, 0x82, 0xf8, 0xe5, 0x65, 0x19, 0xc7, 0xa7,
    0xc0, 0x30, 0x18, 0xf1, 0x9f, 0x6b, 0xe6, 0x5d, 0x5d, 0xb3, 0xd8, 0xf8, 0xcf, 0x1e, 0xd4, 0x69,
];

pub(in crate::synapse) fn installed() -> Option<PathBuf> {
    let path = Path::new(STORE);
    inspect(path, STORE_LIMIT).ok()?;
    inspect(&Path::new(MODELS).join(CURRENT), MODEL_LIMIT).ok()?;
    Some(path.to_owned())
}

fn inspect(path: &Path, limit: usize) -> Result<Metadata> {
    for parent in path.ancestors().skip(1) {
        ensure!(
            parent.symlink_metadata()?.is_dir(),
            "Unexpected Synapse folder"
        );
    }
    let meta = path.symlink_metadata()?;
    ensure!(
        meta.is_file() && meta.nlink() == 1 && (1..=limit as u64).contains(&meta.len()),
        "Invalid Synapse 2 file"
    );
    // SAFETY: geteuid has no preconditions. Other local accounts may not
    // supply a binary store for the current user's import.
    let uid = unsafe { libc::geteuid() };
    ensure!(
        (meta.uid() == 0 || meta.uid() == uid) && meta.mode() & 0o022 == 0,
        "Synapse 2 files must be private to this user or owned by the system"
    );
    Ok(meta)
}

fn same(a: &Metadata, b: &Metadata) -> bool {
    a.dev() == b.dev()
        && a.ino() == b.ino()
        && a.len() == b.len()
        && a.ctime() == b.ctime()
        && a.ctime_nsec() == b.ctime_nsec()
        && a.mtime() == b.mtime()
        && a.mtime_nsec() == b.mtime_nsec()
}

fn snapshot(path: &Path, limit: usize) -> Result<Vec<u8>> {
    let before = inspect(path, limit)?;
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW_ANY | libc::O_NONBLOCK)
        .open(path)?;
    ensure!(same(&before, &file.metadata()?), "Synapse 2 file changed");
    let mut bytes = Vec::with_capacity(before.len() as usize);
    (&file).take(before.len() + 1).read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 == before.len()
            && same(&before, &file.metadata()?)
            && same(&before, &inspect(path, limit)?),
        "Synapse 2 file changed during import. Close Synapse and try again."
    );
    Ok(bytes)
}

pub(super) fn store(path: &Path) -> Result<Vec<u8>> {
    ensure!(
        path.as_os_str() == STORE,
        "Choose the installed Synapse 2 library"
    );
    snapshot(path, STORE_LIMIT)
}

pub(super) fn current_model() -> Result<Vec<u8>> {
    let bytes = snapshot(&Path::new(MODELS).join(CURRENT), MODEL_LIMIT)?;
    ensure!(
        digest::digest(&SHA256, &bytes).as_ref() == CURRENT_SHA256,
        "Unrecognized Synapse 2 model"
    );
    Ok(bytes)
}

pub(super) fn legacy_models() -> Result<Vec<Vec<u8>>> {
    let names = (32..=44)
        .rev()
        .map(|n| format!("RzCoreStorageMngr{n}.mom"))
        .chain((15..=31).rev().map(|n| format!("RzStorageManager{n}.mom")))
        .chain(
            (2..=15)
                .rev()
                .map(|n| format!("RzStorageManagerVer{n}.mom")),
        )
        .chain(std::iter::once("RzStorageManager.mom".into()));
    let mut models = vec![];
    let mut hash = digest::Context::new(&SHA256);
    for name in names {
        let bytes = snapshot(&Path::new(MODELS).join(name), MODEL_LIMIT)?;
        hash.update(&(bytes.len() as u32).to_be_bytes());
        hash.update(&bytes);
        models.push(bytes);
    }
    ensure!(
        hash.finish().as_ref() == LEGACY_SHA256,
        "Unrecognized legacy Synapse 2 models"
    );
    Ok(models)
}

pub(super) fn private_dir() -> Result<tempfile::TempDir> {
    Ok(tempfile::Builder::new()
        .permissions(Permissions::from_mode(0o700))
        .tempdir()?)
}

pub(super) fn write_copy(dir: &tempfile::TempDir, name: &str, bytes: &[u8]) -> Result<PathBuf> {
    let path = dir.path().join(name);
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&path)?
        .write_all(bytes)?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn rejects_external_stores_links_and_oversized_copies() -> Result<()> {
        let tmp = private_dir()?;
        let root = tmp.path().canonicalize()?;
        let path = write_copy(&tmp, "library", b"abcd")?.canonicalize()?;
        assert!(store(&path).is_err());
        assert!(snapshot(&path, 3).is_err());
        assert_eq!(snapshot(&path, 4)?, b"abcd");
        symlink(&path, root.join("link"))?;
        assert!(snapshot(&root.join("link"), 4).is_err());
        symlink(&root, root.join("redirect"))?;
        assert!(snapshot(&root.join("redirect/library"), 4).is_err());
        std::fs::hard_link(&path, root.join("alias"))?;
        assert!(snapshot(&path, 4).is_err());
        Ok(())
    }
}
