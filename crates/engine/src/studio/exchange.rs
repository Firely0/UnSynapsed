//! Local lighting files. Imports are data-only. A file can describe a set
//! of visual lights, but never a transport, endpoint or hardware address.
use super::*;
use anyhow::{Context, bail};
use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
};
pub mod animation;
mod chroma;
pub use chroma::legacy::legacy_profile;
const LIMIT: u64 = 16 * 1024 * 1024;
const PREVIEW: &str = " supports offline preview only in Studio.";
const SPLIT: &str = "This scene is split into separate timelines of up to 32 layers.";
const EXT: &str = "unsynapsed-lighting";

pub fn accepts(path: &Path) -> bool {
    path.extension()
        .is_some_and(|s| s.eq_ignore_ascii_case("ChromaEffects") || s.eq_ignore_ascii_case(EXT))
}
/// The native lighting payload, also embedded in a portable workspace backup.
/// A caller reading multiple entries validates each timeline independently.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Backup {
    version: u8,
    timelines: BTreeMap<String, Timeline>,
}
impl Backup {
    pub fn supports_version(version: u64) -> bool {
        matches!(version, 1..=6)
    }
    fn has_extra_gain(timelines: &BTreeMap<String, Timeline>) -> bool {
        timelines
            .values()
            .any(|t| t.layers.iter().any(|l| l.motion.extra_gain.is_some()))
    }
    fn has_key_toggles(timelines: &BTreeMap<String, Timeline>) -> bool {
        timelines
            .values()
            .any(|t| t.layers.iter().any(|l| l.motion.toggle_on_keys))
    }
    pub fn new(timelines: BTreeMap<String, Timeline>) -> Result<Self> {
        ensure!(
            (1..=256).contains(&timelines.len()),
            "Select 1 to 256 timelines."
        );
        for (name, t) in &timelines {
            ensure!(!name.trim().is_empty(), "Enter a name before exporting.");
            t.validate()?;
        }
        // Older readers ignore unknown timeline fields. Only require the new
        // format when importing as v1 would silently lose part of the scene.
        let version = if timelines.values().any(Timeline::has_extended_playback) {
            6
        } else if timelines.values().any(Timeline::has_orientation) {
            5
        } else if Self::has_extra_gain(&timelines) {
            4
        } else if Self::has_key_toggles(&timelines) {
            3
        } else if timelines.values().any(Timeline::has_ambient_settings) {
            2
        } else {
            1
        };
        Ok(Self { version, timelines })
    }

    pub fn into_timelines(self) -> Result<BTreeMap<String, Timeline>> {
        ensure!(
            Self::supports_version(self.version.into())
                && (self.version >= 6
                    || !self.timelines.values().any(Timeline::has_extended_playback))
                && (self.version >= 5 || !self.timelines.values().any(Timeline::has_orientation))
                && (self.version >= 4 || !Self::has_extra_gain(&self.timelines))
                && (self.version >= 3 || !Self::has_key_toggles(&self.timelines)),
            "Unsupported lighting backup version."
        );
        ensure!(
            (1..=256).contains(&self.timelines.len()),
            "Choose a backup with 1 to 256 timelines."
        );
        Ok(self.timelines)
    }
}

fn clean_label(name: &str, limit: usize) -> String {
    // Scene and pack names can be user-defined. Keep text, without invisible
    // direction overrides or line breaks that could disguise other rows.
    name.chars()
        .filter(|&c| {
            !c.is_control()
                && !matches!(c, '\u{061c}' | '\u{200b}' | '\u{200e}' | '\u{200f}'
                | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{feff}')
        })
        .take(limit)
        .collect::<String>()
        .trim()
        .to_owned()
}

pub struct Entry {
    pub title: String,
    pub data: Option<Timeline>,
    pub notes: BTreeSet<String>,
    pub selected: bool,
}
impl Entry {
    /// Show the scope of an import before any effect-specific warnings.
    pub fn review_notes(&self) -> impl Iterator<Item = &str> {
        self.notes
            .get(SPLIT)
            .into_iter()
            .chain(self.notes.iter().filter(|s| s.ends_with(PREVIEW)))
            .chain(
                self.notes
                    .iter()
                    .filter(|s| *s != SPLIT && !s.ends_with(PREVIEW)),
            )
            .map(String::as_str)
    }

    fn new(title: &str) -> Self {
        Self {
            title: clean_label(title, 96),
            data: None,
            notes: BTreeSet::new(),
            selected: false,
        }
    }
    fn finish(&mut self, t: Result<Timeline>) {
        match t.and_then(|t| {
            t.validate()?;
            Ok(t)
        }) {
            Ok(t) => {
                if t.button_triggered() {
                    self.notes.insert(trigger::INPUT_REVIEW.into());
                }
                for layer in &t.layers {
                    if let Some(out @ Output::Product(id)) = layer.target
                        && layer.preview_only()
                    {
                        let name = crate::catalog::PRODUCTS
                            .get(&id)
                            .filter(|p| p.model == id)
                            .map_or_else(|| String::from(out), |p| p.name.to_owned());
                        // A single regional drawing can be offline even
                        // when the same model has other playable layouts.
                        let name = match &layer.pixels {
                            Some(p) if !layout::design::preview_only(id) => {
                                format!("{name} ({})", p.layout)
                            }
                            _ => name,
                        };
                        self.notes.insert(format!("{name}{PREVIEW}"));
                    }
                    if layer.enabled() && layer.kind == Kind::Audio && !crate::meter::AVAILABLE {
                        self.notes
                            .insert("Audio Meter needs a compatible system audio meter.".into());
                    }
                }
                self.data = Some(t);
                self.selected = self.notes.is_empty();
            }
            Err(e) => {
                self.notes.insert(format!("{e:#}"));
            }
        }
    }
}

fn parse(bytes: &[u8], native: bool, xml_left: &mut u64) -> Result<Vec<Entry>> {
    let bytes = bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(bytes);
    if native {
        let b: Backup = serde_json::from_slice(bytes)?;
        Ok(b.into_timelines()?
            .into_iter()
            .map(|(name, t)| {
                let mut entry = Entry::new(&name);
                entry.finish(Ok(t));
                entry
            })
            .collect())
    } else if bytes.starts_with(b"PK") {
        chroma::legacy::read(bytes, xml_left)
    } else {
        chroma::parse(bytes)
    }
}

pub const MAX_FILES: usize = 32;
pub const BATCH_LIMIT: &str =
    "Drop up to 32 lighting files at once (16 MiB and 256 timelines total).";

/// Source headings belong to the review, never to the saved scene title.
#[derive(Default)]
pub struct Review {
    pub entries: Vec<Entry>,
    pub sources: BTreeMap<usize, String>,
}

/// A display label only. Keep the actual path separate for file I/O.
pub fn file_label(path: &Path) -> String {
    clean_label(&path.file_name().unwrap_or_default().to_string_lossy(), 128)
}

pub fn review(paths: &[PathBuf]) -> Result<Review> {
    ensure!((1..=MAX_FILES).contains(&paths.len()), BATCH_LIMIT);
    ensure!(
        paths.iter().all(|p| accepts(p) && crate::storage::local(p)),
        "Choose a local .ChromaEffects file or lighting backup."
    );
    // Separate budgets for bytes from disk and expanded Synapse 3 XML.
    // Never carry any partial changes into the user's library.
    let mut left = LIMIT;
    let mut xml_left = LIMIT;
    let mut out = Review::default();
    for path in paths {
        ensure!(
            fs::symlink_metadata(path)?.is_file(),
            "Choose a local .ChromaEffects file or lighting backup."
        );
        let mut bytes = Vec::new();
        fs::File::open(path)?
            .take(left + 1)
            .read_to_end(&mut bytes)?;
        let count = bytes.len() as u64;
        if paths.len() == 1 {
            ensure!(count <= LIMIT, "Choose a lighting file under 16 MiB.");
        }
        ensure!(count <= left, BATCH_LIMIT);
        left -= count;
        let native = path
            .extension()
            .is_some_and(|s| s.eq_ignore_ascii_case(EXT));
        let parsed = parse(&bytes, native, &mut xml_left);
        if paths.len() > 1 {
            let file = path.file_name().unwrap_or_default().to_string_lossy();
            let label = file_label(path);
            out.sources.insert(out.entries.len(), label);
            match parsed {
                Ok(mut rows) => {
                    for row in &mut rows {
                        row.selected = false;
                    }
                    out.entries.extend(rows);
                }
                Err(error) => {
                    let mut entry = Entry::new(&file);
                    entry.finish(Err(error));
                    out.entries.push(entry);
                }
            }
        } else {
            out.entries = parsed?;
        }
        ensure!(out.entries.len() <= 256, BATCH_LIMIT);
    }
    Ok(out)
}

/// Review a single file with the original selection defaults.
pub fn open(path: &Path) -> Result<Vec<Entry>> {
    Ok(review(&[path.to_owned()])?.entries)
}

pub fn export(folder: &Path, scenes: BTreeMap<String, Timeline>) -> Result<PathBuf> {
    ensure!(crate::storage::local(folder), "Choose a local folder.");
    let bytes = serde_json::to_vec(&Backup::new(scenes)?)?;
    ensure!(bytes.len() as u64 <= LIMIT, "Export fewer scenes at once.");
    fs::create_dir_all(folder)?;
    let mut temp = tempfile::NamedTempFile::new_in(folder)?;
    temp.write_all(&bytes)?;
    temp.as_file().sync_all()?;
    for n in 1..=1000 {
        let suffix = if n == 1 {
            String::new()
        } else {
            format!(" ({n})")
        };
        let path = folder.join(format!("UnSynapsed Lighting{suffix}.{EXT}"));
        match temp.persist_noclobber(&path) {
            Ok(_) => return Ok(path),
            Err(e) if e.error.kind() == std::io::ErrorKind::AlreadyExists => temp = e.file,
            Err(e) => return Err(e.error.into()),
        }
    }
    bail!("Choose a folder with fewer lighting backups.")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn long_periods_and_late_layers_require_an_extended_backup() -> Result<()> {
        let mut scene = Timeline {
            length: MAX_LENGTH,
            ..Default::default()
        };
        let mut late = Layer::new(Kind::Static, MAX_LENGTH);
        late.start = MAX_LENGTH - 100;
        late.stops = [(0, [1, 2, 3]), (1000, [1, 2, 3])].into();
        scene.layers.insert(0, late);
        assert_eq!(scene.sample(MAX_LENGTH - 101, 0, 0, None, 0.)?, [0; 3]);
        assert_eq!(scene.sample(MAX_LENGTH - 100, 0, 0, None, 0.)?, [1, 2, 3]);
        assert_eq!(
            scene.sample(MAX_LENGTH, 0, 0, None, 0.)?,
            scene.sample(0, 0, 0, None, 0.)?
        );
        let verify = |t: &Timeline| -> Result<()> {
            let mut backup = Backup::new([("Long".into(), t.clone())].into())?;
            assert_eq!(backup.version, 6);
            let copy: Backup = serde_json::from_slice(&serde_json::to_vec(&backup)?)?;
            assert_eq!(copy.into_timelines()?["Long"], *t);
            backup.version = 5;
            assert!(backup.into_timelines().is_err());
            Ok(())
        };
        verify(&scene)?;
        scene.length += 1;
        assert!(scene.validate().is_err());
        let mut short = Timeline::default();
        short.layers[0].motion.period = Some(MAX_LENGTH);
        verify(&short)?;
        short.layers[0].motion.period = Some(MAX_LENGTH + 1);
        assert!(short.validate().is_err());
        Ok(())
    }

    #[test]
    fn native_review_checks_each_output_even_without_a_drawing() -> Result<()> {
        use crate::catalog::{PRODUCTS, scenes};
        let live = |id| {
            PRODUCTS.values().any(|p| {
                p.model == id && !p.dedicated() && p.variant != "Shared" && scenes::candidate(p.pid)
            })
        };
        let layer = |id| {
            let mut l = Layer::new(Kind::Static, 4000);
            l.target = Some(Output::Product(id));
            l
        };
        let mut undrawn = 0;
        let mut available = 0;
        for model in PRODUCTS
            .values()
            .map(|p| p.model)
            .collect::<BTreeSet<_>>()
            .into_iter()
            .chain([0xffff])
        {
            let t = Timeline {
                layers: vec![layer(model)],
                ..Default::default()
            };
            let backup = Backup::new([("Review".to_owned(), t.clone())].into())?;
            let entries = parse(&serde_json::to_vec(&backup)?, true, &mut 0)?;
            let item = &entries[0];
            assert_eq!(item.data.as_ref(), Some(&t), "{model:04X}");
            assert_eq!(item.selected, live(model), "{model:04X}");
            assert_eq!(
                item.review_notes().any(|s| s.ends_with(PREVIEW)),
                !live(model)
            );
            if live(model) {
                available += 1;
            } else if layout::design::variants(model).next().is_none() {
                undrawn += 1;
            }
        }
        assert!(available > 0 && undrawn > 0);
        let mixed = Timeline {
            layers: vec![layer(0x021e), layer(0xffff)],
            ..Default::default()
        };
        let mut entry = Entry::new("Mixed");
        entry.finish(Ok(mixed.clone()));
        assert!(!entry.selected);
        assert_eq!(entry.data, Some(mixed));
        assert_eq!(
            entry.review_notes().collect::<Vec<_>>(),
            [format!("Product-FFFF{PREVIEW}")]
        );
        Ok(())
    }

    #[test]
    fn files_share_the_review_limits_and_cannot_disguise_following_rows() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("dusk\u{202e}.ChromaEffects");
        fs::write(&path, br#"{"profiles":[{}]}"#)?;
        let files = [path.clone(), path.clone()];
        assert_eq!(review(&files)?.sources[&0], "dusk.ChromaEffects");
        fs::write(
            &path,
            format!(r#"{{"profiles":[{}]}}"#, vec!["{}"; 129].join(",")),
        )?;
        assert_eq!(review(&files).err().unwrap().to_string(), BATCH_LIMIT);

        let large = dir.path().join("second.ChromaEffects");
        fs::File::create(&large)?.set_len(LIMIT)?;
        assert_eq!(
            review(&[path, large]).err().unwrap().to_string(),
            BATCH_LIMIT
        );
        Ok(())
    }

    #[test]
    fn backup_roundtrip_does_not_overwrite_other_files_or_use_scene_names_as_paths() -> Result<()> {
        let d = tempfile::tempdir()?;
        let mut t = Timeline::default();
        t.layers[0].motion.center = [126, 745];
        t.layers[0].folder = Some(Folder {
            name: "A".into(),
            visible: true,
        });
        let library = BTreeMap::from([("../Sun".into(), t.clone())]);
        let main = export(d.path(), library.clone())?;
        let next = export(d.path(), library)?;
        assert_ne!(main, next);
        assert_eq!(main.parent(), Some(d.path()));
        assert_eq!(
            serde_json::from_slice::<Backup>(&fs::read(&main)?)?.version,
            1
        );
        let entries = open(&main)?;
        assert_eq!(entries[0].data.as_ref(), Some(&t));
        assert!(entries[0].selected);
        let mut remaining = LIMIT;
        assert!(parse(br#"{"version":5,"timelines":{}}"#, true, &mut remaining).is_err());
        Ok(())
    }

    #[test]
    fn only_audio_meter_gains_above_200_require_the_new_lighting_reader() -> Result<()> {
        let mut t = Timeline::default();
        t.layers[0].change(Kind::Audio);
        for (gain, version) in [(100, 1), (200, 1), (201, 4), (800, 4)] {
            t.layers[0].motion.set_audio_gain(gain);
            let scenes = BTreeMap::from([("Meter".into(), t.clone())]);
            let saved = Backup::new(scenes.clone())?;
            assert_eq!(saved.version, version);
            let bytes = serde_json::to_vec(&saved)?;
            assert_eq!(
                serde_json::from_slice::<Backup>(&bytes)?.into_timelines()?,
                scenes
            );
            for old in 1..=3 {
                let mut old_view = serde_json::from_slice::<Backup>(&bytes)?;
                old_view.version = old;
                assert_eq!(old_view.into_timelines().is_ok(), gain <= 200);
            }
        }
        Ok(())
    }

    #[test]
    fn only_extended_exports_require_a_new_reader_and_never_request_a_screen() -> Result<()> {
        let d = tempfile::tempdir()?;
        let mut resized = Timeline::default();
        resized.positions.insert(Output::Product(0x226), [100, 20]);
        resized.extents.insert(Output::Product(0x226), [640, 130]);
        let edited = Timeline {
            ambient: Some(ambient::Preset {
                region: [25, 0, 65, 80],
                spatial: true,
                rate: ambient::Rate::TEN,
                tuning: Default::default(),
                overlay: Some((Blend::Normal, 75)),
            }),
            ..Default::default()
        };
        for extended in [resized, edited] {
            let scenes = BTreeMap::from([
                ("Ambient".into(), extended.clone()),
                ("Standard".into(), Timeline::default()),
            ]);
            let path = export(d.path(), scenes)?;
            let saved: Backup = serde_json::from_slice(&fs::read(&path)?)?;
            assert_eq!(saved.version, 2);
            let entries = open(&path)?;
            assert_eq!(entries.len(), 2);
            assert_eq!(entries[0].data.as_ref(), Some(&extended));
            assert!(
                entries
                    .into_iter()
                    .all(|e| e.selected && !Program::Layers(e.data.unwrap()).screen())
            );
        }
        Ok(())
    }
}
