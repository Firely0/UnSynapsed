//! Display-only firmware history. Reads from disk can never supply a URL or
//! authorize an update comparison. Only a fresh, pinned Razer listing can.
use super::{Installed, Publication, Target, Unit};
use crate::storage;
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{
    fs,
    io::Read,
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

const LIMIT: u64 = 4096;
pub(super) fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Record<T> {
    key: String,
    pub checked: u64,
    pub value: T,
    #[serde(skip)]
    pub live: bool,
}

fn read(path: &Path) -> Result<Option<Vec<u8>>> {
    match path.symlink_metadata() {
        Ok(meta) => ensure!(
            meta.is_file() && meta.len() <= LIMIT,
            "Invalid firmware history"
        ),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    }
    let mut bytes = Vec::new();
    fs::File::open(path)?
        .take(LIMIT + 1)
        .read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 <= LIMIT, "Invalid firmware history");
    Ok(Some(bytes))
}

impl<T: Serialize + DeserializeOwned> Record<T> {
    fn new(key: String, value: T) -> Self {
        Self {
            key,
            checked: now(),
            value,
            live: true,
        }
    }

    fn load(key: String) -> Option<Self> {
        let path = storage::directory().ok()?.join("firmware").join(&key);
        Self::load_from(&path, &key, now())
    }

    fn load_from(path: &Path, key: &str, now: u64) -> Option<Self> {
        let entry: Self = serde_json::from_slice(&read(path).ok()??).ok()?;
        (entry.key == key && entry.checked > 0 && entry.checked <= now).then_some(entry)
    }

    pub fn remember(&self) -> Result<()> {
        let path = storage::directory()?.join("firmware").join(&self.key);
        self.write_to(&path)
    }

    fn write_to(&self, path: &Path) -> Result<()> {
        let _lock = storage::lock(path)?;
        let previous = read(path)?;
        storage::persist_checked(path, previous.as_deref(), self)
    }

    pub fn current(&self, now: u64) -> bool {
        self.live && now.checked_sub(self.checked).is_some_and(|s| s < 86400)
    }
}

fn listing_key(model: u16) -> String {
    format!("listed-{model:04x}.json")
}

fn installed_key(target: Target, unit: Unit) -> String {
    // The port and transport identify the receiver, the PID its paired endpoint.
    format!(
        "read-{:04x}-{}.json",
        target.pid,
        unit.persistent().folder()
    )
}

impl Record<Publication> {
    pub fn listing(model: u16, value: Publication) -> Self {
        Self::new(listing_key(model), value)
    }

    pub fn listed(model: u16) -> Option<Self> {
        Self::load(listing_key(model))
            .filter(|r| r.value.requires.len() <= 16 && !r.value.requires.contains(&0))
    }
}

impl Record<Installed> {
    pub fn reading(target: Target, unit: Unit, value: Installed) -> Self {
        Self::new(installed_key(target, unit), value)
    }

    pub fn installed(target: Target, unit: Unit) -> Option<Self> {
        Self::load(installed_key(target, unit))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::firmware::Version;

    #[test]
    fn history_is_bounded_and_loses_both_links_and_live_status() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("entry.json");
        let mut record = Record::listing(
            0xa7,
            Publication {
                device: Version::reported([1, 2, 3, 4]),
                guide: Some("https://mysupport.razer.com/app/answers/detail/a_id/15091".into()),
                ..Default::default()
            },
        );
        record.checked = 100;
        assert!(!record.current(99));
        assert!(record.current(86499));
        assert!(!record.current(86500));
        record.write_to(&path)?;
        let load = || Record::<Publication>::load_from(&path, &record.key, 101);
        let entry = load().unwrap();
        assert_eq!(entry.value.device, record.value.device);
        assert!(!entry.current(101) && entry.value.guide.is_none());
        assert!(!fs::read_to_string(&path)?.contains("https:"));
        assert!(Record::<Publication>::load_from(&path, &listing_key(0xaa), 101).is_none());
        assert!(Record::<Publication>::load_from(&path, &record.key, 99).is_none());
        for field in ["guide", "live"] {
            let mut bad = serde_json::to_value(&record)?;
            if field == "guide" {
                bad["value"][field] = "https://example.invalid".into();
            } else {
                bad[field] = true.into();
            }
            fs::write(&path, serde_json::to_vec(&bad)?)?;
            assert!(load().is_none());
        }
        fs::write(&path, vec![b' '; LIMIT as usize + 1])?;
        assert!(load().is_none() && record.write_to(&path).is_err());
        Ok(())
    }

    #[test]
    fn installed_history_follows_one_endpoint_across_reconnects_only() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("entry.json");
        let dock = Unit::new(0x0f1f, b"port one", 1);
        let mouse = Target {
            pid: 0xe7,
            via: Some(dock.pid),
        };
        let record = Record::reading(
            mouse,
            dock,
            Installed {
                device: Version::reported([1, 2, 3, 4]),
                ..Default::default()
            },
        );
        record.write_to(&path)?;
        let load =
            |t, u| Record::<Installed>::load_from(&path, &installed_key(t, u), record.checked);
        let previous = load(mouse, Unit::new(dock.pid, b"port one", 2)).unwrap();
        assert!(!previous.live);
        assert_eq!(previous.value, record.value);
        assert!(load(mouse, Unit::new(dock.pid, b"port two", 1)).is_none());
        assert!(
            load(
                Target {
                    pid: 0x2b3,
                    ..mouse
                },
                dock
            )
            .is_none()
        );
        Ok(())
    }
}
