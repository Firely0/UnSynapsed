//! A backup contains portable data for one workspace. Stage a fresh
//! library independently of the destination before offering any changes.
use super::*;
use crate::{
    catalog::saved,
    model::{Light, default_route, reuse},
};
use unsynapsed_engine::studio::{Timeline, exchange};

mod archive;
mod merge;
mod policy;
#[cfg(test)]
mod tests;

pub use archive::{EXTENSION, preview, preview_cancellable, restore_folder, review_cancellable};
pub use merge::{Destination, Merged};

const MAX_ENTRIES: usize = 4096;

/// Present stable categories without copying parser input or file paths
/// from an untrusted file into the UI.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Problem {
    Inventory,
    Malformed,
    Version,
    TooLarge,
}

impl std::fmt::Display for Problem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Inventory => "Invalid backup inventory",
            Self::Malformed => "Invalid backup data",
            Self::Version => "Unsupported backup version",
            Self::TooLarge => "Backup exceeds 16 MiB",
        })
    }
}

impl std::error::Error for Problem {}

pub fn problem(error: &anyhow::Error) -> Problem {
    error.downcast_ref().copied().unwrap_or(Problem::Malformed)
}

fn checkpoint(cancelled: &dyn Fn() -> bool) -> Result<()> {
    ensure!(!cancelled(), "Backup cancelled");
    Ok(())
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Counts {
    pub profiles: usize,
    pub macros: usize,
    pub scenes: usize,
}
impl Counts {
    pub fn empty(self) -> bool {
        self == Self::default()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Omissions {
    pub entries: Counts,
    pub assignments: usize,
    pub settings: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    Profile(u16),
    Macro,
    Scene,
}

/// Canonical catalog editor. A dedicated product may have a separate
/// catalog connection for its Bluetooth drafts.
pub fn catalog_pid(model: u16) -> u16 {
    policy::product(model).map_or(model, |p| p.pid)
}

impl Kind {
    pub(crate) fn catalog(model: u16) -> Self {
        Self::Profile(catalog_pid(model))
    }

    fn profile(model: u16, item: &Item) -> Self {
        match item {
            Item::Device(_) => Self::Profile(model),
            Item::Controls(_) => Self::catalog(model),
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Status {
    Included,
    NameTaken,
    AddAs(String),
    Reuse(String),
    Duplicate,
    Unsupported(u16),
    Missing(String),
    Cycle(String),
    Excluded,
}

pub struct Row {
    pub kind: Kind,
    pub name: String,
    pub status: Status,
}

#[derive(Default)]
pub struct Report {
    pub included: Counts,
    pub omitted: Omissions,
    pub rows: Vec<Row>,
    pub unknown_routes: BTreeSet<u16>,
    pub conflicting_keymaps: BTreeSet<u8>,
}

/// Only compare names. A local macro, profile or scene must never be a
/// candidate for resolving a missing reference from an untrusted file.
#[derive(Default)]
pub struct Names(BTreeSet<(Kind, String)>);
impl Names {
    pub fn new(
        library: &Library,
        scenes: &BTreeMap<String, Light>,
        studio: &BTreeMap<String, Timeline>,
    ) -> Self {
        let mut names = BTreeSet::new();
        for p in &library.profiles {
            // The editor reserves legacy preview names for the corresponding
            // catalog model too, despite using exact names for stored records.
            let id = model_id(p.target).unwrap_or(crate::model::NAGA_V2);
            names.insert((Kind::Profile(id), p.name.to_ascii_lowercase()));
        }
        for (&id, set) in &library.products {
            let kind = Kind::catalog(id);
            names.extend(set.entries.keys().map(|n| (kind, n.to_ascii_lowercase())));
        }
        names.extend(library.macros.iter().map(|m| (Kind::Macro, m.name.clone())));
        names.extend(
            scenes
                .keys()
                .chain(studio.keys())
                .map(|n| (Kind::Scene, n.clone())),
        );
        Self(names)
    }
}

impl Report {
    fn profile_omissions(&mut self, skipped: Self) {
        self.omitted.settings += skipped.omitted.settings;
        self.omitted.assignments += skipped.omitted.assignments;
        self.unknown_routes.extend(skipped.unknown_routes);
        self.conflicting_keymaps.extend(skipped.conflicting_keymaps);
    }

    fn add(&mut self, kind: Kind, name: &str, status: Status) {
        let count = if matches!(status, Status::Included | Status::NameTaken) {
            &mut self.included
        } else {
            &mut self.omitted.entries
        };
        match kind {
            Kind::Profile(_) => count.profiles += 1,
            Kind::Macro => count.macros += 1,
            Kind::Scene => count.scenes += 1,
        }
        self.rows.push(Row {
            kind,
            name: name.to_owned(),
            status,
        });
    }
    fn staged(&mut self, names: &Names, kind: Kind, name: &str) {
        let key = match kind {
            Kind::Profile(_) => name.to_ascii_lowercase(),
            _ => name.to_owned(),
        };
        let status = if names.0.contains(&(kind, key)) {
            Status::NameTaken
        } else {
            Status::Included
        };
        self.add(kind, name, status);
    }
}

fn model_id(target: Target) -> Option<u16> {
    match target {
        Target::Mouse => Some(WIRED),
        Target::Dock => Some(DOCK),
        // Legacy dedicated V2 drafts have no portable device representation.
        Target::V2 => None,
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    version: u8,
    counts: Counts,
    omitted: Omissions,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Bundle {
    manifest: Manifest,
    // The native profile file's model-aware items share one macro table.
    profiles: Vec<(u16, Item)>,
    macros: Vec<Sequence>,
    folders: Folders,
    scenes: BTreeMap<String, Light>,
    studio: Option<exchange::Backup>,
}

/// The UI receives the exact, already verified bytes behind the review.
/// Its only operation on them is a no-clobber save in a chosen folder.
pub struct Export {
    pub report: Report,
    bytes: Vec<u8>,
}

/// A point-in-time editor copy. Omitted sequences still participate in
/// duplicate detection, without ever copying private commands or text.
pub struct Snapshot {
    library: Library,
    excluded: Vec<String>,
}

impl From<Library> for Snapshot {
    fn from(library: Library) -> Self {
        Self {
            library,
            excluded: Vec::new(),
        }
    }
}

pub fn snapshot(source: &Library) -> Snapshot {
    let mut library = Library {
        profiles: source.profiles.clone(),
        folders: source.folders.clone(),
        products: source
            .products
            .iter()
            .map(|(&model, p)| {
                (
                    model,
                    Profiles {
                        entries: p.entries.clone(),
                        settings: p.settings.clone(),
                        preferences: p.preferences.clone(),
                        stage_options: p.stage_options.clone(),
                        ..Default::default()
                    },
                )
            })
            .collect(),
        ..Default::default()
    };
    let mut excluded = vec![];
    for seq in &source.macros {
        if policy::portable_steps(seq) {
            library.macros.push(seq.clone());
        } else {
            excluded.push(seq.name.clone());
        }
    }
    Snapshot { library, excluded }
}

pub fn prepare(
    library: Library,
    scenes: BTreeMap<String, Light>,
    studio: BTreeMap<String, Timeline>,
) -> Result<Export> {
    prepare_cancellable(library, scenes, studio, || false)
}

pub fn prepare_cancellable(
    source: impl Into<Snapshot>,
    scenes: BTreeMap<String, Light>,
    studio: BTreeMap<String, Timeline>,
    cancelled: impl Fn() -> bool,
) -> Result<Export> {
    // A cancellation during retain must discard the whole snapshot, even
    // when the caller supplies a one-shot cancellation signal.
    let stopped = std::cell::Cell::new(false);
    let cancelled = || {
        stopped.set(stopped.get() || cancelled());
        stopped.get()
    };
    checkpoint(&cancelled)?;
    let Snapshot { library, excluded } = source.into();
    let mut report = Report::default();
    let mut macros = library.macros;
    let duplicates = duplicate_keys(
        macros
            .iter()
            .map(|m| m.name.clone())
            .chain(excluded.iter().cloned()),
    );
    for name in excluded {
        let status = if duplicates.contains(&name) {
            Status::Duplicate
        } else {
            Status::Excluded
        };
        report.add(Kind::Macro, &name, status);
    }
    macros.retain(|seq| {
        if cancelled() {
            return false;
        }
        let reason = if duplicates.contains(&seq.name) {
            Status::Duplicate
        } else if !policy::macro_allowed(seq) {
            Status::Excluded
        } else {
            return true;
        };
        report.add(Kind::Macro, &seq.name, reason);
        false
    });
    checkpoint(&cancelled)?;
    let linked = link_macros(&macros, &mut report);
    let mut profiles = vec![];
    for p in library.profiles {
        if let Some(id) = model_id(p.target) {
            profiles.push((id, Item::Device(Box::new(p))));
        } else {
            report.add(
                Kind::Profile(crate::model::NAGA_V2),
                &p.name,
                Status::Excluded,
            );
        }
    }
    for (id, mut set) in library.products {
        checkpoint(&cancelled)?;
        for (name, buttons) in set.entries {
            let c = Controls {
                settings: set.settings.remove(&name).unwrap_or_default(),
                preferences: set.preferences.remove(&name).unwrap_or_default(),
                stages: set.stage_options.remove(&name).unwrap_or_default(),
                name,
                buttons,
            };
            profiles.push((id, Item::Controls(Box::new(c))));
        }
    }
    let duplicates = ProfileNames::new(&mut profiles);
    let order = policy::map_order(&profiles);
    profiles.retain_mut(|(id, item)| {
        if cancelled() {
            return false;
        }
        let kind = Kind::profile(*id, item);
        if !policy::supported(*id, item) {
            report.add(kind, item.name(), Status::Unsupported(*id));
            return false;
        }
        if let Some(status) = duplicates.conflict(kind, item) {
            report.add(kind, item.name(), status);
            return false;
        }
        let mut skipped = Report::default();
        policy::retain_known_routes(item, &mut skipped);
        policy::assignments(item, *id, &linked, &mut skipped.omitted);
        policy::settings(item, *id, &mut skipped.omitted);
        policy::device_settings(item, &mut skipped.omitted, |pid, key, v| {
            !saved::accepts(pid, key, v)
        });
        if !policy::name(item.name(), 512) || policy::check(item, *id).is_err() {
            report.add(kind, item.name(), Status::Excluded);
            return false;
        }
        report.profile_omissions(skipped);
        true
    });
    checkpoint(&cancelled)?;
    policy::resolve_keymaps(&mut profiles, &order, &mut report);
    macros.retain(|m| linked.contains(&m.name));
    let mut scenes = scenes;
    let mut studio = studio;
    let duplicates = duplicate_keys(scenes.keys().chain(studio.keys()).cloned());
    scenes.retain(|name, light| {
        if duplicates.contains(name) {
            report.add(Kind::Scene, name, Status::Duplicate);
        } else if !policy::scene(name, light) {
            report.add(Kind::Scene, name, Status::Excluded);
        } else {
            return true;
        }
        false
    });
    studio.retain(|name, t| {
        if cancelled() {
            return false;
        }
        if duplicates.contains(name) {
            report.add(Kind::Scene, name, Status::Duplicate);
        } else if let Some(id) = policy::unsupported_output(t) {
            report.add(Kind::Scene, name, Status::Unsupported(id));
        } else if !policy::name(name, 512) || t.validate().is_err() {
            report.add(Kind::Scene, name, Status::Excluded);
        } else {
            return true;
        }
        false
    });
    checkpoint(&cancelled)?;
    let counts = Counts {
        profiles: profiles.len(),
        macros: macros.len(),
        scenes: scenes.len() + studio.len(),
    };
    ensure!(
        counts.profiles <= MAX_ENTRIES
            && counts.macros <= MAX_ENTRIES
            && scenes.len() <= 256
            && studio.len() <= 256,
        Problem::Inventory
    );
    if counts.empty() {
        return Ok(Export {
            report,
            bytes: vec![],
        });
    }
    let bundle = Bundle {
        manifest: Manifest {
            version: 1,
            counts,
            omitted: report.omitted,
        },
        profiles,
        folders: library.folders.subset(&macros),
        macros,
        scenes,
        studio: (!studio.is_empty())
            .then(|| exchange::Backup::new(studio))
            .transpose()?,
    };
    checkpoint(&cancelled)?;
    let bytes = archive::encode(&bundle)?;
    drop(bundle);
    checkpoint(&cancelled)?;
    let checked = archive::decode_with(&bytes, &cancelled)?
        .stage_on(&Names::default(), saved::accepts, &cancelled)?
        .report;
    ensure!(checked.included == counts, "Backup failed verification");
    report.included = checked.included;
    report.rows.extend(checked.rows);
    Ok(Export { report, bytes })
}

fn duplicate_keys<T: Ord>(keys: impl IntoIterator<Item = T>) -> BTreeSet<T> {
    let mut seen = BTreeSet::new();
    let mut duplicates = BTreeSet::new();
    for key in keys {
        if seen.contains(&key) {
            duplicates.insert(key);
        } else {
            seen.insert(key);
        }
    }
    duplicates
}

#[derive(Default)]
struct Occurrences {
    complete: usize,
    partial: usize,
}

struct ProfileNames(BTreeMap<(Kind, String), Occurrences>);

impl ProfileNames {
    // Model-aware imports rename the reserved live-editor labels. Resolve
    // them first so a resulting collision can never silently merge two rows.
    fn new(profiles: &mut [(u16, Item)]) -> Self {
        let mut names = Self(BTreeMap::new());
        for (id, item) in profiles {
            if !policy::supported(*id, item) {
                continue;
            }
            if let Item::Device(p) = item {
                p.disambiguate_import();
            }
            let key = (Kind::profile(*id, item), item.name().to_owned());
            let count = names.0.entry(key).or_default();
            if policy::unknown_route(item).is_some() {
                count.partial += 1;
            } else {
                count.complete += 1;
            }
        }
        names
    }

    // Prefer the only complete record over a same-named variant requiring
    // an unknown connection. Never guess between two equivalent candidates.
    fn conflict(&self, kind: Kind, item: &Item) -> Option<Status> {
        let n = self.0.get(&(kind, item.name().to_owned()))?;
        if n.complete > 0
            && let Some(pid) = policy::unknown_route(item)
        {
            return Some(Status::Unsupported(pid));
        }
        (n.complete > 1 || (n.complete == 0 && n.partial > 1)).then_some(Status::Duplicate)
    }
}

fn link_macros(macros: &[Sequence], report: &mut Report) -> BTreeSet<String> {
    let duplicates = duplicate_keys(macros.iter().map(|m| m.name.as_str()));
    let linked = reuse::linkable(macros);
    // Explain the first blocking call in each macro. Follow each edge at
    // most once and avoid recursion on untrusted chains.
    let blocked: BTreeMap<_, _> = macros
        .iter()
        .filter(|m| !linked.contains(m.name.as_str()) && !duplicates.contains(m.name.as_str()))
        .filter_map(|m| {
            m.steps.iter().find_map(|s| match s {
                Step::Macro(name) if !linked.contains(name.as_str()) => {
                    Some((m.name.as_str(), name.as_str()))
                }
                _ => None,
            })
        })
        .collect();
    let mut seen = BTreeSet::new();
    let mut cycles = BTreeSet::new();
    for &start in blocked.keys() {
        let mut path = Vec::new();
        let mut node = start;
        while let Some(&next) = blocked.get(node) {
            if !seen.insert(node) {
                if let Some(i) = path.iter().position(|&name| name == node) {
                    cycles.extend(path[i..].iter().copied());
                }
                break;
            }
            path.push(node);
            node = next;
        }
    }
    for seq in macros.iter().filter(|m| !linked.contains(m.name.as_str())) {
        let cause = if duplicates.contains(seq.name.as_str()) {
            Status::Duplicate
        } else if let Some(&name) = blocked.get(seq.name.as_str()) {
            if cycles.contains(seq.name.as_str()) {
                Status::Cycle(name.to_owned())
            } else {
                Status::Missing(name.to_owned())
            }
        } else {
            Status::Excluded
        };
        report.add(Kind::Macro, &seq.name, cause);
    }
    linked.into_iter().map(str::to_owned).collect()
}

#[derive(Default)]
pub struct Restore {
    pub library: Library,
    pub scenes: BTreeMap<String, Light>,
    pub studio: BTreeMap<String, Timeline>,
    pub report: Report,
}

impl Bundle {
    #[cfg(test)]
    fn stage(self, existing: &Names) -> Result<Restore> {
        self.stage_on(existing, saved::accepts, &|| false)
    }
    fn stage_on(
        mut self,
        existing: &Names,
        available: impl Fn(u16, &str, Value) -> bool,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Restore> {
        checkpoint(cancelled)?;
        let mut trial = Restore::default();
        let lib = &mut trial.library;
        let report = &mut trial.report;
        let studio = self
            .studio
            .map(exchange::Backup::into_timelines)
            .transpose()?
            .unwrap_or_default();
        let counts = self.manifest.counts;
        let omitted = self.manifest.omitted;
        ensure!(
            self.profiles.len() <= MAX_ENTRIES
                && self.macros.len() <= MAX_ENTRIES
                && self.scenes.len() <= 256,
            Problem::Inventory
        );
        // A mismatched manifest is damaged even if every list fits.
        ensure!(
            !counts.empty()
                && counts.profiles == self.profiles.len()
                && counts.macros == self.macros.len()
                && counts.scenes == self.scenes.len() + studio.len()
                && [
                    omitted.entries.profiles,
                    omitted.entries.macros,
                    omitted.entries.scenes,
                    omitted.assignments,
                    omitted.settings
                ]
                .into_iter()
                .all(|n| n <= 1_000_000),
            Problem::Malformed
        );
        report.omitted = omitted;
        self.folders.validate(&self.macros)?;
        let mut macros = self.macros;
        for seq in &macros {
            checkpoint(cancelled)?;
            ensure!(policy::macro_allowed(seq), "Invalid backup macro");
        }
        let linked = link_macros(&macros, report);
        macros.retain(|m| linked.contains(&m.name));
        lib.folders = self.folders.subset(&macros);
        if !macros.is_empty() {
            crate::synapse::validate_backup(&macros, &lib.folders)?;
        }
        // A fresh library needs no aliases. Keep the editor's order.
        lib.macros = macros;
        for seq in &lib.macros {
            report.staged(existing, Kind::Macro, &seq.name);
        }
        ensure!(
            self.profiles
                .iter()
                .all(|(_, p)| policy::name(p.name(), 512)),
            "Invalid backup profile name"
        );
        let duplicates = ProfileNames::new(&mut self.profiles);
        let order = policy::map_order(&self.profiles);
        let mut eligible = Vec::new();
        let mut totals = BTreeMap::new();
        for (id, mut item) in self.profiles {
            checkpoint(cancelled)?;
            let kind = Kind::profile(id, &item);
            let count = totals.entry(kind).or_insert(0);
            *count += 1;
            ensure!(*count <= 512, Problem::Inventory);
            if !policy::supported(id, &item) {
                report.add(kind, item.name(), Status::Unsupported(id));
                continue;
            }
            // Check private settings even on entries that will be skipped
            // for a naming conflict or unresolved macro.
            let conflict = duplicates.conflict(kind, &item);
            let mut omissions = Omissions::default();
            policy::settings(&mut item, id, &mut omissions);
            ensure!(
                omissions == Omissions::default(),
                "Unexpected private profile data"
            );
            let mut skipped = Report::default();
            policy::retain_known_routes(&mut item, &mut skipped);
            policy::device_settings(&mut item, &mut skipped.omitted, |pid, key, v| {
                !available(pid, key, v) && saved::platform_setting(pid, key, v)
            });
            policy::check(&item, id)?;
            if let Some(status) = conflict {
                report.add(kind, item.name(), status);
                continue;
            }
            let references = item.references();
            ensure!(
                references.iter().all(|name| policy::name(name, 99)),
                "Invalid macro reference"
            );
            if let Some(missing) = references.into_iter().find(|m| !linked.contains(*m)) {
                report.add(kind, item.name(), Status::Missing(missing.to_owned()));
                continue;
            }
            report.profile_omissions(skipped);
            eligible.push((id, item));
        }
        policy::resolve_keymaps(&mut eligible, &order, report);
        for (id, item) in eligible {
            // Validate the complete library once, after all inserts.
            report.staged(existing, Kind::profile(id, &item), item.name());
            match item {
                Item::Device(p) => lib.profiles.push(*p),
                Item::Controls(c) => {
                    let set = lib.products.entry(id).or_insert_with(|| Profiles {
                        selected: c.name.clone(),
                        entries: BTreeMap::new(),
                        ..Default::default()
                    });
                    c.insert_fresh(set);
                }
            }
        }
        let duplicates = duplicate_keys(self.scenes.keys().chain(studio.keys()).cloned());
        for (name, light) in self.scenes {
            ensure!(policy::scene(&name, &light), "Invalid lighting scene");
            if duplicates.contains(&name) {
                report.add(Kind::Scene, &name, Status::Duplicate);
                continue;
            }
            report.staged(existing, Kind::Scene, &name);
            trial.scenes.insert(name, light);
        }
        for (name, timeline) in studio {
            checkpoint(cancelled)?;
            ensure!(policy::name(&name, 512), "Invalid timeline name");
            let unsupported = policy::unsupported_output(&timeline);
            if unsupported.is_none() {
                timeline.validate()?;
            }
            if duplicates.contains(&name) {
                report.add(Kind::Scene, &name, Status::Duplicate);
                continue;
            }
            if let Some(id) = unsupported {
                report.add(Kind::Scene, &name, Status::Unsupported(id));
                continue;
            }
            report.staged(existing, Kind::Scene, &name);
            trial.studio.insert(name, timeline);
        }
        checkpoint(cancelled)?;
        lib.validate(default_route().model)?;
        checkpoint(cancelled)?;
        // Put skipped rows and collisions before the first page of clean
        // entries, including when a workspace contains thousands of macros.
        report.rows.sort_by_key(|entry| match entry.status {
            Status::Included => 2,
            Status::NameTaken => 1,
            _ => 0,
        });
        Ok(trial)
    }
}
