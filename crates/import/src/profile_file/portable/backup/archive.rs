//! One path-free JSON document. No compressed streams, filenames, archive
//! extraction or fallback to the other importers. SHA-256 detects accidental
//! damage only. Every field is still treated as untrusted after that check.
use super::*;
use ring::digest::{SHA256, digest};
use serde_json::value::RawValue;
use std::io::{Seek, Write};

mod preflight;

pub const EXTENSION: &str = "unsynapsed-backup";
const MAX_BYTES: u64 = 16 * 1024 * 1024;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope<'a> {
    sha256: String,
    #[serde(borrow)]
    backup: &'a RawValue,
}

fn checksum(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut sum = String::with_capacity(64);
    for byte in digest(&SHA256, bytes).as_ref() {
        write!(&mut sum, "{byte:02x}").unwrap();
    }
    sum
}

// Bound the serialization itself. Do not allocate an arbitrarily large
// intermediate JSON string before learning that an export cannot fit.
#[derive(Default)]
struct Bounded(Vec<u8>);

impl Write for Bounded {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        if bytes.len() > MAX_BYTES as usize - self.0.len() {
            return Err(std::io::ErrorKind::FileTooLarge.into());
        }
        self.0.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

pub(super) fn encode(bundle: &impl Serialize) -> Result<Vec<u8>> {
    // Reserve the digest in the envelope and fill it from the exact bytes
    // written, without a second body-sized buffer.
    let mut out = Bounded::default();
    out.write_all(br#"{"sha256":""#)?;
    let start = out.0.len();
    out.write_all(&[b'0'; 64])?;
    out.write_all(br#"","backup":"#)?;
    let body = out.0.len();
    if let Err(e) = serde_json::to_writer(&mut out, bundle) {
        ensure!(
            e.io_error_kind() != Some(std::io::ErrorKind::FileTooLarge),
            Problem::TooLarge
        );
        return Err(e.into());
    }
    ensure!(out.0.len() < MAX_BYTES as usize, Problem::TooLarge);
    let sum = checksum(&out.0[body..]);
    out.0[start..start + 64].copy_from_slice(sum.as_bytes());
    out.0.push(b'}');
    Ok(out.0)
}

// Compare as we serialize. A compact input with many defaulted fields
// should never require allocating a second, potentially much larger file.
struct MatchBytes<'a>(&'a [u8]);
impl Write for MatchBytes<'_> {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0 = self
            .0
            .strip_prefix(bytes)
            .ok_or(std::io::ErrorKind::InvalidData)?;
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
pub(super) fn decode(bytes: &[u8]) -> Result<Bundle> {
    decode_with(bytes, &|| false)
}

pub(super) fn decode_with(bytes: &[u8], cancelled: &dyn Fn() -> bool) -> Result<Bundle> {
    ensure!(bytes.len() as u64 <= MAX_BYTES, Problem::TooLarge);
    let envelope: Envelope<'_> = serde_json::from_slice(bytes)?;
    let data = envelope.backup.get().as_bytes();
    ensure!(
        checksum(data) == envelope.sha256,
        "Backup failed verification"
    );
    checkpoint(cancelled)?;
    preflight::check(data)?;
    checkpoint(cancelled)?;
    let bundle: Bundle = serde_json::from_slice(data)?;
    checkpoint(cancelled)?;
    ensure!(bundle.manifest.version == 1, Problem::Version);
    // This version requires the writer's exact JSON representation. Some
    // native types ignore unknown fields or replace duplicate map keys.
    let mut check = MatchBytes(data);
    serde_json::to_writer(&mut check, &bundle)?;
    ensure!(check.0.is_empty(), "Noncanonical backup");
    Ok(bundle)
}

fn local(path: &Path) -> bool {
    if !unsynapsed_base::storage::local(path) {
        return false;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
        // Walk from the drive root to avoid following a junction before
        // checking it. The native picker can also supply a pasted path.
        let mut current = PathBuf::new();
        for component in path.components() {
            current.push(component);
            if matches!(component, std::path::Component::Normal(_))
                && !current
                    .symlink_metadata()
                    .is_ok_and(|m| m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0)
            {
                return false;
            }
        }
    }
    true
}

fn read(file: &fs::File) -> Result<Vec<u8>> {
    let metadata = file.metadata()?;
    ensure!(metadata.is_file(), "Choose a regular backup");
    ensure!(metadata.len() <= MAX_BYTES, Problem::TooLarge);
    let mut data = Vec::with_capacity(metadata.len() as usize + 1);
    file.take(MAX_BYTES + 1).read_to_end(&mut data)?;
    ensure!(data.len() as u64 <= MAX_BYTES, Problem::TooLarge);
    Ok(data)
}

pub fn preview(path: &Path, existing: &Names) -> Result<Report> {
    preview_cancellable(path, existing, || false)
}

pub fn preview_cancellable(
    path: &Path,
    existing: &Names,
    cancelled: impl Fn() -> bool,
) -> Result<Report> {
    Ok(review_cancellable(path, existing, cancelled)?.report)
}

/// Retain the exact validated content shown in the review. Never reopen
/// a source path on confirmation, even if a different file now lives there.
pub fn review_cancellable(
    path: &Path,
    existing: &Names,
    cancelled: impl Fn() -> bool,
) -> Result<Restore> {
    checkpoint(&cancelled)?;
    ensure!(
        path.extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case(EXTENSION))
            && local(path)
            && path.symlink_metadata()?.is_file(),
        "Choose a local .unsynapsed-backup file"
    );
    let bytes = read(&fs::File::open(path)?)?;
    checkpoint(&cancelled)?;
    decode_with(&bytes, &cancelled)?.stage_on(existing, saved::accepts, &cancelled)
}

/// Only the user's local destination is consulted. No archive field can
/// supply a path, and the chosen folder's existing files are never used.
pub fn restore_folder(folder: &Path) -> Result<tempfile::TempDir> {
    ensure!(
        local(folder) && folder.symlink_metadata()?.is_dir(),
        "Choose a local folder."
    );
    let mut builder = tempfile::Builder::new();
    builder.prefix("UnSynapsed Restore-");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(fs::Permissions::from_mode(0o700));
    }
    Ok(builder.tempdir_in(folder)?)
}

impl Export {
    pub fn write(&self, folder: &Path) -> Result<PathBuf> {
        ensure!(!self.bytes.is_empty(), "Nothing to export");
        ensure!(
            local(folder) && folder.symlink_metadata()?.is_dir(),
            "Choose a local folder."
        );
        let mut file = tempfile::NamedTempFile::new_in(folder)?;
        file.write_all(&self.bytes)?;
        file.as_file().sync_all()?;
        file.as_file_mut().rewind()?;
        ensure!(
            read(file.as_file())? == self.bytes,
            "Backup failed verification"
        );
        for i in 1..=1000 {
            let suffix = if i == 1 {
                String::new()
            } else {
                format!(" ({i})")
            };
            let path = folder.join(format!("UnSynapsed Backup{suffix}.{EXTENSION}"));
            match file.persist_noclobber(&path) {
                Ok(_) => return Ok(path),
                Err(e) if e.error.kind() == std::io::ErrorKind::AlreadyExists => file = e.file,
                Err(e) => return Err(e.error.into()),
            }
        }
        anyhow::bail!("Choose a folder with fewer backups.")
    }
}

#[test]
fn export_size_is_checked_during_encoding() {
    let chunk = "x".repeat(16 * 1024);
    let many = vec![chunk.as_str(); 1024];
    let err = encode(&many).expect_err("accepted oversized export");
    assert_eq!(problem(&err), Problem::TooLarge);
}

#[test]
fn matching_checksum_does_not_authorize_unknown_fields_or_duplicate_map_keys() -> Result<()> {
    let export = prepare(
        Library {
            profiles: vec![Profile::default()],
            ..Default::default()
        },
        [("Sun".into(), Light::default())].into(),
        BTreeMap::new(),
    )?;
    let envelope: Envelope<'_> = serde_json::from_slice(&export.bytes)?;
    let data = envelope.backup.get();
    let scene = serde_json::to_string(&Light::default())?;
    for altered in [
        data.replacen(
            r#""games":"""#,
            r#""future":{"command":"private-command","token":"private"},"games":"""#,
            1,
        ),
        data.replacen(r#""Sun":"#, &format!(r#""Sun":{scene},"Sun":"#), 1),
    ] {
        assert_ne!(data, altered);
        // The native reader accepts both for compatibility with local data.
        serde_json::from_str::<Bundle>(&altered)?;
        let raw = RawValue::from_string(altered)?;
        assert!(decode(&encode(&raw)?).is_err());
    }
    Ok(())
}
