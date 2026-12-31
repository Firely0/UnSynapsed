//! The optional label is local. It never participates in a network
//! address, ownership exchange, layout key or identity comparison.
use super::*;
use std::collections::BTreeMap;

#[derive(Default, Clone, Debug, PartialEq, Eq)]
pub struct Lights {
    saved: Vec<Light>,
    labels: BTreeMap<String, String>,
}

#[derive(Serialize, Deserialize)]
struct Record {
    #[serde(flatten)]
    identity: Light,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    label: String,
}

impl std::ops::Deref for Lights {
    type Target = [Light];
    fn deref(&self) -> &Self::Target {
        &self.saved
    }
}

pub(super) fn printable(name: &str) -> bool {
    !name.chars().any(|c| {
        c.is_control()
            || matches!(c, '\u{061c}' | '\u{200e}' | '\u{200f}'
        | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
    })
}

impl Lights {
    pub fn remember(&mut self, light: Light) {
        if let Some(saved) = self.saved.iter_mut().find(|v| v.same(light)) {
            *saved = light;
        } else {
            self.saved.push(light);
        }
    }

    pub fn forget(&mut self, light: Light) {
        if self.saved.contains(&light) {
            self.saved.retain(|&v| v != light);
            self.labels.remove(&light.key());
        }
    }

    pub fn alias(&self, light: Light) -> Option<&str> {
        self.labels.get(&light.key()).map(String::as_str)
    }

    pub fn label(&self, light: Light) -> &str {
        self.alias(light).unwrap_or_else(|| light.name())
    }

    pub fn title(&self, light: Light) -> String {
        let name = self.label(light);
        let suffix = light.suffix();
        if self
            .saved
            .iter()
            .any(|&l| !l.same(light) && l.suffix() == suffix && self.label(l) == name)
        {
            format!("{name} · {suffix} · {}", light.ip)
        } else {
            format!("{name} · {suffix}")
        }
    }

    pub fn rename(&mut self, light: Light, name: &str) -> Result<()> {
        ensure!(self.saved.contains(&light), "No saved Wi-Fi light");
        let name = name.trim();
        ensure!(
            name.chars().count() <= 48 && printable(name),
            "Use up to 48 characters for the local light name."
        );
        if name.is_empty() {
            self.labels.remove(&light.key());
        } else {
            self.labels.insert(light.key(), name.into());
        }
        Ok(())
    }

    fn records(&self) -> Result<Vec<Record>> {
        ensure!(
            self.saved.iter().all(|l| l.saved()),
            "Invalid Wi-Fi light address"
        );
        Ok(self
            .saved
            .iter()
            .map(|&identity| Record {
                identity,
                label: self.alias(identity).unwrap_or_default().into(),
            })
            .collect())
    }
}

fn path() -> Result<std::path::PathBuf> {
    Ok(crate::storage::directory()?.join("lights.json"))
}
pub fn load() -> Result<Lights> {
    load_at(&path()?)
}
pub(super) fn load_at(path: &std::path::Path) -> Result<Lights> {
    decode_lights(crate::storage::read_optional(path)?.as_deref())
}
fn decode_lights(bytes: Option<&[u8]>) -> Result<Lights> {
    let Some(bytes) = bytes else {
        return Ok(Lights::default());
    };
    let list: Vec<Record> = serde_json::from_slice(bytes)?;
    let mut seen = std::collections::BTreeSet::new();
    let mut lights = Lights::default();
    for Record { identity, label } in list {
        ensure!(
            identity.saved() && seen.insert(identity.key()),
            "Invalid Wi-Fi light list"
        );
        lights.saved.push(identity);
        if !label.is_empty() {
            ensure!(label == label.trim(), "Invalid Wi-Fi light list");
            lights.rename(identity, &label)?;
        }
    }
    Ok(lights)
}
pub fn save(lights: &Lights, previous: &Lights) -> Result<()> {
    save_at(&path()?, lights, previous)
}
pub(super) fn save_at(path: &std::path::Path, lights: &Lights, previous: &Lights) -> Result<()> {
    save_after_at(path, lights, previous, |_| Ok(()))
}

/// Revoke stored permissions when a light leaves or rejoins the inventory.
/// A verified address or label change keeps the same device identity.
pub fn save_after(
    lights: &Lights,
    previous: &Lights,
    revoke: impl FnMut(Light) -> Result<()>,
) -> Result<()> {
    save_after_at(&path()?, lights, previous, revoke)
}

pub(super) fn save_after_at(
    path: &std::path::Path,
    lights: &Lights,
    previous: &Lights,
    mut revoke: impl FnMut(Light) -> Result<()>,
) -> Result<()> {
    let records = lights.records()?;
    let _guard = crate::storage::lock(path)?;
    let original = crate::storage::read_optional(path)?;
    ensure!(
        decode_lights(original.as_deref())? == *previous,
        "The saved light list changed. Restart UnSynapsed before editing it."
    );
    // Check the snapshot before changing preferences. A failed inventory
    // write may leave a light in the list, but must never revive a grant.
    for (from, to) in [(previous, lights), (lights, previous)] {
        for &light in from.iter() {
            if !to.iter().any(|l| l.same(light)) {
                revoke(light)?;
            }
        }
    }
    crate::storage::persist_checked(path, original.as_deref(), &records)
}
