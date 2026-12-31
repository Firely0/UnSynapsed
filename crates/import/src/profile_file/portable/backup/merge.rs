//! Add a validated backup without overwriting saved work or filling the
//! missing target of a local shortcut, lighting or playback approval.
use super::*;
use crate::bindings::switch::Action;
use crate::model::{NAGA_V2, switches};
mod pending;

pub struct Destination<'a> {
    pub library: &'a Library,
    pub scenes: &'a BTreeMap<String, Light>,
    pub studio: &'a BTreeMap<String, Timeline>,
    pub macro_links: BTreeSet<String>,
    /// The PID identifies the profile editor, just as in Kind::Profile.
    pub profile_linked: &'a dyn Fn(u16, &str) -> bool,
    pub scene_linked: &'a dyn Fn(&str) -> bool,
}

/// This library also contains local data. Keep the result separate so it
/// cannot be used to create a portable workspace.
pub struct Merged {
    pub library: Library,
    pub new_scenes: BTreeMap<String, Light>,
    pub new_studio: BTreeMap<String, Timeline>,
    pub report: Report,
    pub banks: Vec<(u16, String, String)>,
}

#[derive(Default)]
struct Links {
    profiles: BTreeMap<u16, BTreeSet<String>>,
    scenes: BTreeSet<String>,
}

impl Links {
    fn collect(lib: &Library, macros: &mut BTreeSet<String>) -> Self {
        let mut links = Self::default();
        for hint in &lib.pending_switches {
            for local in std::iter::once(&hint.source).chain(&hint.suggestion) {
                links
                    .profiles
                    .entry(local.model)
                    .or_default()
                    .insert(local.name.clone());
            }
        }
        for p in &lib.profiles {
            macros.extend(p.macro_names.values().cloned());
        }
        for (&target, name) in &lib.selected {
            if let Some(id) = model_id(target) {
                links.profiles.entry(id).or_default().insert(name.clone());
            }
        }
        links
            .profiles
            .entry(WIRED)
            .or_default()
            .extend(lib.onboard.values().cloned());
        for (&id, set) in &lib.products {
            macros.extend(
                set.entries
                    .values()
                    .flatten()
                    .flat_map(|layer| layer.values().filter_map(|a| a.name.clone())),
            );
            let group = links.profiles.entry(catalog_pid(id)).or_default();
            group.extend(
                set.onboard
                    .values()
                    .chain(set.keymaps.values().flat_map(|m| m.values()))
                    .chain(set.settings.keys())
                    .chain(set.preferences.keys())
                    .chain(set.stage_options.keys())
                    .chain([&set.selected])
                    .cloned(),
            );
        }
        for step in lib.macros.iter().flat_map(|m| &m.steps) {
            match step {
                Step::Macro(n) => {
                    macros.insert(n.clone());
                }
                Step::Switch(a) => match a.as_ref() {
                    Action::Local(local) => {
                        links
                            .profiles
                            .entry(local.model)
                            .or_default()
                            .insert(local.name.clone());
                        if let Some(s) = &local.scene {
                            links.scenes.insert(s.name.clone());
                        }
                    }
                    Action::Profile {
                        model, name, scene, ..
                    } => {
                        // A stored slot action includes no transport. Keep
                        // both names reserved if the model has two editors.
                        for pid in [*model, catalog_pid(*model)] {
                            links.profiles.entry(pid).or_default().insert(name.clone());
                        }
                        if let Some(s) = scene {
                            links.scenes.insert(s.name.clone());
                        }
                    }
                    Action::Lighting { name, .. } => {
                        links.scenes.insert(name.clone());
                    }
                    _ => {}
                },
                _ => {}
            }
        }
        links
    }
}

enum Candidate {
    Same,
    Occupied,
    Free,
}

#[derive(Default)]
struct Placements {
    rows: BTreeMap<(Kind, String), Status>,
    reserved: BTreeSet<(Kind, String)>,
}

impl Placements {
    // A generated alias may be the original name of another incoming item.
    // Even byte-identical profiles can be distinct game or switch targets.
    fn reserve(&mut self, kind: Kind, name: &str) {
        self.reserved.insert((kind, name.to_ascii_lowercase()));
    }

    fn available(&self, kind: Kind, original: &str, name: &str) -> bool {
        name == original || !self.reserved.contains(&(kind, name.to_ascii_lowercase()))
    }

    fn record(&mut self, kind: Kind, original: &str, name: &str, reused: bool) {
        let status = if reused {
            Status::Reuse(name.into())
        } else if name != original {
            Status::AddAs(name.into())
        } else {
            Status::Included
        };
        self.reserve(kind, name);
        self.rows.insert((kind, original.into()), status);
    }

    /// Stop at the first free alias. Reuse a numbered copy only when it
    /// is still identical after rewriting *all* nested and keypad links.
    fn choose(
        &mut self,
        kind: Kind,
        original: &str,
        base: &str,
        mut inspect: impl FnMut(&str) -> Candidate,
    ) -> Result<Option<String>> {
        let mut name = base.to_owned();
        for n in 2..=MAX_ENTRIES * 2 + 2 {
            let result = if self.available(kind, original, &name) {
                inspect(&name)
            } else {
                Candidate::Occupied
            };
            match result {
                Candidate::Same => {
                    self.record(kind, original, &name, true);
                    return Ok(None);
                }
                Candidate::Free => {
                    self.record(kind, original, &name, false);
                    return Ok(Some(name));
                }
                Candidate::Occupied => name = keymaps::numbered(base, n),
            }
        }
        Err(Problem::Inventory.into())
    }

    fn scenes<T: PartialEq>(
        &mut self,
        incoming: BTreeMap<String, T>,
        saved: &BTreeMap<String, T>,
        blocked: impl Fn(&str) -> bool,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<BTreeMap<String, T>> {
        let mut added = BTreeMap::new();
        for (original, item) in incoming {
            checkpoint(cancelled)?;
            let name = self.choose(Kind::Scene, &original, &original, |name| {
                match saved.get(name).or_else(|| added.get(name)) {
                    Some(local) if local == &item => Candidate::Same,
                    Some(_) => Candidate::Occupied,
                    None if blocked(name) => Candidate::Occupied,
                    None => Candidate::Free,
                }
            })?;
            if let Some(name) = name {
                added.insert(name, item);
            }
        }
        Ok(added)
    }

    fn finish(mut self, report: &mut Report) -> Result<()> {
        for row in &mut report.rows {
            if matches!(row.status, Status::Included | Status::NameTaken) {
                row.status = self
                    .rows
                    .remove(&(row.kind, row.name.clone()))
                    .context(Problem::Malformed)?;
            }
        }
        ensure!(self.rows.is_empty(), Problem::Malformed);
        Ok(())
    }
}

impl Restore {
    pub fn merge(
        self,
        mut destination: Destination<'_>,
        cancelled: impl Fn() -> bool,
    ) -> Result<Merged> {
        checkpoint(&cancelled)?;
        let mut decisions = Placements::default();
        for row in &self.report.rows {
            if matches!(row.status, Status::Included | Status::NameTaken) {
                decisions.reserve(row.kind, &row.name);
            }
        }
        let prior = destination.library;
        let pending = pending::Index::new(&self.library.pending_switches, &prior.pending_switches)?;
        let links = Links::collect(prior, &mut destination.macro_links);
        let mut library = prior.clone();
        let aliases = library.merge_avoiding(&self.library.macros, destination.macro_links)?;
        library.folders.import(
            &self.library.folders,
            &library.macros[prior.macros.len()..],
            Some(&aliases),
        );
        let mut existing = prior
            .macros
            .iter()
            .map(|m| m.name.as_str())
            .collect::<BTreeSet<_>>();
        for (original, name) in &aliases {
            decisions.record(Kind::Macro, original, name, !existing.insert(name));
        }
        let claimed = |model, name: &str| {
            links
                .profiles
                .get(&model)
                .is_some_and(|names| names.contains(name))
                || (destination.profile_linked)(model, name)
        };
        for p in self.library.profiles {
            checkpoint(&cancelled)?;
            let id = model_id(p.target).context(Problem::Malformed)?;
            let original = p.name.clone();
            let mut item = Item::Device(Box::new(p));
            item.relink(&aliases)?;
            let Item::Device(mut p) = item else {
                unreachable!()
            };
            let added = decisions.choose(Kind::Profile(id), &original, &original, |name| {
                name.clone_into(&mut p.name);
                let mut same = library.profiles.iter().filter(|saved| {
                    saved.target == p.target && saved.name.eq_ignore_ascii_case(name)
                });
                match same.next() {
                    Some(saved)
                        if saved == p.as_ref()
                            && same.next().is_none()
                            && pending.same(id, &original, name) =>
                    {
                        Candidate::Same
                    }
                    Some(_) => Candidate::Occupied,
                    None if claimed(id, name) => Candidate::Occupied,
                    None => Candidate::Free,
                }
            })?;
            if added.is_some() {
                library.profiles.push(*p);
            }
        }
        let mut banks = Vec::new();
        for (id, incoming) in self.library.products {
            checkpoint(&cancelled)?;
            let pid = catalog_pid(id);
            let mut group = Portable {
                model: id,
                version: 1,
                profiles: Vec::new(),
                macros: Vec::new(),
                folders: Folders::default(),
            };
            for name in incoming.entries.keys() {
                let mut item = Item::Controls(Box::new(Controls::from(&incoming, name)));
                item.relink(&aliases)?;
                group.profiles.push(item);
            }
            group.resolve_banks_with(
                prior,
                |from, to| {
                    decisions.available(Kind::catalog(id), from, to) && pending.same(pid, from, to)
                },
                |from, to| banks.push((id, from.into(), to.into())),
            )?;
            let set = library.products.entry(id).or_insert_with(|| Profiles {
                entries: BTreeMap::new(),
                ..Default::default()
            });
            for (original, item) in incoming.entries.keys().zip(group.profiles) {
                checkpoint(&cancelled)?;
                let Item::Controls(mut c) = item else {
                    unreachable!()
                };
                let base = c.name.clone();
                let added = decisions.choose(Kind::catalog(id), original, &base, |name| {
                    name.clone_into(&mut c.name);
                    if set.entries.contains_key(name)
                        && c.matches(set)
                        && pending.same(pid, original, name)
                    {
                        Candidate::Same
                    } else if set.entries.keys().any(|n| n.eq_ignore_ascii_case(name))
                        || claimed(pid, name)
                        || (id == NAGA_V2
                            && library.profiles.iter().any(|p| {
                                p.target == Target::V2 && p.name.eq_ignore_ascii_case(name)
                            }))
                    {
                        Candidate::Occupied
                    } else {
                        Candidate::Free
                    }
                })?;
                if let Some(name) = added {
                    if set.entries.is_empty() {
                        set.selected = name;
                    }
                    c.insert_fresh(set);
                }
            }
        }
        let linked = |n: &str| links.scenes.contains(n) || (destination.scene_linked)(n);
        let new_scenes = decisions.scenes(
            self.scenes,
            destination.scenes,
            |n| destination.studio.contains_key(n) || linked(n),
            &cancelled,
        )?;
        let new_studio = decisions.scenes(
            self.studio,
            destination.studio,
            |n| destination.scenes.contains_key(n) || new_scenes.contains_key(n) || linked(n),
            &cancelled,
        )?;
        decisions.append_pending(&mut library, self.library.pending_switches)?;
        let mut report = self.report;
        decisions.finish(&mut report)?;
        checkpoint(&cancelled)?;
        library.validate(default_route().model)?;
        Ok(Merged {
            library,
            new_scenes,
            new_studio,
            report,
            banks,
        })
    }
}
