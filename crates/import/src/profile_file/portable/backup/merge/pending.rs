//! Locally migrated drafts can contain unapproved profile switch hints.
//! Portable archives cannot. Both paths protect existing hints, including
//! old references to removed profiles, and never authorize an action.
use super::*;
use switches::{Button, Hint, Local, Reference};

type Table<'a> =
    BTreeMap<(u16, &'a str), BTreeSet<(&'a Option<String>, &'a Button, &'a Reference)>>;

fn by_source(hints: &[Hint]) -> Table<'_> {
    let mut out = Table::new();
    for h in hints {
        out.entry((h.source.model, &h.source.name))
            .or_default()
            .insert((&h.source_id, &h.button, &h.target));
    }
    out
}

pub(super) struct Index<'a> {
    incoming: Table<'a>,
    saved: Table<'a>,
}

impl<'a> Index<'a> {
    pub(super) fn new(incoming: &'a [Hint], saved: &'a [Hint]) -> Result<Self> {
        switches::validate(incoming)?;
        Ok(Self {
            incoming: by_source(incoming),
            saved: by_source(saved),
        })
    }

    // Suggestions are advisory. If original IDs, targets and buttons match
    // an existing draft, retain the user's prior suggestions untouched.
    pub(super) fn same(&self, model: u16, original: &str, candidate: &str) -> bool {
        self.incoming.get(&(model, original)) == self.saved.get(&(model, candidate))
    }
}

impl Placements {
    fn relink(&self, local: &mut Local) -> Result<bool> {
        let kind = if matches!(local.model, WIRED | DOCK) {
            Kind::Profile(local.model)
        } else {
            Kind::catalog(local.model)
        };
        match self.0.get(&(kind, local.name.clone())) {
            Some(Status::Reuse(name)) => {
                local.name.clone_from(name);
                Ok(false)
            }
            Some(Status::AddAs(name)) => {
                local.name.clone_from(name);
                Ok(true)
            }
            Some(Status::Included) => Ok(true),
            _ => Err(Problem::Malformed.into()),
        }
    }

    pub(super) fn append_pending(&self, lib: &mut Library, records: Vec<Hint>) -> Result<()> {
        for mut h in records {
            if self.relink(&mut h.source)? {
                if let Some(target) = &mut h.suggestion {
                    self.relink(target)?;
                }
                ensure!(
                    h.source.exists(lib)
                        && h.vacant(lib)
                        && h.suggestion.as_ref().is_none_or(|t| t.exists(lib)),
                    Problem::Malformed
                );
                lib.pending_switches.push(h);
            }
        }
        Ok(())
    }
}
