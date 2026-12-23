//! Take a bounded, read-only snapshot. Opening a live SQLite database, even
//! read-only, can create a shared-memory file beside it. Only SQLite's own
//! recovery code, on a private copy, may interpret a write-ahead log.
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, MAIN_DB, OpenFlags, config::DbConfig, limits::Limit};
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
};

pub(super) const MAGIC: &[u8] = b"SQLite format 3\0";
const MAX: usize = super::super::store::LIMIT;
const BUSY: &str = "The macro database changed during import. Close the source app and retry";

fn restrict(db: &mut Connection) -> Result<()> {
    db.set_db_config(DbConfig::SQLITE_DBCONFIG_DEFENSIVE, true)?;
    db.set_db_config(DbConfig::SQLITE_DBCONFIG_TRUSTED_SCHEMA, false)?;
    db.set_db_config(DbConfig::SQLITE_DBCONFIG_ENABLE_VIEW, false)?;
    db.set_db_config(DbConfig::SQLITE_DBCONFIG_ENABLE_TRIGGER, false)?;
    for (limit, value) in [
        (Limit::SQLITE_LIMIT_LENGTH, MAX as i32),
        (Limit::SQLITE_LIMIT_SQL_LENGTH, 128 * 1024),
        (Limit::SQLITE_LIMIT_COLUMN, 512),
        (Limit::SQLITE_LIMIT_EXPR_DEPTH, 64),
        (Limit::SQLITE_LIMIT_ATTACHED, 0),
        (Limit::SQLITE_LIMIT_VDBE_OP, 100_000),
    ] {
        db.set_limit(limit, value)?;
    }
    let mut ticks = 0;
    db.progress_handler(
        10_000,
        Some(move || {
            ticks += 1;
            ticks > 5_000
        }),
    )?;
    db.pragma_update(None, "query_only", true)?;
    db.pragma_update(None, "temp_store", "MEMORY")?;
    Ok(())
}

pub(super) fn sqlite(bytes: &[u8]) -> Result<Connection> {
    ensure!(
        (100..=MAX).contains(&bytes.len())
            && bytes.starts_with(MAGIC)
            && matches!(&bytes[18..20], [1, 1] | [2, 2]),
        "Invalid SQLite macro database"
    );
    let mut db = Connection::open_in_memory()?;
    restrict(&mut db)?;
    // sqlite3_deserialize cannot use WAL mode. The snapshot already includes
    // committed frames. Substitute the two journal bytes in memory only.
    let stream = bytes[..18].chain([1u8, 1].as_slice()).chain(&bytes[20..]);
    db.deserialize_read_exact(MAIN_DB, stream, bytes.len(), true)?;
    Ok(db)
}

fn companion(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    name.into()
}

fn unchanged(path: &Path, mut expected: &[u8]) -> Result<()> {
    let mut file = fs::File::open(path)?;
    let mut buffer = [0; 16 * 1024];
    loop {
        let n = file.read(&mut buffer)?;
        if n == 0 {
            ensure!(expected.is_empty(), BUSY);
            return Ok(());
        }
        expected = expected.strip_prefix(&buffer[..n]).context(BUSY)?;
    }
}

fn check_journal(path: &Path) -> Result<()> {
    let journal = companion(path, "-journal");
    if journal.try_exists()? {
        let mut header = [0; 8];
        ensure!(super::regular(&journal), "Invalid database journal");
        let mut file = fs::File::open(journal)?;
        if file.metadata()?.len() > 0 {
            file.read_exact(&mut header).context(BUSY)?;
            ensure!(header == [0; 8], BUSY);
        }
    }
    Ok(())
}

pub(super) fn snapshot(path: &Path, data: Vec<u8>, budget: &mut usize) -> Result<Vec<u8>> {
    check_journal(path)?;
    let log = companion(path, "-wal");
    let wal = if log.try_exists()? {
        super::read_bounded(&log, MAX, budget)?
    } else {
        Vec::new()
    };
    unchanged(path, &data)?;
    if log.try_exists()? {
        unchanged(&log, &wal)?;
    } else {
        ensure!(wal.is_empty(), BUSY);
    }
    check_journal(path)?;
    if wal.is_empty() {
        return Ok(data);
    }
    ensure!(
        data.get(18..20) == Some(&[2, 2])
            && wal.len() >= 32
            && matches!(&wal[..4], [0x37, 0x7f, 0x06, 0x82 | 0x83]),
        "Incomplete database journal. Close the source app before copying the database"
    );
    let mut temp = tempfile::Builder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        temp.permissions(fs::Permissions::from_mode(0o700));
    }
    let dir = temp.prefix("unsynapsed-").tempdir()?;
    let copy = dir.path().join("snapshot.db");
    fs::write(&copy, data)?;
    fs::write(companion(&copy, "-wal"), wal)?;
    let mut db = Connection::open_with_flags(
        &copy,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    restrict(&mut db)?;
    let pages = u64::from(db.pragma_query_value(None, "page_count", |row| row.get::<_, u32>(0))?);
    let size = u64::from(db.pragma_query_value(None, "page_size", |row| row.get::<_, u32>(0))?);
    ensure!(
        matches!(pages.checked_mul(size), Some(n) if n > 0 && n <= MAX as u64),
        "Macro database exceeds 128 MiB"
    );
    let bytes = db.serialize(MAIN_DB)?;
    ensure!(
        bytes.len() as u64 == pages * size,
        "Incomplete database snapshot"
    );
    Ok(bytes.to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn committed_wal_rows_are_visible_and_the_original_is_untouched() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let file = dir.path().join("settings.db");
        let writer = Connection::open(&file)?;
        writer.execute_batch("PRAGMA journal_mode=WAL; CREATE TABLE data (value TEXT); INSERT INTO data VALUES ('saved'); BEGIN; INSERT INTO data VALUES ('pending');")?;
        let wal = companion(&file, "-wal");
        let original = fs::read(&file)?;
        let changes = fs::read(&wal)?;
        assert!(!changes.is_empty());
        let mut budget = MAX;
        let image = snapshot(&file, original.clone(), &mut budget)?;
        let db = sqlite(&image)?;
        let values: String =
            db.query_row("SELECT group_concat(value) FROM data", [], |r| r.get(0))?;
        assert_eq!(values, "saved");
        assert!(db.execute_batch("DELETE FROM data").is_err());
        assert_eq!(fs::read(&file)?, original);
        assert_eq!(fs::read(&wal)?, changes);
        Ok(())
    }

    #[test]
    fn incomplete_or_changing_databases_do_not_return_stale_data() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let file = dir.path().join("settings.db");
        fs::write(&file, MAGIC)?;
        assert!(sqlite(MAGIC).is_err());
        let mut budget = MAX;
        assert!(snapshot(&file, vec![], &mut budget).is_err());
        fs::write(companion(&file, "-journal"), [1; 16])?;
        assert!(snapshot(&file, MAGIC.to_vec(), &mut budget).is_err());
        Ok(())
    }
}
