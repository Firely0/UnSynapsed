//! User-managed animation library. The host never calls this module while
//! handling a game request. Only the desktop can import, export or remove
//! a clip. Names and paths supplied by games never reach the filesystem.
use super::{Kind, Library, MAX_CLIPS, clip_name, commands};
use crate::{
    chroma::animation::{self, Animation},
    storage,
};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::Arc,
};

const INDEX: &str = "events.json";
const COMMANDS: &str = "commands.json";
const BAD_COMMANDS: &str = "Invalid game lighting mappings.";
const BAD_INDEX: &str = "Invalid Chroma animation library.";
const MISSING: &str = "A saved animation is missing or has changed.";
const UNSUPPORTED: &str = "Choose a local .chroma animation.";
const CHANGED: &str = "The animation library changed. Reload it and try again.";
const FULL: &str = "The animation library is full. Remove a clip and try again.";

#[derive(Serialize, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
struct Entry {
    name: String,
    content: String,
}
#[derive(Serialize, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
struct Index {
    version: u8,
    clips: Vec<Entry>,
}

#[derive(Clone)]
pub struct Shelf {
    root: PathBuf,
    index: Index,
    bytes: Option<Arc<[u8]>>,
    command_bytes: Option<Arc<[u8]>>,
    library: Arc<Library>,
}

pub(super) fn digest(bytes: &[u8]) -> String {
    use ring::digest::{SHA256, digest};
    use std::fmt::Write;
    let mut text = String::with_capacity(64);
    for b in digest(&SHA256, bytes).as_ref() {
        let _ = write!(text, "{b:02x}");
    }
    text
}
fn limited(path: &Path, limit: usize) -> Result<Vec<u8>> {
    let meta = path.symlink_metadata()?;
    ensure!(meta.is_file() && meta.len() <= limit as u64, UNSUPPORTED);
    let mut bytes = Vec::new();
    fs::File::open(path)?
        .take(limit as u64 + 1)
        .read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= limit, UNSUPPORTED);
    Ok(bytes)
}

fn read_index(path: &Path) -> Result<Option<Vec<u8>>> {
    read_optional(path, 128 * 1024, BAD_INDEX)
}

fn read_commands(root: &Path) -> Result<Option<Vec<u8>>> {
    read_optional(&root.join(COMMANDS), commands::MAX_BYTES, BAD_COMMANDS)
}

fn read_optional(path: &Path, limit: usize, failure: &'static str) -> Result<Option<Vec<u8>>> {
    match limited(path, limit) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(e)
            if e.downcast_ref::<io::Error>()
                .is_some_and(|e| e.kind() == io::ErrorKind::NotFound) =>
        {
            Ok(None)
        }
        Err(e) => Err(e.context(failure)),
    }
}

pub fn import(path: &Path) -> Result<Animation> {
    ensure!(
        storage::local(path)
            && path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("chroma")),
        UNSUPPORTED
    );
    animation::parse(&limited(path, animation::MAX_BYTES).context(UNSUPPORTED)?)
}

fn file(root: &Path, content: &str) -> PathBuf {
    root.join(format!("{content}.chroma"))
}
fn temporary(folder: &Path, bytes: &[u8]) -> Result<tempfile::NamedTempFile> {
    let mut tmp = tempfile::NamedTempFile::new_in(folder)?;
    tmp.write_all(bytes)?;
    tmp.as_file().sync_all()?;
    Ok(tmp)
}

impl Shelf {
    pub fn open() -> Result<Self> {
        Self::read(crate::catalog::units::library_root()?.join("game-lighting"))
    }
    fn read(root: PathBuf) -> Result<Self> {
        let bytes = read_index(&root.join(INDEX))?;
        let index: Index = if let Some(data) = &bytes {
            serde_json::from_slice(data).context(BAD_INDEX)?
        } else {
            Index {
                version: 1,
                clips: vec![],
            }
        };
        ensure!(
            index.version == 1 && index.clips.len() <= MAX_CLIPS,
            BAD_INDEX
        );
        let mut library = Library::default();
        let command_bytes = read_commands(&root)?;
        if let Some(data) = &command_bytes {
            let rules: commands::Index = serde_json::from_slice(data).context(BAD_COMMANDS)?;
            ensure!(
                rules.version == 1 && commands::valid_mappings(&rules.mappings),
                BAD_COMMANDS
            );
            library.mappings = rules.mappings.into();
        }
        for entry in &index.clips {
            ensure!(
                clip_name(&entry.name)
                    && entry.content.len() == 64
                    && entry
                        .content
                        .bytes()
                        .all(|c| c.is_ascii_digit() || matches!(c, b'a'..=b'f')),
                BAD_INDEX
            );
            let data =
                limited(&file(&root, &entry.content), animation::MAX_BYTES).context(MISSING)?;
            ensure!(digest(&data) == entry.content, MISSING);
            let clip = animation::parse(&data)?;
            ensure!(
                library.bind(&entry.name, Arc::new(clip), entry.content.clone()),
                BAD_INDEX
            );
        }
        Ok(Self {
            root,
            bytes: bytes.map(Arc::from),
            command_bytes: command_bytes.map(Arc::from),
            index,
            library: Arc::new(library),
        })
    }
    pub fn library(&self) -> Arc<Library> {
        self.library.clone()
    }

    /// Require both the per-install lock and the last validated index. A
    /// failed publish leaves all previously referenced objects intact.
    fn lock(&self) -> Result<fs::File> {
        let path = self.root.join(INDEX);
        let lock = storage::lock(&path)?;
        ensure!(
            read_index(&path)?.as_deref() == self.bytes.as_deref(),
            CHANGED
        );
        ensure!(
            read_commands(&self.root)?.as_deref() == self.command_bytes.as_deref(),
            CHANGED
        );
        Ok(lock)
    }

    /// Keep version 1 clip indices readable by existing installations.
    /// The same library lock protects edits to both independent files.
    pub fn set_mappings(&self, mappings: Vec<commands::Mapping>) -> Result<Self> {
        ensure!(commands::valid_mappings(&mappings), BAD_COMMANDS);
        let index = commands::Index {
            version: 1,
            mappings,
        };
        let bytes = serde_json::to_vec_pretty(&index)?;
        ensure!(
            bytes.len() <= commands::MAX_BYTES,
            "Game lighting mappings are full."
        );
        let _lock = self.lock()?;
        storage::persist_checked(
            &self.root.join(COMMANDS),
            self.command_bytes.as_deref(),
            &index,
        )?;
        let mut next = self.clone();
        next.command_bytes = Some(bytes.into());
        Arc::make_mut(&mut next.library).mappings = index.mappings.into();
        Ok(next)
    }
    // Callers hold the index lock through staging, publication and cleanup.
    fn stage(&self, content: &str, bytes: &[u8]) -> Result<()> {
        let path = file(&self.root, content);
        if !path.try_exists()? {
            temporary(&self.root, bytes)?.persist_noclobber(&path)?;
        }
        ensure!(limited(&path, animation::MAX_BYTES)? == bytes, MISSING);
        Ok(())
    }
    fn publish(&self, index: Index, library: Library, old: Option<&str>) -> Result<Self> {
        let bytes = serde_json::to_vec_pretty(&index)?;
        ensure!(bytes.len() <= 128 * 1024, FULL);
        storage::persist_checked(&self.root.join(INDEX), self.bytes.as_deref(), &index)?;
        if let Some(content) = old
            && !index.clips.iter().any(|entry| entry.content == content)
        {
            // Recheck after publication in case an outside editor changed
            // the object. An orphan is safer than deleting someone else's file.
            let path = file(&self.root, content);
            if limited(&path, animation::MAX_BYTES).is_ok_and(|data| digest(&data) == content) {
                let _ = fs::remove_file(path);
            }
        }
        Ok(Self {
            root: self.root.clone(),
            bytes: Some(bytes.into()),
            command_bytes: self.command_bytes.clone(),
            index,
            library: Arc::new(library),
        })
    }
    pub fn add(&self, name: &str, clip: Arc<Animation>) -> Result<Self> {
        ensure!(clip_name(name), "Choose a valid event name.");
        ensure!(
            self.library.clip(name, clip.kind()).is_none(),
            "That event already has an animation for this device type."
        );
        let mut library = (*self.library).clone();
        let bytes = clip.encode();
        let content = digest(&bytes);
        ensure!(library.bind(name, clip, content.clone()), FULL);
        let _lock = self.lock()?;
        self.stage(&content, &bytes)?;
        let mut index = self.index.clone();
        index.clips.push(Entry {
            name: name.to_owned(),
            content,
        });
        self.publish(index, library, None)
    }

    /// Save an edited clip only over its existing event and device kind.
    /// The old and new bindings never coexist for quota accounting.
    pub fn replace(&self, name: &str, clip: Arc<Animation>) -> Result<Self> {
        ensure!(clip_name(name), "Choose a valid event name.");
        self.update(name, clip.kind(), Some(clip))
    }

    /// Remove only the selected binding. A clip reused for another event
    /// remains referenced. Never remove an imported original or export.
    pub fn remove(&self, name: &str, kind: Kind) -> Result<Self> {
        self.update(name, kind, None)
    }

    fn update(&self, name: &str, kind: Kind, replacement: Option<Arc<Animation>>) -> Result<Self> {
        let mut library = (*self.library).clone();
        let clips = library.clips.get_mut(name).context(MISSING)?;
        let content = clips.remove(&kind).context(MISSING)?.content;
        if clips.is_empty() {
            library.clips.remove(name);
        }
        let mut index = self.index.clone();
        let i = index
            .clips
            .iter()
            .position(|entry| entry.name == name && entry.content == content)
            .context(MISSING)?;
        let replacement = if let Some(clip) = replacement {
            let bytes = clip.encode();
            let id = digest(&bytes);
            ensure!(library.bind(name, clip, id.clone()), FULL);
            Some((id, bytes))
        } else {
            None
        };
        let _lock = self.lock()?;
        let path = file(&self.root, &content);
        ensure!(
            digest(&limited(&path, animation::MAX_BYTES)?) == content,
            MISSING
        );
        if let Some((id, bytes)) = replacement {
            self.stage(&id, &bytes)?;
            index.clips[i].content = id;
        } else {
            index.clips.remove(i);
        }
        self.publish(index, library, Some(&content))
    }
}

pub fn export(folder: &Path, clip: &Animation) -> Result<PathBuf> {
    ensure!(
        storage::local(folder) && folder.is_dir(),
        "Choose a local folder."
    );
    let label = match clip.kind() {
        Kind::Keyboard => "Keyboard",
        Kind::Mouse => "Mouse",
        Kind::Headset => "Headset",
        Kind::Mousepad => "Mousepad",
        Kind::Keypad => "Keypad",
        Kind::Link => "ChromaLink",
    };
    let mut tmp = temporary(folder, &clip.encode())?;
    for n in 1..=1000 {
        let suffix = if n == 1 {
            String::new()
        } else {
            format!(" ({n})")
        };
        let path = folder.join(format!("UnSynapsed{suffix}_{label}.chroma"));
        match tmp.persist_noclobber(&path) {
            Ok(_) => return Ok(path),
            Err(e) if e.error.kind() == io::ErrorKind::AlreadyExists => tmp = e.file,
            Err(e) => return Err(e.error.into()),
        }
    }
    bail!("Choose a folder with fewer lighting backups.")
}

#[cfg(test)]
mod tests {
    use super::*;
    fn sample() -> Result<Arc<Animation>> {
        Ok(Arc::new(Animation::from_frames(
            Kind::Link,
            1,
            5,
            [(std::time::Duration::from_secs(2), vec![[1, 2, 3]; 5])],
        )?))
    }
    fn edited() -> Result<Arc<Animation>> {
        let mut clip = sample()?;
        Arc::make_mut(&mut clip).paint(0, vec![[9, 8, 7]; 5])?;
        Ok(clip)
    }

    #[test]
    fn commands_are_independent_of_v1_clips_and_check_both_files_for_concurrent_edits() -> Result<()>
    {
        let dir = tempfile::tempdir()?;
        let root = dir.path().to_owned();
        let shelf = Shelf::read(root.clone())?.add("Clip", sample()?)?;
        let original = fs::read(root.join(INDEX))?;
        let mapping = commands::Mapping {
            title: "Save".into(),
            event: "Effect1".into(),
            aliases: vec!["Alias".into()],
            actions: vec![commands::Action {
                classes: Kind::Link.bit(),
                target: "Clip".into(),
                ..commands::Action::default()
            }],
            fallback: "@Idle_Blue".into(),
        };
        let saved = shelf.set_mappings(vec![mapping.clone()])?;
        assert_eq!(fs::read(root.join(INDEX))?, original);
        assert!(shelf.set_mappings(vec![]).is_err());
        assert!(shelf.remove("Clip", Kind::Link).is_err());
        let read = Shelf::read(root.clone())?;
        assert_eq!(read.library.mapping("Save", "Alias"), Some(&mapping));
        assert_eq!(read.library.mapping("save", "Alias"), None);
        assert_eq!(read.library.mapping("Save", "alias"), None);
        let newer = read.replace("Clip", edited()?)?;
        assert_eq!(newer.library.mappings(), &[mapping]);
        assert!(saved.set_mappings(vec![]).is_err());
        let cleared = newer.set_mappings(vec![])?;
        assert!(cleared.library.mappings().is_empty());
        assert!(Shelf::read(root.clone())?.library.mappings().is_empty());
        for data in [
            br#"{"version":2,"mappings":[]}"#.as_slice(),
            br#"{"version":1,"mappings":[],"path":"script"}"#,
            br#"{"version":1,"mappings":[{"title":"Game","event":"X","actions":[]}]}"#,
            &vec![b' '; commands::MAX_BYTES + 1],
        ] {
            fs::write(root.join(COMMANDS), data)?;
            assert!(Shelf::read(root.clone()).is_err());
            assert!(cleared.set_mappings(vec![]).is_err());
            assert_eq!(fs::read(root.join(COMMANDS))?, data);
        }
        Ok(())
    }

    #[test]
    fn replace_targets_one_kind_and_reclaims_only_the_last_reference() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path().to_owned();
        let link = sample()?;
        let headset = Arc::new(Animation::from_frames(
            Kind::Headset,
            1,
            5,
            [(animation::MIN_FRAME_DURATION, vec![[5; 3]; 5])],
        )?);
        let original = Shelf::read(root.clone())?
            .add("Hit", link.clone())?
            .add("Hit", headset.clone())?
            .add("Other", link.clone())?;
        let old = file(&root, &digest(&link.encode()));
        let new = edited()?;
        assert!(original.replace("Other", headset.clone()).is_err());
        assert!(original.replace("Missing", new.clone()).is_err());
        assert!(original.replace("Hit_OFF", new.clone()).is_err());
        let saved = original.replace("Hit", new.clone())?;
        assert_eq!(fs::read(&old)?, link.encode());
        assert_eq!(
            original.library.clip("Hit", Kind::Link).unwrap().encode(),
            link.encode()
        );
        assert_eq!(
            saved.library.clip("Hit", Kind::Link).unwrap().encode(),
            new.encode()
        );
        assert!(Arc::ptr_eq(
            saved.library.clip("Hit", Kind::Headset).unwrap(),
            &headset
        ));
        let saved = saved.replace("Other", new.clone())?;
        assert!(!old.exists());
        saved.replace("Other", new.clone())?;
        let reopened = Shelf::read(root)?;
        assert_eq!(reopened.library.clips().count(), 3);
        for name in ["Hit", "Other"] {
            assert_eq!(
                reopened.library.clip(name, Kind::Link).unwrap().encode(),
                new.encode()
            );
        }
        assert_eq!(
            reopened
                .library
                .clip("Hit", Kind::Headset)
                .unwrap()
                .encode(),
            headset.encode()
        );
        Ok(())
    }

    #[test]
    fn replace_checks_the_lock_index_and_both_content_files() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path().to_owned();
        let stale = Shelf::read(root.clone())?.add("Hit", sample()?)?;
        let shelf = stale.add("Other", sample()?)?;
        let old = file(&root, &shelf.index.clips[0].content);
        let new = file(&root, &digest(&edited()?.encode()));
        let before = fs::read(root.join(INDEX))?;
        assert!(
            stale
                .replace("Hit", edited()?)
                .is_err_and(|e| e.to_string() == CHANGED)
        );
        let held = shelf.lock()?;
        assert!(shelf.replace("Hit", edited()?).is_err());
        drop(held);
        assert!(!new.exists());
        fs::write(&new, b"occupied")?;
        assert!(shelf.replace("Hit", edited()?).is_err());
        assert_eq!(fs::read(&new)?, b"occupied");
        assert_eq!(fs::read(&old)?, sample()?.encode());
        fs::write(&new, edited()?.encode())?;
        fs::write(&old, b"modified")?;
        assert!(shelf.replace("Hit", edited()?).is_err());
        assert_eq!(fs::read(&old)?, b"modified");
        assert_eq!(fs::read(root.join(INDEX))?, before);
        Ok(())
    }

    #[test]
    fn a_late_index_edit_prevents_publication_and_old_content_cleanup() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path().to_owned();
        let shelf = Shelf::read(root.clone())?.add("Hit", sample()?)?;
        let old = &shelf.index.clips[0].content;
        let mut index = shelf.index.clone();
        let mut library = Library::default();
        let new = edited()?;
        let id = digest(&new.encode());
        index.clips[0].content = id.clone();
        assert!(library.add("Hit", new.clone()));
        let _lock = shelf.lock()?;
        shelf.stage(&id, &new.encode())?;
        // An outside editor ignores the lock between staging and publication.
        let mut concurrent = fs::read(root.join(INDEX))?;
        concurrent.push(b'\n');
        fs::write(root.join(INDEX), &concurrent)?;
        assert!(shelf.publish(index, library, Some(old)).is_err());
        assert_eq!(fs::read(root.join(INDEX))?, concurrent);
        assert_eq!(fs::read(file(&root, old))?, sample()?.encode());
        assert!(Shelf::read(root).is_ok());
        Ok(())
    }

    #[test]
    fn a_full_library_can_replace_an_existing_binding() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path().to_owned();
        let bytes = sample()?.encode();
        let content = digest(&bytes);
        let index = Index {
            version: 1,
            clips: (0..MAX_CLIPS)
                .map(|i| Entry {
                    name: format!("Event{i}"),
                    content: content.clone(),
                })
                .collect(),
        };
        fs::write(file(&root, &content), bytes)?;
        fs::write(root.join(INDEX), serde_json::to_vec(&index)?)?;
        let shelf = Shelf::read(root.clone())?;
        assert!(shelf.add("Extra", edited()?).is_err());
        shelf.replace("Event0", edited()?)?;
        let saved = Shelf::read(root)?;
        assert_eq!(saved.library.clips().count(), MAX_CLIPS);
        assert_eq!(
            saved.library.clip("Event0", Kind::Link).unwrap().encode(),
            edited()?.encode()
        );
        Ok(())
    }
    #[test]
    fn load_share_delete_and_export_are_persistent_and_non_destructive() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path().join("test");
        let clip = sample()?;
        let saved = export(dir.path(), &clip)?;
        let other = export(dir.path(), &clip)?;
        assert_ne!(saved, other);
        let shelf = Shelf::read(root.clone())?;
        assert!(!root.exists());
        let s = shelf.add("戦い", clip.clone())?;
        assert!(shelf.add("Stale", clip.clone()).is_err());
        assert!(s.add("戦い", clip.clone()).is_err());
        s.add("One_ON", clip.clone())?;
        let s = Shelf::read(root.clone())?;
        assert_eq!(s.library.clips().count(), 2);
        let path = file(&root, &s.index.clips[0].content);
        let s = s.remove("戦い", Kind::Link)?;
        assert!(path.exists());
        s.remove("One_ON", Kind::Link)?;
        assert!(!path.exists());
        assert_eq!(Shelf::read(root)?.library.clips().count(), 0);
        assert_eq!(import(&saved)?.encode(), clip.encode());
        assert_eq!(import(&other)?.encode(), clip.encode());
        Ok(())
    }
    #[test]
    fn foreign_indices_and_modified_objects_cannot_redirect_a_remove() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path().to_owned();
        let shelf = Shelf::read(root.clone())?.add("One", sample()?)?;
        let path = file(&root, &shelf.index.clips[0].content);
        fs::write(&path, b"other bytes")?;
        assert!(shelf.remove("One", Kind::Link).is_err());
        assert!(Shelf::read(root.clone()).is_err());
        assert_eq!(fs::read(&path)?, b"other bytes");
        fs::write(
            root.join(INDEX),
            br#"{"version":1,"clips":[{"name":"One","content":"../other"}]}"#,
        )?;
        assert!(Shelf::read(root).is_err());
        Ok(())
    }
}
