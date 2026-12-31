//! The desktop owns this data. Neither a session ID nor permission to
//! play is persisted. A request from a client can never open a file.
use crate::{
    catalog::{
        freyja::{Zone, supported},
        units::{self, Unit},
    },
    chroma::{control::valid_title, events::valid_name},
    storage,
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeSet,
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
};

pub const MAX_CUES: usize = 64;
pub const MAX_PULSES: usize = 4;
pub const MAX_GAIN: u8 = 3;
pub const MIN_GAP_MS: u16 = 500;
pub const MAX_GAP_MS: u16 = 1500;
const MAX_BYTES: usize = 128 * 1024;
const INVALID: &str = "Invalid game haptic patterns.";

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Cue {
    pub title: String,
    pub event: String,
    /// An empty sequence explicitly stops the current pattern of this registration.
    pub zones: Vec<Zone>,
    pub gap_ms: u16,
    pub priority: u8,
    /// Eligibility thresholds, never hardware settings.
    pub max_level: u8,
    pub max_region: u8,
}

impl Default for Cue {
    fn default() -> Self {
        Self {
            title: String::new(),
            event: String::new(),
            zones: vec![Zone::UpperBack],
            gap_ms: 750,
            priority: 0,
            max_level: 2,
            max_region: 100,
        }
    }
}

pub fn valid_cues(cues: &[Cue]) -> bool {
    let mut known = BTreeSet::new();
    cues.len() <= MAX_CUES
        && cues.iter().all(|cue| {
            valid_title(&cue.title)
                && valid_name(&cue.event)
                && !cue.event.ends_with("_Chroma")
                && cue.event != "@ClearHotkeys"
                && known.insert((&cue.title, &cue.event))
                && cue.zones.len() <= MAX_PULSES
                && (MIN_GAP_MS..=MAX_GAP_MS).contains(&cue.gap_ms)
                && cue.priority <= 9
                && (1..=MAX_GAIN).contains(&cue.max_level)
                && (1..=100).contains(&cue.max_region)
        })
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    version: u8,
    pid: u16,
    cues: Vec<Cue>,
}

#[derive(Clone)]
pub struct Library {
    unit: Unit,
    path: PathBuf,
    previous: Option<Vec<u8>>,
    cues: Vec<Cue>,
}

fn contents(path: &Path) -> Result<Option<Vec<u8>>> {
    let metadata = match path.symlink_metadata() {
        Ok(m) => m,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    ensure!(
        metadata.is_file() && metadata.len() <= MAX_BYTES as u64,
        INVALID
    );
    let mut bytes = Vec::new();
    fs::File::open(path)?
        .take(MAX_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= MAX_BYTES, INVALID);
    Ok(Some(bytes))
}

impl Library {
    pub fn open(unit: Unit) -> Result<Self> {
        Self::reader(unit)()
    }

    /// Capture the caller's library scope before dispatching file I/O.
    pub fn reader(unit: Unit) -> impl FnOnce() -> Result<Self> + Send + 'static {
        let root = units::library_root();
        move || Self::load(unit, &root?)
    }

    fn load(unit: Unit, root: &Path) -> Result<Self> {
        ensure!(
            supported(unit.pid) && !unit.bluetooth && unit != unit.persistent(),
            "USB seat haptics required"
        );
        let path = root
            .join("devices")
            .join(unit.folder())
            .join("game-haptics.json");
        let previous = contents(&path)?;
        let cues = if let Some(bytes) = &previous {
            let file: File = serde_json::from_slice(bytes).context(INVALID)?;
            ensure!(
                file.version == 1 && file.pid == unit.pid && valid_cues(&file.cues),
                INVALID
            );
            file.cues
        } else {
            Vec::new()
        };
        Ok(Self {
            unit,
            path,
            previous,
            cues,
        })
    }

    pub fn unit(&self) -> Unit {
        self.unit
    }

    pub fn cues(&self) -> &[Cue] {
        &self.cues
    }

    pub fn save(&mut self, cues: Vec<Cue>) -> Result<()> {
        ensure!(valid_cues(&cues), INVALID);
        let file = File {
            version: 1,
            pid: self.unit.pid,
            cues,
        };
        let bytes = serde_json::to_vec_pretty(&file)?;
        ensure!(bytes.len() <= MAX_BYTES, INVALID);
        let _lock = storage::lock(&self.path)?;
        ensure!(
            contents(&self.path)? == self.previous,
            "Game haptic patterns changed. Reload them before saving."
        );
        storage::persist_checked(&self.path, self.previous.as_deref(), &file)?;
        self.previous = Some(bytes);
        self.cues = file.cues;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cue() -> Cue {
        Cue {
            title: "Adventure".into(),
            event: "@Heal_Haptic".into(),
            zones: Zone::ALL.into(),
            ..Cue::default()
        }
    }

    #[test]
    fn exact_title_and_event_pairs_are_bounded_and_permit_no_extensible_actions() {
        let mut second = cue();
        second.title = "Other".into();
        second.zones.clear();
        assert!(valid_cues(&[cue(), second]));
        assert!(!valid_cues(&[cue(), cue()]));
        let invalid = |edit: fn(&mut Cue)| {
            let mut c = cue();
            edit(&mut c);
            assert!(!valid_cues(&[c]));
        };
        invalid(|c| c.zones.push(Zone::LeftLeg));
        invalid(|c| c.gap_ms = MIN_GAP_MS - 1);
        invalid(|c| c.gap_ms = MAX_GAP_MS + 1);
        invalid(|c| c.max_level = 0);
        invalid(|c| c.max_level = 4);
        invalid(|c| c.max_region = 0);
        invalid(|c| c.max_region = 101);
        invalid(|c| c.priority = 10);
        invalid(|c| c.title = "Game ".into());
        for name in [
            "",
            "@Heal_Chroma",
            "@ClearHotkeys",
            "../test",
            "a;hotkeys=W",
            " A",
        ] {
            assert!(!valid_cues(&[Cue {
                event: name.into(),
                ..cue()
            }]));
        }
        let mut list = (0..MAX_CUES)
            .map(|i| Cue {
                event: format!("Game{i}"),
                ..cue()
            })
            .collect::<Vec<_>>();
        assert!(valid_cues(&list));
        list.push(cue());
        assert!(!valid_cues(&list));
        let mut bad = serde_json::to_value(cue()).unwrap();
        bad["path"] = "untrusted".into();
        assert!(serde_json::from_value::<Cue>(bad).is_err());
    }

    #[test]
    fn per_connection_library_preserves_edits_but_never_substitutes_an_arrival() -> Result<()> {
        let folder = tempfile::tempdir()?;
        let load = |unit| Library::load(unit, folder.path());
        let first = Unit::new(0xf45, b"seat", 1);
        let second = Unit::new(0xf45, b"seat", 2);
        let mut shelf = load(first)?;
        let mut stale = load(second)?;
        shelf.save(vec![cue()])?;
        assert!(stale.save(Vec::new()).is_err());
        let next = load(second)?;
        assert_eq!(next.cues(), &[cue()]);
        assert_eq!(next.unit(), second);
        assert_ne!(next.unit(), shelf.unit());
        let other = load(Unit::new(0xf45, b"other", 1))?;
        assert!(other.cues().is_empty());
        assert!(load(first.persistent()).is_err());
        assert!(load(Unit::paired(0xf45, b"seat")).is_err());
        assert!(load(Unit::new(0xf6e, b"seat", 1)).is_err());
        assert!(load(Unit::new(0x567, b"headset", 1)).is_err());
        let invalid = File {
            version: 1,
            pid: 0xf66,
            cues: vec![cue()],
        };
        fs::write(&shelf.path, serde_json::to_vec(&invalid)?)?;
        assert!(load(first).is_err());
        assert!(shelf.save(Vec::new()).is_err());
        fs::write(&shelf.path, vec![b' '; MAX_BYTES + 1])?;
        assert!(load(first).is_err());
        Ok(())
    }
}
