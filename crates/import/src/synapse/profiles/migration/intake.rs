//! Match features to exactly one profile on its originating device. A
//! filename, account serial or display name is never an assignment key.
use super::{
    doc::*,
    source::{Files, Kind},
    *,
};
use std::ops::Range;

type Key = (u16, String);

#[derive(Default)]
struct Index {
    root: Option<u16>,
    profiles: BTreeMap<Key, Option<usize>>,
    seen: BTreeSet<(usize, &'static str)>,
    roots: BTreeMap<(usize, String), Vec<&'static str>>,
    scenes: BTreeMap<String, Option<Range<usize>>>,
    studio_bytes: usize,
    mappings: usize,
}

fn device(bytes: &[u8]) -> Result<u16> {
    let text = decode(bytes)?;
    let doc = doc::parse(&text)?;
    let root = doc.root_element();
    ensure!(root.has_tag_name("Device"), INVALID);
    let pid = number(root, "Product_ID")?;
    ensure!(pid != 0, INVALID);
    if let Some(t) = opt(root, "Type")?
        && let Some(p) = PRODUCTS.get(&pid)
    {
        let expected = match p.family {
            "Mouse" => "1",
            "Keyboard" => "2",
            "Keypad" => "4",
            _ => t,
        };
        ensure!(t == expected, INVALID);
    }
    Ok(pid)
}

fn item(pid: Option<u16>, bytes: &[u8], count: &mut usize) -> Result<DeviceProfile> {
    let text = decode(bytes)?;
    let doc = doc::parse(&text)?;
    let root = doc.root_element();
    ensure!(root.has_tag_name("Profile"), INVALID);
    let Some(pid) = pid else {
        return synapse2::profile(root, count);
    };
    let name = label(root, "Name")?;
    let guid = id(root, "ProfileId")?;
    let product = PRODUCTS.get(&pid);
    let editor = crate::profile_file::editor_pid(pid).unwrap_or(pid);
    Ok(DeviceProfile {
        pid,
        name: name.into(),
        id: guid.into(),
        editor,
        supported: product.is_some_and(can_import),
        selected: false,
        features: Vec::new(),
        omitted: Vec::new(),
        skipped: 0,
        data: json!({"guid":guid,"name":name}),
    })
}

fn key(pid: u16, id: &str) -> Key {
    (pid, id.to_ascii_lowercase())
}

impl Index {
    fn headers(
        &mut self,
        files: &Files,
        out: &mut Source,
        cancel: &impl Fn() -> bool,
    ) -> Result<()> {
        let mut identities = BTreeSet::new();
        for (kind, bytes) in files.entries.values() {
            if let Kind::Device(pid) = kind {
                let value = device(bytes)?;
                ensure!(
                    pid.is_none_or(|p| p == value) && identities.insert(*pid),
                    INVALID
                );
                if pid.is_none() {
                    self.root = Some(value);
                }
            }
        }
        let mut editors = BTreeMap::<Key, usize>::new();
        ensure!(
            !identities.contains(&None)
                || !files.entries.values().any(|(kind, _)| matches!(
                    kind,
                    Kind::Device(Some(_)) | Kind::Profile(Some(_)) | Kind::Feature(Some(_), _)
                )),
            INVALID
        );
        for (kind, bytes) in files.entries.values() {
            let target = match kind {
                Kind::Profile(pid) => pid.or(self.root),
                Kind::LegacyProfile => None,
                _ => continue,
            };
            checkpoint(cancel)?;
            let mut row = match item(target, bytes, &mut self.mappings) {
                Ok(row) => row,
                Err(err) if err.is::<Capacity>() => return Err(err),
                Err(_) => {
                    out.skipped += 1;
                    continue;
                }
            };
            if target.is_none() {
                out.synapse2 = true;
            }
            ensure!(
                out.profiles.len() < crate::profile_file::MAX_PROFILES,
                LIMIT
            );
            let index = out.profiles.len();
            if let Some(other) = editors.insert(key(row.editor, &row.id), index) {
                row.supported = false;
                out.profiles[other].supported = false;
            }
            self.profiles
                .entry(key(row.pid, &row.id))
                .and_modify(|slot| *slot = None)
                .or_insert(Some(index));
            out.profiles.push(row);
        }
        Ok(())
    }

    fn feature(
        &mut self,
        out: &mut Source,
        pid: Option<u16>,
        id: &str,
        bytes: &[u8],
    ) -> Result<()> {
        let pid = pid.or(self.root).context(INVALID)?;
        let index = self
            .profiles
            .get(&key(pid, id))
            .copied()
            .flatten()
            .context(INVALID)?;
        let row = &mut out.profiles[index];
        let text = decode(bytes)?;
        let doc = doc::parse(&text)?;
        let root = doc.root_element();
        let tag = root.tag_name().name();
        let title =
            if tag.len() <= 64 && tag.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_') {
                tag
            } else {
                "XML"
            };
        if let Some(earlier) = self.roots.get(&(index, title.to_owned())) {
            for &name in earlier {
                row.data.as_object_mut().unwrap().remove(name);
            }
            row.features.retain(|name| name != title);
            row.omitted.push(title.into());
            row.skipped += 1;
            return Ok(());
        }
        let converted = if row.supported {
            features::convert(&PRODUCTS[&pid], root, &mut row.skipped).ok()
        } else {
            None
        };
        self.roots.insert(
            (index, title.into()),
            converted.iter().flatten().map(|(name, _)| *name).collect(),
        );
        let Some(fields) = converted.filter(|v| !v.is_empty()) else {
            row.omitted.push(title.into());
            return Ok(());
        };
        let mut accepted = false;
        for (name, value) in fields {
            if !self.seen.insert((index, name)) {
                row.data.as_object_mut().unwrap().remove(name);
                row.omitted.push(title.into());
                row.skipped += 1;
                continue;
            }
            if name == "mappings" || name == "keymaps" {
                self.mappings += root
                    .descendants()
                    .filter(|n| n.has_tag_name("Mapping"))
                    .count();
                ensure!(self.mappings <= 65_536, LIMIT);
            }
            row.data[name] = value;
            accepted = true;
        }
        if accepted {
            row.features.push(title.into());
        }
        Ok(())
    }

    fn scene(&mut self, out: &mut Source, bytes: &[u8]) -> Result<()> {
        let text = decode(bytes)?;
        self.studio_bytes += text.len();
        ensure!(self.studio_bytes <= 16 * 1024 * 1024, LIMIT);
        let doc = doc::parse(&text)?;
        let root = doc.root_element();
        let slot = id(root, "Guid")
            .ok()
            .map(|guid| self.scenes.entry(guid.into()));
        let start = out.scenes.len();
        let title = label(root, "Name")?;
        let rows = exchange::legacy_profile(text.as_bytes());
        let mut range = None;
        if let Ok(rows) = rows {
            ensure!(rows.len() + start <= 256, LIMIT);
            out.scenes.extend(rows);
            range = Some(start..out.scenes.len());
        } else {
            ensure!(start < 256, LIMIT);
            out.scenes.push(exchange::Entry {
                title: title.into(),
                data: None,
                selected: false,
                notes: ["Unsupported Synapse 3 lighting profile.".into()].into(),
            });
            out.skipped += 1;
        }
        if let Some(slot) = slot {
            slot.and_modify(|old| *old = None).or_insert(range);
        }
        Ok(())
    }
}

impl Source {
    pub fn read(path: &Path, cancel: impl Fn() -> bool) -> Result<Self> {
        let files = Files::read(path, &cancel)?;
        let mut out = Self {
            archive: files.archive,
            skipped: files.skipped,
            ..Self::default()
        };
        let mut index = Index::default();
        index.headers(&files, &mut out, &cancel)?;
        ensure!(!files.expects_synapse2 || out.synapse2, INVALID);
        if out.synapse2 {
            // Only this one Synapse 2 snapshot may resolve its macro UUIDs.
            // Never give a Synapse 3 record a Synapse 2 caller or vice versa.
            ensure!(
                files.entries.values().all(|(kind, _)| matches!(
                    kind,
                    Kind::Profile(None) | Kind::LegacyProfile | Kind::Macro
                )),
                INVALID
            );
        }
        let mut records = Vec::new();
        let mut ambiguous = BTreeSet::new();
        let mut games = games::Index::default();
        for (name, (kind, bytes)) in files.entries {
            checkpoint(&cancel)?;
            let result = match kind {
                Kind::Device(_) | Kind::Profile(_) | Kind::LegacyProfile => continue,
                Kind::Feature(pid, id) => index.feature(&mut out, pid, &id, &bytes),
                Kind::Macro if out.synapse2 => synapse2::read_macro(&name, &bytes, &mut ambiguous)
                    .map(|record| records.push(record)),
                Kind::Macro => decode(&bytes)
                    .and_then(|text| xml::parse_member("Emily3", &name, text.as_bytes(), true))
                    .map(|rows| records.extend(rows)),
                Kind::Lighting => index.scene(&mut out, &bytes),
                Kind::Link => games.add(&bytes),
            };
            if let Err(e) = result {
                if e.is::<Capacity>() {
                    return Err(e);
                }
                out.skipped += 1;
            }
            ensure!(records.len() <= synapse::sources::MAX_FILES, LIMIT);
        }
        checkpoint(&cancel)?;
        out.sequences(records)?;
        if out.synapse2 {
            synapse2::resolve(&mut out, &ambiguous);
            return Ok(out);
        }
        for (i, row) in out.profiles.iter_mut().enumerate() {
            let data = &mut row.data;
            if index
                .roots
                .contains_key(&(i, "HighSpeedPollingRate".into()))
            {
                if data.get("pollingRateWireless").is_none() {
                    // A damaged receiver record cannot inherit the wired rate.
                    data["pollingRateWireless"] = Value::Null;
                }
            } else if data["pollingRate"].is_number() {
                data["pollingRateWireless"] = data["pollingRate"].clone();
            }
            if row.supported {
                checkpoint(&cancel)?;
                row.supported = ["mappings", "keymaps"]
                    .into_iter()
                    .any(|k| data[k].as_array().is_some_and(|a| !a.is_empty()))
                    || !settings::Settings::draft(&PRODUCTS[&row.pid], data, None)
                        .0
                        .is_empty();
            }
        }
        out.games = games.resolve(&out.profiles, &index.scenes);
        Ok(out)
    }
}
