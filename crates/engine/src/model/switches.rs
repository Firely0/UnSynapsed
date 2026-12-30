//! Pending imported profile references. These labels can suggest a target
//! in Customize but have no representation in device or playback protocols.
use super::*;
use std::collections::BTreeSet;

pub const LIMIT: usize = 16_384;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct Local {
    pub model: u16,
    pub name: String,
}

impl Local {
    fn valid(&self) -> bool {
        self.model != 0
            && !self.name.trim().is_empty()
            && self.name.len() <= 1024
            && !self.name.contains('\0')
    }

    pub fn exists(&self, lib: &Library) -> bool {
        match self.model {
            WIRED | DOCK => lib.profiles.iter().any(|p| {
                p.target
                    == if self.model == WIRED {
                        Target::Mouse
                    } else {
                        Target::Dock
                    }
                    && p.name == self.name
            }),
            editor => crate::catalog::Product::catalog_model(editor)
                .and_then(|model| lib.products.get(&model))
                .is_some_and(|p| p.entries.contains_key(&self.name)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Button {
    Mouse(u16),
    Catalog { input: String, shift: bool },
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct Reference {
    pub model: u16,
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lighting: Option<String>,
}

pub fn identifier(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 256
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_{}.".contains(&b))
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Hint {
    pub source: Local,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_id: Option<String>,
    pub button: Button,
    pub target: Reference,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suggestion: Option<Local>,
}

impl Hint {
    fn valid(&self) -> bool {
        self.source.valid()
            && self.source_id.as_deref().is_none_or(identifier)
            && self.target.model != 0
            && identifier(&self.target.id)
            && self.target.lighting.as_deref().is_none_or(identifier)
            && self.suggestion.as_ref().is_none_or(Local::valid)
            && match &self.button {
                Button::Mouse(key) => {
                    self.source.model == WIRED
                        && *key < 512
                        && *key != 1
                        && route(WIRED).model.has_key(*key as u8)
                }
                Button::Catalog { input, .. } => {
                    !matches!(self.source.model, WIRED | DOCK)
                        && !input.is_empty()
                        && input.len() <= 512
                        && !input.contains('\0')
                }
            }
    }

    /// Keep the untouched number row synthesized by the V3 importer.
    /// An actual assignment takes precedence, including an analog stroke
    /// or a combined action staged separately from the button table.
    pub fn vacant(&self, lib: &Library) -> bool {
        let name = &self.source.name;
        match &self.button {
            Button::Mouse(key) => {
                let Some(p) = lib
                    .profiles
                    .iter()
                    .find(|p| p.target == Target::Mouse && p.name == *name)
                else {
                    return false;
                };
                let Some(saved) = p.maps.get(key) else {
                    return true;
                };
                (64..76).contains(key)
                    && saved
                        == &crate::bindings::Binding {
                            value: crate::catalog::onboard::keypad::NUMBERS[usize::from(*key - 64)]
                                .1
                                .into(),
                            ..Default::default()
                        }
            }
            Button::Catalog { input, shift } => {
                let Some(p) = crate::catalog::Product::catalog_model(self.source.model)
                    .and_then(|model| lib.products.get(&model))
                else {
                    return false;
                };
                if p.entries
                    .get(name)
                    .is_none_or(|layers| layers[usize::from(*shift)].contains_key(input))
                {
                    return false;
                }
                let Some(prefs) = p.preferences.get(name) else {
                    return true;
                };
                !prefs.contains_key(&crate::bindings::combined::Combined::key(input,*shift))
                    && (*shift || !prefs.values().any(|v| matches!(v, crate::product::Preference::Strokes(m) if m.0.contains_key(input))))
            }
        }
    }
}

pub fn validate(hints: &[Hint]) -> Result<()> {
    let mut seen = BTreeSet::new();
    ensure!(
        hints.len() <= LIMIT
            && hints
                .iter()
                .all(|h| h.valid() && seen.insert((&h.source, &h.button))),
        "Invalid imported profile references"
    );
    Ok(())
}

impl Library {
    pub fn follow_switches(&mut self, model: u16, old: &str, new: Option<&str>) {
        self.pending_switches.retain_mut(|hint| {
            if hint.source.model == model && hint.source.name == old {
                let Some(new) = new else { return false };
                hint.source.name = new.into();
            }
            if let Some(target) = &mut hint.suggestion
                && target.model == model
                && target.name == old
            {
                if let Some(new) = new {
                    target.name = new.into();
                } else {
                    hint.suggestion = None;
                }
            }
            true
        });
    }

    pub fn retire_switches(&mut self) {
        let mut hints = std::mem::take(&mut self.pending_switches);
        hints.retain(|h| h.vacant(self));
        self.pending_switches = hints;
    }
}
