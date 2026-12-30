//! Local-only profile and macro migration. Never calls a device or executes a macro.
mod archive;
mod batch;
pub mod catalog;
mod folders;
#[cfg(any(target_os = "macos", test))]
mod mac_store;
pub mod profiles;
pub mod sources;
mod store;
use crate::model::folders::Folders;
mod editor_rows;
pub(crate) mod json;
mod multimedia;
mod prepared;
mod value;
mod vendors;
mod xml;
use crate::{
    bindings::{MacroPart, Sequence, Step, keycodes::scan, parts::Layout},
    model::{Library, Model},
};
use anyhow::{Context, Result, bail, ensure};
pub use prepared::Prepared;
use serde_json::Value;
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};
pub use xml::export::{standalone as standalone_xml, write as export_xml};
const STORE_PATH: &str =
    "Razer/RazerAppEngine/User Data/Default/IndexedDB/https_apps.razer.com_0.indexeddb.leveldb";
// AppEngine 4.4.25.194 uses a separate production origin on macOS.
// Only the exact per-user store is eligible for automatic discovery.
const MAC_STORE_PATH: &str = "Library/Application Support/Razer/RazerAppEngine/User Data/Default/IndexedDB/https_apps-mac.razer.com_0.indexeddb.leveldb";

/// A display hint for the original or copied store. Never use it to
/// authorize reads or decide whether a database is valid.
pub fn app_engine_label(path: &Path) -> &'static str {
    if path.file_name() == Path::new(MAC_STORE_PATH).file_name() {
        "Synapse 4 · macOS"
    } else if path.file_name() == Path::new(STORE_PATH).file_name() {
        "Synapse 4 · Windows"
    } else {
        "Synapse 4"
    }
}

pub fn default_store() -> Result<PathBuf> {
    if cfg!(target_os = "macos") {
        return std::env::var_os("HOME")
            .and_then(|home| sources::app_engine(Path::new(&home), true))
            .context("Choose a macro file or a copied Synapse database directory");
    }
    Ok(PathBuf::from(
        std::env::var_os("LOCALAPPDATA")
            .context("Choose a macro file or a copied Synapse database directory")?,
    )
    .join(STORE_PATH))
}
#[cfg(test)]
pub fn read(paths: &[PathBuf]) -> Result<Vec<Sequence>> {
    Ok(read_group(paths)?.drafts)
}
pub struct Group {
    pub drafts: Vec<Sequence>,
    folders: Folders,
    pub warnings: Vec<String>,
    /// Excluded Synapse macros require an interactive review of the rest.
    pub skipped: usize,
}
/// The macro JSON exporter and the workspace backup share the same draft
/// and folder limits. Neither operation expands events or starts playback.
pub fn validate_backup(macros: &[Sequence], folders: &Folders) -> Result<()> {
    ensure!(
        (1..=4096).contains(&macros.len()),
        "Export 1–4096 macros at a time"
    );
    ensure!(
        macros.iter().all(|m| !m.name.trim().is_empty()
            && m.name.len() <= 99
            && !m.name.contains('\0')
            && m.steps.len() <= 100_000),
        "Export needs a valid name and at most 100,000 events per macro"
    );
    for m in macros {
        m.validate_structure()?;
    }
    Sequence::dependency_order(macros, macros)?;
    folders.validate(macros)
}

pub fn verify_backup(path: &Path, macros: &[Sequence], folders: &Folders) -> Result<()> {
    let restored = read_group(&[path.to_owned()]).context("Could not read the new backup")?;
    ensure!(
        restored.drafts == macros && &restored.folders == folders && restored.warnings.is_empty(),
        "Could not verify macro actions and folders. The export was cancelled."
    );
    Ok(())
}

pub fn read_group(paths: &[PathBuf]) -> Result<Group> {
    read_group_cancellable(paths, || false)
}

pub fn read_group_cancellable(paths: &[PathBuf], cancelled: impl Fn() -> bool) -> Result<Group> {
    Prepared::open(paths, &cancelled)?.read(cancelled)
}

fn read_prepared(mut selection: Prepared, cancelled: impl Fn() -> bool) -> Result<Group> {
    let mut warnings = vec![];
    let mut batch = batch::Batch::default();
    let mut xml = vec![];
    let mut engine = vec![];
    for (i, path) in selection.paths.iter().enumerate() {
        ensure!(!cancelled(), "Import cancelled");
        let mut folders = Folders::default();
        let group = if let Some(share) = selection.shares.remove(&i) {
            share.read(&mut batch, &mut folders, &mut warnings)
        } else {
            read_one(
                path,
                &mut batch,
                &mut xml,
                &mut engine,
                &mut folders,
                &mut warnings,
                &mut selection.budget,
            )
        }
        .with_context(|| {
            format!(
                "Could not import {}",
                path.file_name().unwrap_or_default().to_string_lossy()
            )
        })?;
        batch.add(group, folders, xml.len() + engine.len())?;
    }
    ensure!(!cancelled(), "Import cancelled");
    for records in xml::by_store(xml) {
        ensure!(!cancelled(), "Import cancelled");
        let mut folders = Folders::default();
        let drafts = finish_xml(&mut batch, records, &mut folders, &mut warnings)?;
        batch.add(drafts, folders, engine.len())?;
    }
    let mut folders = Folders::default();
    ensure!(!cancelled(), "Import cancelled");
    let drafts = review_records(&mut batch, &engine, &mut folders, &mut warnings)?;
    batch.add(drafts, folders, 0)?;
    batch.finish(warnings)
}

fn finish_xml(
    batch: &mut batch::Batch,
    records: Vec<xml::Record>,
    folders: &mut Folders,
    warnings: &mut Vec<String>,
) -> Result<Vec<Sequence>> {
    xml::attach_folders(&records, folders);
    for record in records.iter().filter(|r| !r.is_folder) {
        if record.uncertain_keys {
            warnings.push(format!("“{}” has versionless XML key codes that can mean different keys. These rows use virtual keys. Check them in the editor before assigning.", record.name));
        }
    }
    batch.review(xml::candidates(&records), warnings)
}

fn read_one(
    path: &Path,
    batch: &mut batch::Batch,
    xml: &mut Vec<xml::Record>,
    engine: &mut Vec<Value>,
    folders: &mut Folders,
    warnings: &mut Vec<String>,
    budget: &mut usize,
) -> Result<Vec<Sequence>> {
    if path.is_dir() {
        ensure!(
            sources::database_folder(path),
            "Choose a Synapse database or a regular macro folder"
        );
        let (records, groups, notes) = store::capture(path, |reader| {
            let mut notes = vec![];
            let records = reader.read("macros", &mut notes)?;
            let groups = reader.read("editorProfiles", &mut notes);
            Ok((records, groups, notes))
        })?;
        warnings.extend(notes);
        let drafts = review_records(batch, &records, folders, warnings)?;
        match groups.and_then(|rows| folders::from_records(&rows, &records)) {
            Ok(source) => folders.import(&source, &drafts, None),
            Err(e) => warnings.push(format!("Could not load macro folders · {e:#}")),
        }
        return Ok(drafts);
    }
    #[cfg(target_os = "macos")]
    if mac_store::installed().as_deref() == Some(path) {
        let len = path.symlink_metadata()?.len();
        ensure!(
            vendors::regular(path) && len <= store::LIMIT.min(*budget) as u64,
            "Invalid or oversized Synapse 2 store"
        );
        *budget -= len as usize;
        return mac_store::read(path, warnings);
    }
    let bytes = vendors::read(path, budget)?;
    if bytes.starts_with(b"PK\x03\x04") {
        let mut entries = vec![];
        archive::read(path, &bytes, &mut entries, budget)?;
        return finish_xml(batch, entries, folders, warnings);
    }
    if let Some(macros) = vendors::parse(path, &bytes, warnings, budget)? {
        return Ok(macros);
    }
    if is_xml(path) || bytes.trim_ascii_start().starts_with(b"<") {
        xml.extend(xml::parse_file(path, &bytes)?);
        return Ok(vec![]);
    }
    // A batch can retain loose records until every reference is resolved.
    // Keep the selectors shallow enough for the enclosing library format.
    if let Err(error) = batch.json.check(&bytes) {
        ensure!(
            !error.is::<json::TooLarge>(),
            "Macro file or selection is too large"
        );
        return Err(error);
    }
    let mut doc: Value = serde_json::from_slice(&bytes)?;
    if doc.get("appEngine").is_some() || doc["macroEvents"].is_array() {
        engine.push(doc);
        return Ok(vec![]);
    }
    let records = doc
        .as_array()
        .or_else(|| doc["macros"].as_array())
        .context("No macro list")?;
    if records.first().is_some_and(|x| x.get("steps").is_some()) {
        // Local drafts may be unfinished, including temporarily unpaired keys.
        // Validate hardware constraints only when checking or writing to a mouse.
        ensure!(
            records.len() <= sources::MAX_FILES,
            "Too many macros in one import"
        );
        ensure!(
            records
                .iter()
                .all(|m| m["steps"].as_array().is_none_or(|v| v.len() <= 100_000)),
            "Too many rows in this draft"
        );
        let rows = if doc.is_array() {
            doc.take()
        } else {
            doc["macros"].take()
        };
        let mut drafts: Vec<Sequence> = serde_json::from_value(rows)?;
        ensure!(
            drafts
                .iter()
                .all(|m| !m.name.trim().is_empty() && !m.name.contains('\0') && m.name.len() <= 99),
            "Invalid draft name"
        );
        for draft in &drafts {
            draft
                .validate_structure()
                .with_context(|| format!("Macro “{}”", draft.name))?;
        }
        Sequence::dependency_order(&drafts, &drafts)?;
        if crate::bindings::switch::clear_local_approvals(&mut drafts) {
            warnings.push(crate::bindings::switch::REVIEW_LOCAL.into());
        }
        if let Some(folder_data) = doc.get_mut("folders") {
            let source: Folders = serde_json::from_value(folder_data.take())?;
            source.validate(&drafts)?;
            folders.import(&source, &drafts, None);
        }
        return Ok(drafts);
    }
    review_records(batch, records, folders, warnings)
}

fn review_records(
    batch: &mut batch::Batch,
    records: &[Value],
    folders: &mut Folders,
    warnings: &mut Vec<String>,
) -> Result<Vec<Sequence>> {
    ensure!(
        records.len() <= sources::MAX_FILES,
        "Too many macros in one import"
    );
    let mut count = 0;
    for record in records {
        let sizes = ["events", "pressEvents", "holdEvents", "releaseEvents"]
            .map(|key| record["appEngine"][key].as_array().map_or(0, Vec::len));
        let rows = record["macroEvents"].as_array().map_or(0, Vec::len);
        ensure!(rows <= 100_000, "Too many editor rows");
        ensure!(
            sizes.iter().sum::<usize>() <= 100_000,
            "Too many playback events"
        );
        count += rows.max(sizes.iter().sum());
        ensure!(count <= 1_000_000, "Too many macro events in one import");
    }
    let names = MacroNames::records(records);
    let drafts = batch.review(candidates(records, &names), warnings)?;
    // Do not transfer recording settings from a rejected namesake.
    for record in records {
        if let Some(name) = record["name"].as_str()
            && names.counts.get(name) == Some(&1)
        {
            folders.set_delay_mode(name, delay_mode(record));
        }
    }
    Ok(drafts)
}

fn delay_mode(record: &Value) -> u8 {
    let mode = &record["delaySetting"];
    match mode.as_str() {
        Some("recordDelayTime" | "1") => 1,
        Some("randomized" | "2") => 2,
        Some("noDelay" | "3") => 3,
        _ => mode.as_u64().filter(|n| *n <= 3).unwrap_or(0) as u8,
    }
}
fn is_xml(path: &Path) -> bool {
    path.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("xml"))
}

fn candidates<'a>(
    records: &'a [Value],
    names: &MacroNames<'_>,
) -> impl Iterator<Item = (&'a str, Result<Sequence>)> {
    records.iter().map(move |m| {
        let name = m["name"].as_str();
        (
            name.unwrap_or("?"),
            name.context("Missing macro name")
                .and_then(|name| decode_record(name, m, |id| names.resolve(id))),
        )
    })
}

#[cfg(test)]
fn convert(records: &[Value]) -> Result<Vec<Sequence>> {
    candidates(records, &MacroNames::records(records))
        .map(|(_, candidate)| candidate)
        .collect()
}

/// Stage all changes on a copy, and only replace the editor state after an
/// atomic save and read-back. Reimporting identical macros is a no-op.
pub fn merge_preview(lib: &Library, group: Group) -> Result<(Library, String)> {
    merge_selected(lib, &group, &Default::default())
}

pub fn merge_selected(
    lib: &Library,
    group: &Group,
    choices: &crate::model::reuse::Choices,
) -> Result<(Library, String)> {
    let Group {
        drafts: seqs,
        folders,
        warnings,
        ..
    } = group;
    let mut next = lib.clone();
    let n = seqs.len();
    let steps: usize = seqs.iter().map(|s| s.steps.len()).sum();
    let names = next.merge_group(seqs, choices)?;
    let new = &next.macros[lib.macros.len()..];
    let added = new.len();
    next.folders.import(folders, new, Some(&names));
    let mut report = format!(
        "{n} macros · {steps} steps · {added} added · {} already saved or reused. Device unchanged.",
        n - added
    );
    for seq in seqs {
        let inactive = seq
            .steps
            .iter()
            .filter(|s| matches!(s, Step::LegacyMacro(_)))
            .count();
        if inactive > 0 {
            let label = if inactive == 1 { "call" } else { "calls" };
            report.push_str(&format!("\n“{}” has {inactive} inactive macro {label}. Select each target in the editor to confirm it.", seq.name));
        }
    }
    for note in warnings {
        report.push('\n');
        report.push_str(note);
    }
    Ok((next, report))
}

pub fn merge(lib: &mut Library, model: &Model, seqs: Group) -> Result<String> {
    ensure!(
        seqs.skipped == 0,
        "Some macros could not be imported. Review the remaining macros in UnSynapsed before saving. {}",
        seqs.warnings.join("\n")
    );
    let (next, report) = merge_preview(lib, seqs)?;
    if next != *lib {
        next.save(model, lib)?;
        *lib = next;
    }
    Ok(report)
}

// Nested macros are saved by name. A source GUID must identify
// exactly one record and that name must also identify exactly one macro.
struct MacroNames<'a> {
    ids: BTreeMap<&'a str, Option<&'a str>>,
    counts: BTreeMap<&'a str, usize>,
}
impl<'a> MacroNames<'a> {
    fn records(records: &'a [Value]) -> Self {
        Self::new(
            records
                .iter()
                .map(|m| (m["guid"].as_str(), m["name"].as_str())),
        )
    }

    fn new(entries: impl Iterator<Item = (Option<&'a str>, Option<&'a str>)>) -> Self {
        let mut ids = BTreeMap::new();
        let mut counts = BTreeMap::new();
        for (id, name) in entries {
            if let Some(id) = id.filter(|s| !s.trim().is_empty()) {
                ids.entry(id).and_modify(|old| *old = None).or_insert(name);
            }
            if let Some(name) = name {
                *counts.entry(name).or_default() += 1;
            }
        }
        Self { ids, counts }
    }

    fn resolve(&self, id: &str) -> Result<Step> {
        let name = self
            .ids
            .get(id)
            .copied()
            .flatten()
            .filter(|name| {
                name.len() <= 99 && !name.trim().is_empty() && self.counts.get(name) == Some(&1)
            })
            .context(
                "Missing or ambiguous nested macro. Import the uniquely named macros together",
            )?;
        Ok(Step::Macro(name.to_owned()))
    }
}

fn record_layout(m: &Value) -> Result<Layout> {
    let kind = [
        &m["macroType"],
        &m["macroEvents"][0]["recordProfile"]["macroType"],
        &m["macroPlaybackOption"],
    ];
    let named = |n: u8, name: &str| {
        kind.iter()
            .any(|v| **v == n || v.as_str().is_some_and(|s| s.eq_ignore_ascii_case(name)))
    };
    let phased = named(2, "phased")
        || m["macroPlaybackOption"] == "PhasedMacro"
        || ["pressEvents", "holdEvents", "releaseEvents"]
            .iter()
            .any(|k| m["appEngine"][*k].is_array());
    let sequence = named(1, "sequence");
    ensure!(!(phased && sequence), "Conflicting macro types");
    Ok(if phased {
        Layout::Phased
    } else if sequence {
        Layout::Sequence
    } else {
        Layout::Standard
    })
}

fn engine_groups(layout: Layout) -> &'static [(Option<MacroPart>, &'static str)] {
    if layout == Layout::Phased {
        &[
            (Some(MacroPart::Press), "pressEvents"),
            (Some(MacroPart::Hold), "holdEvents"),
            (Some(MacroPart::Release), "releaseEvents"),
        ]
    } else {
        &[(None, "events")]
    }
}

// Some exports retain editor-only actions with an empty playback array.
// Use one source consistently for both the rows and their nested references.
fn uses_editor(m: &Value) -> bool {
    let Some(rows) = m["macroEvents"].as_array() else {
        return false;
    };
    let engine = &m["appEngine"];
    engine.is_null()
        || (engine.is_object()
            && rows
                .iter()
                .any(|row| matches!(row["Type"].as_u64(), Some(8 | 9 | 11)))
            && ["events", "pressEvents", "holdEvents", "releaseEvents"]
                .iter()
                .all(|&k| engine[k].is_null() || engine[k].as_array().is_some_and(Vec::is_empty)))
}
fn from_engine(name: &str, m: &Value, records: &[Value]) -> Result<Sequence> {
    let names = std::cell::LazyCell::new(|| MacroNames::records(records));
    decode_record(name, m, |id| names.resolve(id))
}

fn decode_record(
    name: &str,
    m: &Value,
    resolve: impl Fn(&str) -> Result<Step>,
) -> Result<Sequence> {
    let engine = &m["appEngine"];
    if uses_editor(m) {
        return editor_rows::decode(name, m, resolve);
    }
    let layout = record_layout(m)?;
    let mut steps = Vec::new();
    let mut mask = 0;
    let mut media = multimedia::Press::default();
    for &(section, property) in engine_groups(layout) {
        let events = engine[property]
            .as_array()
            .with_context(|| format!("Missing Razer playback events ({property})"))?;
        ensure!(
            steps.len() + events.len() <= 100_000,
            "Too many playback events"
        );
        if let Some(phase) = section {
            steps.push(Step::Part(phase));
        }
        for (i, e) in events.iter().enumerate() {
            let num = |key: &str| {
                e[key]
                    .as_i64()
                    .with_context(|| format!("Event {} has invalid {key}", i + 1))
            };
            let step = match e["type"].as_str().context("Missing event type")? {
                "keyboard" => {
                    let flag = num("flag")?;
                    ensure!((0..=3).contains(&flag), "Unexpected keyboard flags");
                    let code = num("scancode")?;
                    if let Some(id) = multimedia::scan(code, flag & 2 != 0) {
                        media.event(id, flag & 1 == 0)?
                    } else {
                        let k = scan(code, flag & 2 != 0)?;
                        if flag & 1 == 0 {
                            Step::Down(k)
                        } else {
                            Step::Up(k)
                        }
                    }
                }
                "delay" => Step::Delay(num("ms")?.try_into()?),
                "randomDelay" => {
                    Step::RandomDelay(num("minMs")?.try_into()?, num("maxMs")?.try_into()?)
                }
                "loop" => match num("flag")? {
                    0 => Step::LoopStart(match e["repeat"].as_str() {
                        Some(count) => count.parse()?,
                        None => num("repeat")?.try_into()?,
                    }),
                    1 => Step::LoopEnd,
                    _ => bail!("Unknown loop marker at event {}", i + 1),
                },
                "clipboard" if e["id"] == "text" => Step::Text(
                    e["text"]
                        .as_str()
                        .context("Missing clipboard text")?
                        .to_owned(),
                ),
                "switchProfile" | "navigateProfile" | "interdevice"
                    if e["type"] != "interdevice"
                        || matches!(
                            e["value"]["type"].as_str(),
                            Some("switchProfile" | "navigateProfile")
                        ) =>
                {
                    review_switch(false, e.clone())?
                }
                "audio" => multimedia::audio(e)?,
                "launch" => launch(e)?,
                "macro" => {
                    ensure!(num("flag")? == 0, "Unsupported nested macro playback");
                    resolve(e["guid"].as_str().context("Missing nested macro GUID")?)?
                }
                "mouseMove" => {
                    let (x, y) = (num("x")?, num("y")?);
                    match engine["mouseMoveType"].as_str() {
                        Some("absolute") => Step::Cursor(x.try_into()?, y.try_into()?),
                        Some("foreground") => Step::Foreground(x.try_into()?, y.try_into()?),
                        Some("relative") => Step::Offset(x.try_into()?, y.try_into()?),
                        _ => anyhow::bail!("Unknown pointer tracking mode"),
                    }
                }
                "mouse" => match num("id")? {
                    axis @ (1024 | 2048) => {
                        let delta = num("data")?;
                        // Native playback can represent -120 as an unsigned 16-bit value.
                        ensure!(
                            matches!(delta, 120 | -120 | 65416),
                            "Unsupported wheel distance"
                        );
                        if axis == 1024 {
                            Step::Wheel(delta == 120)
                        } else {
                            Step::HorizontalWheel(delta == 120)
                        }
                    }
                    op => {
                        let (button, down) = match op {
                            1 => (0, true),
                            2 => (0, false),
                            4 => (1, true),
                            8 => (1, false),
                            16 => (2, true),
                            32 => (2, false),
                            64 | 128 => (3, op == 64),
                            256 | 512 => (4, op == 256),
                            _ => bail!("Unsupported mouse operation {op}"),
                        };
                        mouse(&mut mask, button, down)?
                    }
                },
                other => bail!("Unsupported action {other} at event {}", i + 1),
            };
            steps.push(step);
        }
        if layout != Layout::Phased
            && let Some(rows) = m["macroEvents"].as_array()
            && rows
                .iter()
                .any(|row| row["Type"] == 2 && row["MouseEvent"]["MouseButton"] == 5)
            && let Some(marked) = double_click_rows(rows, events, &steps)
        {
            steps = marked;
        }
    }
    media.idle()?;
    if let Some(grouped) = editor_rows::motion_groups(&steps, &m["macroEvents"]) {
        steps = grouped;
    } else {
        crate::bindings::motion::collect(&mut steps, 0, false);
    }
    if layout == Layout::Sequence {
        steps = crate::bindings::parts::commands(&steps)?;
        if steps.is_empty() {
            steps.push(Step::Part(MacroPart::Sequence));
        }
    }
    checked(name, steps)
}

// Only restore the editable pair when the source explicitly identifies it
// and the engine contains the exact double-click sequence. If the editor and
// engine generations differ, retain the original playback events verbatim.
fn double_click_rows(rows: &[Value], events: &[Value], steps: &[Step]) -> Option<Vec<Step>> {
    let mut out = Vec::new();
    let mut i = 0;
    let mut pressed = false;
    for row in rows {
        if row["Type"] == "actionBar" {
            continue;
        }
        while events
            .get(i)
            .is_some_and(|e| e["type"] == "delay" && e["kind"] == "virtual")
        {
            out.push(steps[i].clone());
            i += 1;
        }
        if row["Type"] == 2 && row["MouseEvent"]["MouseButton"] == 5 {
            let state = row["MouseEvent"]["State"].as_u64()?;
            if state == 0 && !pressed {
                let [
                    Step::Buttons(a),
                    Step::Buttons(b),
                    Step::Delay(10),
                    Step::Buttons(c),
                    Step::Buttons(d),
                ] = steps.get(i..i + 5)?
                else {
                    return None;
                };
                if a != c || b != d || *b & 1 != 0 || *a != (*b | 1) {
                    return None;
                }
                i += 5;
                pressed = true;
            } else if state == 1 && pressed {
                pressed = false;
            } else {
                return None;
            }
            out.push(Step::DoubleClick(pressed));
            continue;
        }
        let count = match (row["Type"].as_u64()?, steps.get(i)?) {
            (0, Step::Delay(_) | Step::RandomDelay(_, _))
            | (9, Step::Audio(_))
            | (1, Step::Down(_) | Step::Up(_) | Step::Media(_))
            | (2, Step::Buttons(_) | Step::Wheel(_) | Step::HorizontalWheel(_))
            | (6, Step::LoopStart(_) | Step::LoopEnd)
            | (7, Step::Macro(_)) => 1,
            (4, Step::Text(_)) | (5, Step::RunCommand(_)) | (10, Step::Launch { .. })
                if matches!(steps.get(i + 1), Some(Step::Delay(_))) =>
            {
                2
            }
            _ => return None,
        };
        out.extend_from_slice(steps.get(i..i + count)?);
        i += count;
    }
    if pressed
        || events[i..]
            .iter()
            .any(|e| e["type"] != "delay" || e["kind"] != "virtual")
    {
        return None;
    }
    out.extend_from_slice(&steps[i..]);
    Some(out)
}

// Preserve the editor action from Synapse's playback metadata. These are
// passive draft rows, never invocations of the path or command they contain.
fn launch(e: &Value) -> Result<Step> {
    let path = e["path"]
        .as_str()
        .filter(|v| !v.is_empty())
        .context("Missing launch path")?;
    if let Some(target) = e.get("pathToCheck") {
        let target = target
            .as_str()
            .filter(|v| !v.is_empty())
            .context("Invalid program path")?;
        ensure!(
            path == target || path == format!("cmd /c \"{target}\""),
            "Inconsistent program path"
        );
        return Ok(Step::Launch {
            website: false,
            target: target.to_owned(),
        });
    }
    if let Some(hidden) = e.get("startHidden") {
        let target = path
            .strip_prefix("cmd /c start \"\" \"")
            .and_then(|v| v.strip_suffix('"'))
            .filter(|v| !v.is_empty() && !v.contains('"') && hidden.as_bool() == Some(true))
            .context("Unsupported launch action")?;
        return Ok(Step::Launch {
            website: true,
            target: target.to_owned(),
        });
    }
    Ok(Step::RunCommand(path.to_owned()))
}

fn review_switch(lighting: bool, source: Value) -> Result<Step> {
    let action = crate::bindings::switch::Action::Choose { lighting, source };
    action.validate()?;
    Ok(Step::Switch(Box::new(action)))
}
fn checked(name: &str, steps: Vec<Step>) -> Result<Sequence> {
    ensure!(
        !name.trim().is_empty() && name.len() <= 99 && !name.contains('\0'),
        "Invalid name"
    );
    let seq = Sequence {
        name: name.to_owned(),
        steps,
    };
    seq.validate_structure()?;
    // A valid editor block can be empty, too large for flash, or contain
    // local-only actions. Preserve it without dropping any events. Still
    // reject unpaired input just as we would for a hardware-ready import.
    if seq.steps.iter().any(|step| {
        matches!(
            step,
            Step::LoopStart(_)
                | Step::Cursor(..)
                | Step::Path(_)
                | Step::Offset(..)
                | Step::Foreground(..)
                | Step::Part(_)
                | Step::RandomDelay(_, _)
                | Step::HorizontalWheel(_)
                | Step::Text(_)
                | Step::Audio(_)
                | Step::Switch(_)
                | Step::Launch { .. }
                | Step::RunCommand(_)
                | Step::Macro(_)
        )
    }) && seq.expanded_steps().is_err()
    {
        let mut keys = std::collections::BTreeSet::new();
        let mut buttons = 0;
        let mut double_click = false;
        for step in &seq.steps {
            match step {
                Step::Down(k) => ensure!(keys.insert(k), "Duplicate key press"),
                Step::Up(k) => ensure!(keys.remove(k), "Missing key press before release"),
                Step::Buttons(mask) => buttons = *mask,
                Step::DoubleClick(down) => {
                    ensure!(*down != double_click, "Unpaired double click");
                    double_click = *down;
                }
                _ => {}
            }
        }
        ensure!(
            keys.is_empty() && buttons == 0 && !double_click,
            "Unreleased key or mouse button"
        );
        return Ok(seq);
    }
    let data = seq.encode()?;
    ensure!(
        seq.matches_onboard(&Sequence::decode(seq.name.clone(), &data)?),
        "Hardware encoding would change the macro"
    );
    Ok(seq)
}
fn mouse(mask: &mut u8, key: u8, down: bool) -> Result<Step> {
    ensure!(key < 5, "Unknown mouse button");
    let bit = 1 << key;
    ensure!((*mask & bit == 0) == down, "Unpaired mouse event");
    *mask ^= bit;
    Ok(Step::Buttons(*mask))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::fs;

    #[test]
    fn selector_depth_is_checked_before_an_import_can_replace_the_current_library() -> Result<()> {
        let dir = tempfile::tempdir()?;
        unsynapsed_engine::simulation::with_library_root(dir.path(), || {
            let model = crate::model::default_route().model;
            let path = Library::path(model)?;
            assert_eq!(path.parent(), Some(dir.path()));
            let mut saved = Library::default();
            saved.macros.push(Sequence {
                name: "Existing".into(),
                steps: vec![Step::Delay(20)],
            });
            saved.save(model, &Library::default())?;
            let original = fs::read(&path)?;
            let input = dir.path().join("macros.json");
            let import = |depth| -> Result<Library> {
                let data = (0..depth).fold(Value::Null, |value, _| Value::Array(vec![value]));
                let selector = review_switch(false, json!({"selection":data}))?;
                let single = Sequence {
                    name: "Imported".into(),
                    steps: vec![selector],
                };
                fs::write(&input, serde_json::to_vec(&[single])?)?;
                let group = read_group(std::slice::from_ref(&input))?;
                let (next, _) = merge_preview(&saved, group)?;
                next.save(model, &saved)?;
                Ok(next)
            };
            assert!(
                import(64)
                    .unwrap_err()
                    .to_string()
                    .contains("Could not import")
            );
            assert_eq!(fs::read(path)?, original);
            let next = import(3)?;
            assert_eq!(next.macros.len(), 2);
            assert_eq!(Library::load(model)?, next);
            Ok(())
        })
    }

    #[test]
    fn playback_axis_takes_precedence_over_legacy_editor_ids() -> Result<()> {
        let m = json!({"name":"Axis","macroEvents":[{"Type":2,"MouseEvent":{"MouseButton":6}}],
        "appEngine":{"events":[
            {"type":"mouse","id":1024,"data":120},
            {"type":"mouse","id":1024,"data":65416},
            {"type":"mouse","id":2048,"data":-120},
            {"type":"mouse","id":2048,"data":120},
            {"type":"randomDelay","minMs":110,"maxMs":500}
        ]}});
        let seq = convert(&[m])?.remove(0);
        assert_eq!(
            seq.steps,
            [
                Step::Wheel(true),
                Step::Wheel(false),
                Step::HorizontalWheel(false),
                Step::HorizontalWheel(true),
                Step::RandomDelay(110, 500)
            ]
        );
        assert!(seq.encode().is_err());
        for event in [
            json!({"type":"mouse","id":2048,"data":1}),
            json!({"type":"randomDelay","minMs":600,"maxMs":500}),
            json!({"type":"randomDelay","minMs":0,"maxMs":5001}),
            json!({"type":"randomDelay","minMs":0}),
        ] {
            assert!(from_engine("Invalid", &json!({"appEngine":{"events":[event]}}), &[]).is_err());
        }
        Ok(())
    }

    #[test]
    fn explicit_double_click_metadata_cannot_reinterpret_an_ordinary_pair() -> Result<()> {
        let mut m = json!({"name":"Double","appEngine":{"events":[
            {"type":"mouse","id":1}, {"type":"mouse","id":2},
            {"type":"delay","ms":10}, {"type":"mouse","id":1}, {"type":"mouse","id":2}
        ]}});
        let original = from_engine("Double", &m, &[])?;
        assert_eq!(original.steps.len(), 5);
        m["macroEvents"] = json!([
            {"Type":"actionBar"},
            {"Type":2, "MouseEvent":{"MouseButton":5,"State":0}},
            {"Type":2, "MouseEvent":{"MouseButton":5,"State":1}}
        ]);
        let marked = from_engine("Double", &m, &[])?;
        assert_eq!(
            marked.steps,
            [Step::DoubleClick(true), Step::DoubleClick(false)]
        );
        assert_eq!(marked.encode()?, original.encode()?);
        let mut interleaved = m.clone();
        interleaved["appEngine"]["events"]
            .as_array_mut()
            .unwrap()
            .push(json!({"type":"delay","ms":45}));
        interleaved["macroEvents"]
            .as_array_mut()
            .unwrap()
            .insert(2, json!({"Type":0,"Number":"0.045"}));
        let timed = from_engine("Double", &interleaved, &[])?;
        assert_eq!(
            timed.steps,
            [
                Step::DoubleClick(true),
                Step::Delay(45),
                Step::DoubleClick(false)
            ]
        );
        let mut wire = original.steps;
        wire.push(Step::Delay(45));
        assert_eq!(timed.expanded_steps()?, wire);
        m["appEngine"]["events"][2]["ms"] = json!(25);
        let changed = from_engine("Double", &m, &[])?;
        assert_eq!(changed.steps[2], Step::Delay(25));
        assert_eq!(changed.steps.len(), 5);
        Ok(())
    }

    #[test]
    fn nested_references_in_separate_xml_or_json_files_use_the_original_guid() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        for (ext, caller, child) in [
            (
                "xml",
                r#"<Macro><Name>Parent</Name><MacroEvents><MacroEvent><Type>7</Type><Macro><guid>b</guid></Macro></MacroEvent></MacroEvents></Macro>"#,
                r#"<Macro><Name>Child</Name><Guid>b</Guid><MacroEvents><MacroEvent><Type>0</Type><Delay><delay>0.05</delay></Delay></MacroEvent></MacroEvents></Macro>"#,
            ),
            (
                "json",
                r#"{"name":"Parent","guid":"a","appEngine":{"events":[{"type":"macro","flag":0,"guid":"b"}]}}"#,
                r#"{"name":"Child","guid":"b","appEngine":{"events":[{"type":"delay","ms":50}]}}"#,
            ),
        ] {
            let a = tmp.path().join(format!("a.{ext}"));
            let b = tmp.path().join(format!("b.{ext}"));
            fs::write(&a, caller)?;
            assert!(read(std::slice::from_ref(&a)).is_err());
            fs::write(&b, child)?;
            let drafts = read(&[a, b])?;
            assert_eq!(drafts[0].steps, [Step::Macro("Child".into())]);
            assert_eq!(drafts[0].playable(&drafts)?.steps, [Step::Delay(50)]);
        }
        Ok(())
    }

    #[test]
    fn nested_references_require_unambiguous_guids_and_names() -> Result<()> {
        let caller = json!({"name":"Caller","guid":"a","appEngine":{"events":[
            {"type":"macro","flag":0,"guid":"b"}
        ]}});
        let child = json!({"name":"Target","guid":"b","appEngine":{"events":[
            {"type":"delay","ms":123}
        ]}});
        let macros = convert(&[caller.clone(), child.clone()])?;
        assert_eq!(macros[0].steps, [Step::Macro("Target".into())]);
        assert!(macros[0].encode().is_err());
        assert!(convert(std::slice::from_ref(&caller)).is_err());
        for (name, id) in [("Other", "b"), ("Target", "c")] {
            let mut duplicate = child.clone();
            duplicate["name"] = json!(name);
            duplicate["guid"] = json!(id);
            assert!(convert(&[caller.clone(), child.clone(), duplicate]).is_err());
        }
        Ok(())
    }

    #[test]
    fn native_loops_stay_editable_and_match_the_wire_events() -> Result<()> {
        let m = json!({"name":"Nested","appEngine":{"events":[
            {"type":"loop","flag":0,"repeat":"2"},
            {"type":"keyboard","scancode":30,"flag":0},
            {"type":"loop","flag":0,"repeat":3},
            {"type":"delay","ms":75},
            {"type":"loop","flag":1},
            {"type":"keyboard","scancode":30,"flag":1},
            {"type":"loop","flag":1}
        ]}});
        let seq = convert(&[m])?.remove(0);
        assert_eq!(
            seq.steps,
            [
                Step::LoopStart(2),
                Step::Down(4),
                Step::LoopStart(3),
                Step::Delay(75),
                Step::LoopEnd,
                Step::Up(4),
                Step::LoopEnd
            ]
        );
        let (data, count) = seq.encode_and_count()?;
        assert_eq!(count, 10);
        let onboard = Sequence::decode(seq.name.clone(), &data)?;
        assert!(seq.matches_onboard(&onboard));
        assert_eq!(seq.duration_range_ms().1, 450);
        Ok(())
    }

    #[test]
    fn structural_imports_preserve_local_only_rows_and_reject_malformed_events() -> Result<()> {
        let import =
            |events: Value| from_engine("Draft", &json!({"appEngine":{"events":events}}), &[]);
        let start = json!({"type":"loop","flag":0,"repeat":99_999});
        let end = json!({"type":"loop","flag":1});
        let delay = json!({"type":"delay","ms":1});
        for events in [json!([start, end]), json!([start, delay, end])] {
            let draft = import(events)?;
            assert_eq!(draft.steps[0], Step::LoopStart(99_999));
            assert!(draft.encode().is_err());
        }
        for events in [
            json!([start, delay]),
            json!([end]),
            json!([{"type":"loop","flag":2}]),
            json!([{"type":"loop","flag":0,"repeat":0}, end]),
            json!([{"type":"loop","flag":0,"repeat":100_000}, end]),
            json!([start, {"type":"unknown"}, end]),
            json!([start, {"type":"keyboard","scancode":30,"flag":0}, end]),
        ] {
            assert!(import(events).is_err());
        }
        let draft = import(json!([
            {"type":"clipboard","id":"text","text":"  美  "},
            {"type":"delay","ms":500},
            {"type":"launch","path":"example.exe","pathToCheck":"example.exe","startHidden":false},
            {"type":"launch","path":"cmd /c start \"\" \"https://example.org\"","startHidden":true},
            {"type":"launch","path":"echo example"}
        ]))?;
        assert_eq!(
            draft.steps,
            [
                Step::Text("  美  ".into()),
                Step::Delay(500),
                Step::Launch {
                    website: false,
                    target: "example.exe".into()
                },
                Step::Launch {
                    website: true,
                    target: "https://example.org".into()
                },
                Step::RunCommand("echo example".into())
            ]
        );
        assert!(draft.encode().is_err());
        Ok(())
    }

    #[test]
    fn local_backup_round_trip_preserves_empty_blocks_and_edits() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let path = tmp.path().join("drafts.json");
        let mut drafts = vec![Sequence {
            name: "Draft".into(),
            steps: vec![
                Step::LoopStart(99_999),
                Step::LoopEnd,
                Step::Down(0),
                Step::UnassignedMouse(false),
                Step::Text(" text ".into()),
                Step::RunCommand("echo example".into()),
            ],
        }];
        fs::write(&path, serde_json::to_vec(&json!({"macros":drafts}))?)?;
        assert_eq!(read(std::slice::from_ref(&path))?, drafts);
        drafts[0].steps.remove(0);
        fs::write(&path, serde_json::to_vec(&drafts)?)?;
        assert!(read(&[path]).is_err());
        Ok(())
    }

    #[test]
    fn native_events_preserve_order_and_extended_keys() {
        let m = json!({"name":"Résumé 2","appEngine":{"mouseMoveType":"absolute","events":[
            {"type":"keyboard","scancode":56,"flag":2},
            {"type":"delay","kind":"virtual","ms":11},
            {"type":"keyboard","scancode":56,"flag":3},
            {"type":"mouse","id":1},{"type":"mouse","id":4},
            {"type":"mouse","id":2},{"type":"mouse","id":8},
            {"type":"mouse","id":1024,"data":-120},{"type":"mouseMove","x":1,"y":65535}
        ]}});
        let seq = convert(&[m]).unwrap().remove(0);
        assert_eq!(seq.name, "Résumé 2");
        assert_eq!(
            seq.steps,
            [
                Step::Down(230),
                Step::Delay(11),
                Step::Up(230),
                Step::Buttons(1),
                Step::Buttons(3),
                Step::Buttons(2),
                Step::Buttons(0),
                Step::Wheel(false),
                Step::Cursor(1, 65535)
            ]
        );
    }
    #[test]
    fn unsupported_actions_fail_without_silent_omissions() {
        for event in [
            json!({"type":"launch"}),
            json!({"type":"mouseMove","x":1,"y":2}),
            json!({"type":"keyboard","scancode":44,"flag":0}),
        ] {
            let m =
                json!({"name":"Unusable","appEngine":{"events":[{"type":"delay","ms":500},event]}});
            assert!(convert(&[m]).is_err());
        }
    }
}

#[cfg(test)]
mod section_tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn preserve_phases_and_tracking_from_engine() -> Result<()> {
        use Step::*;
        let m = json!({"macroType":2,"appEngine":{
            "mouseMoveType":"relative",
            "pressEvents":[{"type":"keyboard","flag":0,"scancode":30}],
            "holdEvents":[{"type":"mouseMove","x":-27,"y":32}],
            "releaseEvents":[{"type":"keyboard","flag":1,"scancode":30}]
        }});
        let seq = from_engine("Draw", &m, &[])?;
        assert_eq!(
            seq.steps,
            [
                Part(MacroPart::Press),
                Down(4),
                Part(MacroPart::Hold),
                Offset(-27, 32),
                Part(MacroPart::Release),
                Up(4)
            ]
        );
        assert!(seq.encode().is_err());
        let m = json!({"appEngine":{"mouseMoveType":"foreground","events":[{"type":"mouseMove","x":1000,"y":41000}]}});
        assert_eq!(
            from_engine("Position", &m, &[])?.steps,
            [Foreground(1000, 41000)]
        );
        Ok(())
    }
    #[test]
    fn phased_editor_records_match_playback_without_mixing_edges() -> Result<()> {
        use Step::*;
        let mut m = json!({"playbackTiming":true,"macroEvents":[
            {"Type":"actionBar","recordProfile":{"macroType":2}},
            {"Type":2,"phase":2,"MouseEvent":{"MouseButton":0,"State":1}},
            {"Type":0,"phase":1,"Number":"0.033"},
            {"Type":2,"phase":0,"MouseEvent":{"MouseButton":0,"State":0}},
            {"Type":1,"phase":1,"KeyEvent":{"Makecode":65}}
        ]});
        let editor = from_engine("Draw", &m, &[])?;
        assert_eq!(
            editor.steps,
            [
                Part(MacroPart::Press),
                Buttons(1),
                Part(MacroPart::Hold),
                Delay(33),
                Down(4),
                Up(4),
                Part(MacroPart::Release),
                Buttons(0)
            ]
        );
        m["appEngine"] = json!({
            "pressEvents":[{"type":"mouse","id":1}],
            "holdEvents":[{"type":"delay","ms":33},{"type":"keyboard","flag":0,"scancode":30},{"type":"keyboard","flag":1,"scancode":30}],
            "releaseEvents":[{"type":"mouse","id":2}]
        });
        assert_eq!(editor, from_engine("Draw", &m, &[])?);
        Ok(())
    }
    #[test]
    fn phased_rows_require_valid_sections_and_retain_empty_phases() -> Result<()> {
        use Step::*;
        let mut m = json!({"macroPlaybackOption":"Phased","macroEvents":[{"Type":0,"phase":1,"Number":0.065}]});
        assert_eq!(
            from_engine("Hold", &m, &[])?.steps,
            [
                Part(MacroPart::Press),
                Part(MacroPart::Hold),
                Delay(65),
                Part(MacroPart::Release)
            ]
        );
        for invalid in [json!(null), json!(3), json!(-1), json!(1.5)] {
            m["macroEvents"][0]["phase"] = invalid;
            assert!(
                from_engine("Hold", &m, &[])
                    .unwrap_err()
                    .to_string()
                    .contains("Row 1")
            );
        }
        m["macroEvents"][0]["phase"] = json!(1);
        m["macroType"] = json!("Sequence");
        assert!(from_engine("Hold", &m, &[]).is_err());
        Ok(())
    }
    #[test]
    fn import_sequence_links_loop_groups_and_passive_actions_as_commands() -> Result<()> {
        use Step::*;
        let m = json!({"macroPlaybackOption":"Sequence","macroEvents":[
            {"Type":7,"guid":"c"},{"Type":6,"LoopEvent":{"State":0},"Number":2},
            {"Type":1,"KeyEvent":{"Makecode":65}},{"Type":6,"LoopEvent":{"State":1}},
            {"Type":4,"Text":"hello"},{"Type":5,"TextCommand":"example"},
            {"Type":2,"MouseEvent":{"MouseButton":5}}
        ]});
        let s = Part(MacroPart::Sequence);
        let imported = from_engine("Test", &m, &[json!({"name":"Child","guid":"c"})])?;
        assert_eq!(
            imported.steps,
            [
                s.clone(),
                Macro("Child".into()),
                s.clone(),
                LoopStart(2),
                Down(4),
                Up(4),
                LoopEnd,
                s.clone(),
                Text("hello".into()),
                s.clone(),
                RunCommand("example".into()),
                s,
                DoubleClick(true),
                DoubleClick(false)
            ]
        );
        assert!(imported.encode().is_err());
        Ok(())
    }
    #[test]
    fn preserve_sequence_type_on_migration() -> Result<()> {
        let m = json!({"macroType":"sequence","appEngine":{"events":[
            {"type":"keyboard","flag":0,"scancode":30},{"type":"keyboard","flag":1,"scancode":30},
            {"type":"mouse","id":1},{"type":"mouse","id":2}
        ]}});
        let seq = from_engine("Steps", &m, &[])?;
        assert_eq!(
            seq.steps
                .iter()
                .filter(|s| matches!(s, Step::Part(MacroPart::Sequence)))
                .count(),
            2
        );
        assert!(seq.encode().is_err());
        Ok(())
    }
}
