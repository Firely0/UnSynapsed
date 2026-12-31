//! Large Chromium values live beside LevelDB. Only accept a single
//! serialized-value wrapper belonging to the exact live object-store key.
use super::*;
use std::{path::PathBuf, time::SystemTime};

pub(super) struct Blobs {
    remaining: usize,
    // The log can remain unchanged during a replacement of an external
    // value. Keep its stamp until every selected store has been read.
    files: BTreeMap<PathBuf, (u64, SystemTime)>,
}

impl Blobs {
    pub(super) fn new(remaining: usize) -> Self {
        Self {
            remaining,
            files: BTreeMap::new(),
        }
    }

    pub(super) fn unchanged(&self) -> bool {
        self.files.iter().all(|(p, &(size, modified))| {
            p.ancestors()
                .skip(1)
                .take(3)
                .all(|dir| metadata(dir).is_ok_and(|m| m.is_dir()))
                && metadata(p).is_ok_and(|m| {
                    m.is_file() && m.len() == size && m.modified().ok() == Some(modified)
                })
        })
    }
}

fn blob_number(mut metadata: &[u8], size: usize) -> Result<usize> {
    ensure!(byte(&mut metadata)? == 0, "Expected a stored value blob");
    let number = int(&mut metadata)?;
    let mime = "application/vnd.blink-idb-value-wrapper";
    ensure!(
        number > 0
            && int(&mut metadata)? == mime.len()
            && take(&mut metadata, mime.len() * 2)?
                .iter()
                .copied()
                .eq(mime.encode_utf16().flat_map(u16::to_be_bytes))
            && int(&mut metadata)? == size
            && metadata.is_empty(),
        "Inconsistent Synapse blob metadata"
    );
    Ok(number)
}

fn metadata(path: &Path) -> Result<fs::Metadata> {
    let info = fs::symlink_metadata(path)
        .context("Keep the matching .indexeddb.blob folder beside the Synapse database")?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        ensure!(
            info.file_attributes() & 0x400 == 0,
            "Unexpected Synapse blob reparse point"
        );
    }
    ensure!(!info.is_symlink(), "Unexpected Synapse blob link");
    Ok(info)
}

impl Blobs {
    pub(super) fn read(
        &mut self,
        dir: &Path,
        rows: &Rows,
        key: &[u8],
        database: u64,
        suffix_len: usize,
        size: usize,
    ) -> Result<Vec<u8>> {
        ensure!(size > 0, "Incorrect Synapse blob size");
        // Index 3 stores the blob metadata for the same primary key as index 1.
        let mut index = key.to_vec();
        let offset = key.len() - suffix_len - 1 - usize::from(key[0] & 3);
        index[offset] = 3;
        let (_, meta) = rows.get(&index).context("Missing Synapse blob metadata")?;
        let number = blob_number(meta, size)?;
        ensure!(
            dir.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.ends_with(".indexeddb.leveldb")),
            "Keep the original .indexeddb.leveldb and .indexeddb.blob folder names"
        );
        // Chromium file_path_util.cc shards by the second-lowest byte.
        // No path strings come from the database.
        let mut path = dir.with_extension("blob");
        for part in [
            format!("{database:x}"),
            format!("{:02x}", (number >> 8) & 255),
            format!("{number:x}"),
        ] {
            ensure!(metadata(&path)?.is_dir(), "Invalid Synapse blob directory");
            path.push(part);
        }
        let before = metadata(&path)?;
        ensure!(
            before.is_file() && before.len() == size as u64,
            "Incorrect Synapse blob size"
        );
        self.remaining = self
            .remaining
            .checked_sub(size)
            .ok_or(crate::synapse::json::TooLarge)
            .context("External Synapse data exceeds the import limit")?;
        let mut bytes = Vec::with_capacity(size);
        fs::File::open(&path)?
            .take(size as u64 + 1)
            .read_to_end(&mut bytes)?;
        let after = metadata(&path).map_err(|_| SnapshotChanged)?;
        ensure!(
            bytes.len() == size
                && before.len() == after.len()
                && before.modified()? == after.modified()?,
            SnapshotChanged
        );
        let stamp = (after.len(), after.modified()?);
        ensure!(
            self.files
                .insert(path, stamp)
                .is_none_or(|old| old == stamp),
            SnapshotChanged
        );
        Ok(bytes)
    }
}
