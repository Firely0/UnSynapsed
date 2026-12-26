//! Display-only release notes. Bundled JSON belongs to this build. A preview
//! can only use the existing manual check response and has no update authority.
use anyhow::{Result, ensure};
use semver::Version;
use serde::Deserialize;
use std::{collections::HashSet, sync::LazyLock};

pub const TAG: &str = "v0.3.0";
const BUNDLED: &[u8] = include_bytes!("../../assets/changelog/v0.3.0.json");
const MAX_BYTES: usize = 256 * 1024;
const MAX_PREVIEW: usize = 32 * 1024;

fn version(tag: &str) -> Option<Version> {
    if tag.len() > 80 {
        return None;
    }
    let v = Version::parse(tag.strip_prefix(['v', 'V']).unwrap_or(tag)).ok()?;
    v.pre.is_empty().then_some(v)
}

// Construct links only from the configured project and the exact stable tag.
// In particular never open html_url, browser_download_url or URLs in the body.
pub fn release_url(tag: &str) -> Option<String> {
    version(tag)?;
    Some(format!("{}/releases/tag/{tag}", super::repository_url()?))
}

fn text(value: &str, limit: usize, multiline: bool) -> bool {
    value.len() <= limit
        && !value.trim().is_empty()
        && !value.chars().any(|c| {
            (c.is_control() && !(multiline && c == '\n'))
                || matches!(c, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
}

pub struct Preview {
    pub tag: String,
    pub body: Option<String>,
}

impl Preview {
    pub(super) fn from_release(data: &[u8], offered: &Version) -> Option<Self> {
        #[derive(Deserialize)]
        struct Metadata {
            tag_name: String,
            body: Option<String>,
        }

        let metadata: Metadata = serde_json::from_slice(data).ok()?;
        if version(&metadata.tag_name)? != *offered {
            return None;
        }
        // Leave the verified offer and its release link usable when optional
        // text is absent, too large, or unsuitable for display.
        let body = metadata
            .body
            .filter(|s| s.len() <= MAX_PREVIEW)
            .map(|s| s.replace("\r\n", "\n").replace('\t', " "))
            .filter(|s| {
                text(s, MAX_PREVIEW, true)
                    && s.lines().count() <= 512
                    && s.lines().all(|line| line.len() <= 2048)
            });
        Some(Self {
            tag: metadata.tag_name,
            body,
        })
    }
}

pub fn current() -> Option<&'static Document> {
    static CURRENT: LazyLock<Option<Document>> = LazyLock::new(|| {
        let doc = Document::parse(BUNDLED, TAG).ok()?;
        (doc.version == super::CURRENT).then_some(doc)
    });
    CURRENT.as_ref()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Document {
    schema_version: u32,
    pub version: String,
    pub published_at: Option<String>,
    #[serde(default)]
    pub contributors: Vec<String>,
    pub sections: Vec<Section>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Section {
    id: String,
    pub title: String,
    pub icon: String,
    pub changes: Vec<Change>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Change {
    pub text: String,
    #[serde(rename = "type")]
    pub kind: Kind,
    #[serde(default)]
    pub targets: Targets,
}

#[derive(Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Kind {
    NewFeature,
    Improvement,
    BugFix,
    Compatibility,
    BreakingChange,
    Information,
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Targets {
    pub categories: Vec<Category>,
    pub capabilities: Vec<Capability>,
    pub connections: Vec<Connection>,
    pub platforms: Vec<Platform>,
    pub models: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Category {
    Mice,
    Keyboards,
    Keypads,
    Headsets,
    MouseDocks,
    RgbControllers,
}

#[derive(Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Capability {
    PollingRate,
    SmartPolling,
    ButtonMapping,
    RgbLighting,
    LightingEffects,
    Oled,
    SmartReel,
}

#[derive(Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Connection {
    Receiver,
    Bluetooth,
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Platform {
    Windows,
    Macos,
    Linux,
}

fn slug(s: &str) -> bool {
    s.len() <= 80
        && s.split('-').all(|part| {
            !part.is_empty()
                && part
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        })
}

fn username(s: &str) -> bool {
    s.len() <= 39
        && s.split('-')
            .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_alphanumeric()))
}

fn date(s: &str) -> bool {
    if s.len() != 10
        || !s.bytes().enumerate().all(|(i, b)| match i {
            4 | 7 => b == b'-',
            _ => b.is_ascii_digit(),
        })
    {
        return false;
    }
    let Ok(year) = s[..4].parse::<u16>() else {
        return false;
    };
    let days = match &s[5..7] {
        "02" if year.is_multiple_of(400)
            || (year.is_multiple_of(4) && !year.is_multiple_of(100)) =>
        {
            29
        }
        "02" => 28,
        "04" | "06" | "09" | "11" => 30,
        "01" | "03" | "05" | "07" | "08" | "10" | "12" => 31,
        _ => return false,
    };
    year > 0 && s[8..].parse::<u8>().is_ok_and(|d| (1..=days).contains(&d))
}

impl Document {
    fn parse(bytes: &[u8], tag: &str) -> Result<Self> {
        ensure!(bytes.len() <= MAX_BYTES, "Changelog exceeds size limit");
        let doc: Self = serde_json::from_slice(bytes)?;
        ensure!(doc.schema_version == 1, "Unsupported changelog schema");
        ensure!(
            version(tag).is_some_and(|v| v.to_string() == doc.version),
            "Changelog version mismatch"
        );
        ensure!(
            doc.published_at.as_deref().is_none_or(date),
            "Invalid publication date"
        );
        let mut names = HashSet::new();
        ensure!(
            doc.contributors.len() <= 32
                && doc
                    .contributors
                    .iter()
                    .all(|s| username(s) && names.insert(s.to_ascii_lowercase())),
            "Invalid contributor"
        );
        ensure!(
            (1..=32).contains(&doc.sections.len()),
            "Invalid section count"
        );
        let mut ids = HashSet::new();
        let mut count = 0;
        for section in &doc.sections {
            ensure!(
                slug(&section.id) && ids.insert(&section.id),
                "Invalid or duplicate section ID"
            );
            ensure!(
                text(&section.title, 120, false) && slug(&section.icon),
                "Invalid section heading"
            );
            count += section.changes.len();
            ensure!(
                (1..=64).contains(&section.changes.len()) && count <= 256,
                "Invalid change count"
            );
            for change in &section.changes {
                ensure!(
                    text(&change.text, 2048, true) && change.text.lines().count() <= 24,
                    "Invalid change"
                );
                let t = &change.targets;
                ensure!(
                    [
                        t.categories.len(),
                        t.capabilities.len(),
                        t.connections.len(),
                        t.platforms.len(),
                        t.models.len()
                    ]
                    .into_iter()
                    .all(|n| n <= 32)
                        && t.models.iter().all(|m| text(m, 120, false)),
                    "Invalid changelog targets"
                );
            }
        }
        Ok(doc)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn packaged_notes_match_the_release_tag_and_catalog() {
        let doc = Document::parse(BUNDLED, TAG).unwrap();
        assert_eq!(TAG, format!("v{}", doc.version));
        assert_eq!(doc.version, super::super::CURRENT);
        assert!(current().is_some());
        for change in doc.sections.iter().flat_map(|s| &s.changes) {
            for model in &change.targets.models {
                assert!(
                    crate::catalog::PRODUCTS
                        .values()
                        .any(|p| p.name.eq_ignore_ascii_case(model)),
                    "{model}"
                );
            }
        }
        let url = release_url(TAG).unwrap();
        assert_eq!(
            url,
            format!("https://github.com/remesis/UnSynapsed/releases/tag/{TAG}")
        );
        assert!(crate::launcher::Launch::approve(&url, true).is_ok());
    }

    #[test]
    fn notes_validate_version_fields_and_resource_limits() {
        let sample = json!({"schema_version":1,"version":"1.2.3","sections":[{"id":"one","title":"Polling","icon":"polling","changes":[{"text":"Improved polling.","type":"improvement","targets":{"capabilities":["smart-polling"]}}]}]});
        let valid = |doc: &serde_json::Value| {
            Document::parse(&serde_json::to_vec(doc).unwrap(), "v1.2.3").is_ok()
        };
        assert!(valid(&sample));
        for (path, bad) in [
            ("/schema_version", json!(2)),
            ("/version", json!("v1.2.3")),
            ("/version", json!("1.2.4")),
            ("/sections", json!([])),
            (
                "/sections",
                json!([sample["sections"][0], sample["sections"][0]]),
            ),
            ("/sections/0/id", json!("-")),
            ("/sections/0/title", json!("x\nx")),
            ("/sections/0/changes", json!([])),
            ("/sections/0/changes/0/type", json!("unsupported")),
            ("/sections/0/changes/0/text", json!("x".repeat(2049))),
            ("/sections/0/changes/0/targets", json!({"models": [""]})),
            (
                "/sections/0/changes/0/targets",
                json!({"platforms":["dpi"]}),
            ),
            (
                "/sections/0/changes/0/targets",
                json!({"connections":["unknown"]}),
            ),
            (
                "/sections/0/changes/0/targets",
                json!({"models": vec!["Test";33]}),
            ),
        ] {
            let mut invalid = sample.clone();
            *invalid.pointer_mut(path).unwrap() = bad;
            assert!(!valid(&invalid), "{path}");
        }
        for (key, bad) in [
            ("contributors", json!(["Tester", "tester"])),
            ("contributors", json!(["../releases"])),
            ("contributors", json!(["@Fake"])),
            ("published_at", json!("2026-02-29")),
            ("html_url", json!("https://example.org")),
        ] {
            let mut invalid = sample.clone();
            invalid[key] = bad;
            assert!(!valid(&invalid), "{key}");
        }
        assert!(date("2024-02-29") && !date("0000-02-01"));
        let mut oversized = serde_json::to_vec(&sample).unwrap();
        oversized.resize(MAX_BYTES + 1, b' ');
        assert!(Document::parse(&oversized, "1.2.3").is_err());
    }

    #[test]
    fn release_preview_uses_the_exact_verified_tag_and_bounds_untrusted_text() {
        let version = Version::parse("1.2.3").unwrap();
        let preview = |tag: &str, body: &str| {
            Preview::from_release(
                &serde_json::to_vec(
                    &json!({"tag_name":tag,"body":body,"html_url":"https://example.org"}),
                )
                .unwrap(),
                &version,
            )
        };
        for tag in ["v1.2.3", "V1.2.3", "1.2.3"] {
            let note = preview(tag, "A\r\nB").unwrap();
            assert_eq!(note.body.as_deref(), Some("A\nB"));
            assert_eq!(
                release_url(&note.tag).unwrap(),
                format!("https://github.com/remesis/UnSynapsed/releases/tag/{tag}")
            );
        }
        for tag in [
            "vv1.2.3",
            "v1.2.3-beta",
            "v1.2.3/../other",
            "1.2.3?x",
            "//example.org",
            "https://evil.invalid",
        ] {
            assert!(preview(tag, "ok").is_none() && release_url(tag).is_none());
        }
        assert!(preview("1.2.4", "ok").is_none());
        for body in [
            "",
            "abc\u{202e}x",
            "a\0b",
            &"x".repeat(2049),
            &"x\n".repeat(513),
            &"x".repeat(MAX_PREVIEW + 1),
        ] {
            assert!(preview("1.2.3", body).unwrap().body.is_none());
        }
    }
}
