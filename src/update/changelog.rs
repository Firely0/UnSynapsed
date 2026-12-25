//! Display-only structured release notes. No update or installation authority.
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};

pub const MAX_BYTES: usize = 2 * 1024 * 1024;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Document {
    pub schema_version: u32,
    pub version: String,
    pub published_at: Option<String>,
    #[serde(default)]
    pub contributors: Vec<String>,
    pub sections: Vec<Section>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Section {
    pub id: String,
    pub title: String,
    pub icon: String,
    pub changes: Vec<Change>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Change {
    pub text: String,
    #[serde(rename = "type")]
    pub kind: Kind,
    #[serde(default)]
    pub targets: Targets,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Kind {
    NewFeature,
    Improvement,
    BugFix,
    Compatibility,
    BreakingChange,
    Information,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Targets {
    pub categories: Vec<String>,
    pub capabilities: Vec<String>,
    pub connections: Vec<String>,
    pub platforms: Vec<String>,
    pub models: Vec<String>,
}

fn slug(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 80
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

impl Document {
    pub fn parse(bytes: &[u8], expected_version: &str) -> Result<Self> {
        ensure!(bytes.len() <= MAX_BYTES, "Changelog exceeds size limit");
        let doc: Self = serde_json::from_slice(bytes)?;
        ensure!(doc.schema_version == 1, "Unsupported changelog schema");
        ensure!(
            semver::Version::parse(&doc.version)?
                == semver::Version::parse(expected_version.trim_start_matches(['v', 'V']))?,
            "Changelog version mismatch"
        );
        ensure!(
            !doc.sections.is_empty() && doc.sections.len() <= 128,
            "Invalid section count"
        );
        let mut ids = std::collections::HashSet::new();
        for section in &doc.sections {
            ensure!(
                slug(&section.id) && ids.insert(&section.id),
                "Invalid or duplicate section ID"
            );
            ensure!(
                !section.title.trim().is_empty() && slug(&section.icon),
                "Invalid section heading"
            );
            ensure!(
                !section.changes.is_empty() && section.changes.len() <= 512,
                "Invalid change count"
            );
            for change in &section.changes {
                ensure!(!change.text.trim().is_empty(), "Empty change");
                let t = &change.targets;
                for group in [&t.categories, &t.capabilities, &t.connections, &t.platforms] {
                    ensure!(group.iter().all(|s| slug(s)), "Invalid target identifier");
                }
                ensure!(
                    t.models.iter().all(|s| !s.trim().is_empty()),
                    "Empty model target"
                );
            }
        }
        Ok(doc)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const SAMPLE: &str = r#"{"schema_version":1,"version":"0.3.0","sections":[{"id":"polling","title":"Polling","icon":"polling","changes":[{"text":"Improved polling.","type":"improvement","targets":{"capabilities":["smart-polling"]}}]}]}"#;
    #[test]
    fn accepts_matching_version() {
        assert!(Document::parse(SAMPLE.as_bytes(), "v0.3.0").is_ok());
    }
    #[test]
    fn rejects_wrong_version() {
        assert!(Document::parse(SAMPLE.as_bytes(), "0.4.0").is_err());
    }
    #[test]
    fn rejects_unknown_schema() {
        assert!(
            Document::parse(
                SAMPLE
                    .replace("\"schema_version\":1", "\"schema_version\":2")
                    .as_bytes(),
                "0.3.0"
            )
            .is_err()
        );
    }
}
