//! Manual, public GitHub Releases only. The metadata request never fetches code.
pub mod changelog;
mod install;
mod signature;
pub use install::{Staged, ready};

use anyhow::{Context, Result, bail, ensure};
use semver::Version;
use serde::Deserialize;
use std::{io::Read, ops::RangeInclusive, time::Duration};
use ureq::{Agent, Body, http::Response};

pub const CURRENT: &str = env!("CARGO_PKG_VERSION");
const REPOSITORY: &str = env!("CARGO_PKG_REPOSITORY");
// Per signed asset, including archives in the manifest. Keep in sync with
// the offline release tools. Downloads stream to disk in 64 KiB chunks.
const LIMIT: u64 = 256 * 1024 * 1024;
const MANIFEST: &str = "UnSynapsed-release.json";
const SIGNATURE: &str = "UnSynapsed-release.json.sig";
const MANIFEST_LIMIT: u64 = 16 * 1024;

fn repository(url: &str) -> Option<&str> {
    let slug = url
        .strip_prefix("https://github.com/")?
        .trim_end_matches('/');
    let (owner, name) = slug.split_once('/')?;
    let valid = |s: &str| {
        s.bytes().any(|c| c.is_ascii_alphanumeric())
            && s.bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c))
            && !s.eq_ignore_ascii_case("changeme")
    };
    (valid(owner) && valid(name)).then_some(slug)
}

// The project page is useful even on platforms without a release asset.
pub fn repository_url() -> Option<&'static str> {
    repository(REPOSITORY).map(|_| REPOSITORY.trim_end_matches('/'))
}

fn asset_name() -> Option<&'static str> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("windows", "x86_64") => Some("UnSynapsed-Windows-x64.exe"),
        ("windows", "aarch64") => Some("UnSynapsed-Windows-arm64.exe"),
        ("linux", "x86_64") => Some("UnSynapsed-Linux-x64"),
        ("linux", "aarch64") => Some("UnSynapsed-Linux-arm64"),
        ("macos", "x86_64") => Some("UnSynapsed-macOS-x64"),
        ("macos", "aarch64") => Some("UnSynapsed-macOS-arm64"),
        _ => None,
    }
}

// Both values come from the build. An update server or local preference
// must never be able to replace the trust root.
fn source() -> Option<(&'static str, [u8; 32])> {
    Some((
        repository(REPOSITORY)?,
        signature::public_key(include_str!("../release/public-key.hex").trim())?,
    ))
}

pub fn enabled() -> bool {
    source().is_some() && asset_name().is_some()
}

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    draft: bool,
    prerelease: bool,
    assets: Vec<Asset>,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    published_at: Option<String>,
}

#[derive(Deserialize)]
struct Asset {
    id: u64,
    name: String,
    state: String,
    size: u64,
    digest: Option<String>,
}

impl Release {
    fn asset(&self, name: &str, size: RangeInclusive<u64>) -> Result<&Asset> {
        let mut matches = self.assets.iter().filter(|a| a.name == name);
        let asset = matches
            .next()
            .with_context(|| format!("The release is missing {name}."))?;
        ensure!(
            matches.next().is_none()
                && asset.state == "uploaded"
                && asset.id != 0
                && self.assets.iter().filter(|a| a.id == asset.id).count() == 1
                && size.contains(&asset.size),
            "The release file {name} is invalid or incomplete."
        );
        Ok(asset)
    }
}

#[derive(Clone, Debug)]
pub struct Offer {
    pub version: Version,
    pub size: u64,
    id: u64,
    hash: [u8; 32],
}

fn select(
    json: &[u8],
    current: &str,
    target: &str,
    key: &[u8; 32],
    mut metadata: impl FnMut(&Asset) -> Result<Vec<u8>>,
) -> Result<Option<Offer>> {
    let release: Release =
        serde_json::from_slice(json).context("GitHub returned incomplete release information.")?;
    let tag = release.tag_name.as_str();
    ensure!(tag.len() <= 80, "The release version is too long.");
    let version = Version::parse(tag.strip_prefix(['v', 'V']).unwrap_or(tag))
        .context("The latest release has an invalid version number.")?;
    ensure!(
        !release.draft && !release.prerelease && version.pre.is_empty(),
        "The latest release is not a stable build."
    );
    if !version.cmp_precedence(&Version::parse(current)?).is_gt() {
        return Ok(None);
    }
    let asset = release.asset(target, 1..=LIMIT)?;
    let hash = asset
        .digest
        .as_deref()
        .and_then(|d| d.strip_prefix("sha256:"))
        .and_then(signature::hex32)
        .context("The release has no valid SHA-256 checksum.")?;
    let offer = Offer {
        version,
        size: asset.size,
        id: asset.id,
        hash,
    };
    let manifest = release.asset(MANIFEST, 1..=MANIFEST_LIMIT)?;
    let signature_file = release.asset(SIGNATURE, 64..=64)?;
    let bytes = metadata(manifest)?;
    let proof = metadata(signature_file)?;
    ensure!(
        bytes.len() as u64 == manifest.size && proof.len() == 64,
        "The signed release information is incomplete."
    );
    signature::verify(key, &bytes, &proof, target, &offer)?;
    Ok(Some(offer))
}

fn request(asset_id: Option<u64>, timeout: u64) -> Result<Response<Body>> {
    let path = asset_id.map_or_else(|| "latest".to_owned(), |id| format!("assets/{id}"));
    request_path(&path, asset_id.is_some(), timeout)
}

fn request_path(path: &str, download: bool, timeout: u64) -> Result<Response<Body>> {
    let (repo, _) = source().context("Updates are unavailable.")?;
    let agent = Agent::config_builder()
        .https_only(true)
        .max_redirects(0)
        .http_status_as_error(false)
        .user_agent("UnSynapsed")
        .timeout_global(Some(Duration::from_secs(timeout)))
        .build()
        .new_agent();
    let url = format!("https://api.github.com/repos/{repo}/releases/{path}");
    let mut response = agent
        .get(url)
        .header(
            "Accept",
            if download {
                "application/octet-stream"
            } else {
                "application/vnd.github+json"
            },
        )
        .header("X-GitHub-Api-Version", "2026-03-10")
        .call()
        .context("Could not reach GitHub. Check your connection and try again.")?;
    // GitHub can stream an asset or issue a temporary URL for its storage.
    // Never follow arbitrary links from a release, or forward headers to storage.
    if download && response.status().as_u16() == 302 {
        let url = response
            .headers()
            .get("location")
            .and_then(|h| h.to_str().ok())
            .filter(|url| trusted_asset_url(url))
            .context("Unexpected download location. The update was stopped.")?;
        response = agent
            .get(url)
            .call()
            .context("The download could not start.")?;
    }
    match response.status().as_u16() {
        200 => Ok(response),
        403 | 429 => bail!("GitHub refused the request. Try again later."),
        404 if !download => bail!("No release found. Choose View repository to check GitHub."),
        404 => bail!("This download is no longer available. Check for updates again."),
        _ => bail!("GitHub could not complete the request. Try again later."),
    }
}

fn trusted_asset_url(url: &str) -> bool {
    url.starts_with("https://release-assets.githubusercontent.com/")
        || url.starts_with("https://objects.githubusercontent.com/")
}

#[derive(Clone, Debug, serde::Serialize, Deserialize)]
pub struct Changelog {
    pub version: String,
    pub published_at: Option<String>,
    pub body: String,
    #[serde(default)]
    pub structured: Option<changelog::Document>,
}

// Display-only cache. Never used to select or authenticate an update.
const NOTES_CACHE_LIMIT: u64 = 8 * 1024 * 1024;

#[derive(serde::Serialize, Deserialize)]
struct CachedNotes {
    repository: String,
    notes: Changelog,
}

fn notes_cache_path(version: &Version) -> Result<std::path::PathBuf> {
    Ok(crate::storage::directory()?
        .join("release-notes")
        .join(format!("{version}.json")))
}

impl Changelog {
    pub fn is_current(&self) -> bool {
        Version::parse(self.version.trim_start_matches(['v', 'V']))
            .ok()
            .zip(Version::parse(CURRENT).ok())
            .is_some_and(|(a, b)| a == b)
    }
}

fn cache_notes(notes: &Changelog) -> Result<()> {
    let version = Version::parse(notes.version.trim_start_matches(['v', 'V']))?;
    let path = notes_cache_path(&version)?;
    let _guard = crate::storage::lock(&path)?;
    let entry = CachedNotes {
        repository: REPOSITORY.into(),
        notes: notes.clone(),
    };
    ensure!(
        serde_json::to_vec_pretty(&entry)?.len() as u64 <= NOTES_CACHE_LIMIT,
        "Release notes too large"
    );
    let original = crate::storage::read_optional(&path)?;
    crate::storage::persist_checked(&path, original.as_deref(), &entry)
}

fn read_cached_notes(path: &std::path::Path, version: &Version) -> Result<Changelog> {
    let mut bytes = Vec::new();
    std::fs::File::open(path)?
        .take(NOTES_CACHE_LIMIT + 1)
        .read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 <= NOTES_CACHE_LIMIT,
        "Release notes too large"
    );
    let entry: CachedNotes = serde_json::from_slice(&bytes)?;
    ensure!(
        entry.repository == REPOSITORY
            && Version::parse(entry.notes.version.trim_start_matches(['v', 'V']))? == *version,
        "Release notes cache mismatch"
    );
    let mut notes = entry.notes;
    notes.structured = notes.structured.take().and_then(|doc| {
        let bytes = serde_json::to_vec(&doc).ok()?;
        changelog::Document::parse(&bytes, &notes.version).ok()
    });
    Ok(notes)
}

pub fn cached_changelog() -> Result<Changelog> {
    let version = Version::parse(CURRENT)?;
    notes_cache_path(&version)
        .and_then(|path| read_cached_notes(&path, &version))
        .or_else(|_| changelog())
}

fn release_data(path: &str) -> Result<Vec<u8>> {
    request_path(path, false, 15)?
        .body_mut()
        .with_config()
        .limit(1024 * 1024)
        .read_to_vec()
        .context("Could not read the release information.")
}

fn notes(data: &[u8]) -> Result<Changelog> {
    let release: Release =
        serde_json::from_slice(data).context("GitHub returned incomplete release information.")?;
    ensure!(
        !release.draft && !release.prerelease,
        "The latest release is not a stable build."
    );
    Ok(Changelog {
        version: release.tag_name,
        published_at: release.published_at,
        body: release.body.unwrap_or_default(),
        structured: None,
    })
}

// Optional display-only asset. Missing or malformed notes never authorize or block an update.
const CHANGELOG_ASSET: &str = "UnSynapsed-changelog.json";

fn attach_structured(data: &[u8], notes: &mut Changelog) {
    let load = || -> Result<changelog::Document> {
        let release: Release = serde_json::from_slice(data)?;
        ensure!(
            release.tag_name == notes.version,
            "Release version mismatch"
        );
        let asset = release.asset(CHANGELOG_ASSET, 1..=changelog::MAX_BYTES as u64)?;
        let bytes = read_metadata(request(Some(asset.id), 15)?.body_mut(), asset.size)?;
        ensure!(
            bytes.len() as u64 == asset.size,
            "Incomplete changelog asset"
        );
        changelog::Document::parse(&bytes, &notes.version)
    };
    notes.structured = load().ok();
}

pub fn changelog() -> Result<Changelog> {
    changelog_for(CURRENT)
}

// Bundled notes are display-only and never authorize an update.
pub(crate) fn bundled_changelog(version: &str) -> Option<changelog::Document> {
    let bytes: &[u8] = match version.trim_start_matches(['v', 'V']) {
        "0.3.0" => include_bytes!("../assets/changelog/v0.3.0.json"),
        "0.4.0" => include_bytes!("../assets/changelog/v0.4.0.json"),
        _ => return None,
    };
    changelog::Document::parse(bytes, version).ok()
}

pub fn changelog_for(version: &str) -> Result<Changelog> {
    let current = Version::parse(version.trim_start_matches(['v', 'V']))?;
    for tag in [format!("v{current}"), current.to_string()] {
        if let Ok(data) = release_data(&format!("tags/{tag}")) {
            let mut result = notes(&data)?;
            ensure!(
                Version::parse(result.version.trim_start_matches(['v', 'V']))? == current,
                "Release version mismatch."
            );
            attach_structured(&data, &mut result);
            let _ = cache_notes(&result);
            return Ok(result);
        }
    }
    if let Some(doc) = bundled_changelog(version) {
        return Ok(Changelog {
            version: format!("v{current}"),
            published_at: doc.published_at.clone(),
            body: String::new(),
            structured: Some(doc),
        });
    }
    bail!("Could not load release notes for the requested version.")
}

pub fn check() -> Result<(Option<Offer>, Changelog)> {
    let (_, key) = source().context("Updates are unavailable.")?;
    let name = asset_name().context("Unsupported platform.")?;
    let data = release_data("latest")?;
    let changelog = notes(&data)?;
    let offer = select(&data, CURRENT, name, &key, |asset| {
        read_metadata(request(Some(asset.id), 15)?.body_mut(), asset.size)
    })?;
    let changelog = if offer.is_none()
        && Version::parse(changelog.version.trim_start_matches(['v', 'V']))?
            != Version::parse(CURRENT)?
    {
        self::changelog()?
    } else {
        let mut changelog = changelog;
        attach_structured(&data, &mut changelog);
        changelog
    };
    let _ = cache_notes(&changelog);
    Ok((offer, changelog))
}

fn read_metadata(body: &mut Body, size: u64) -> Result<Vec<u8>> {
    // ureq needs room to read EOF even for an exact-length response.
    body.with_config()
        .limit(size + 1)
        .read_to_vec()
        .context("Could not read the signed release information.")
}

impl Offer {
    // Only called after the user accepts this particular version.
    pub fn download(&self, mut progress: impl FnMut(u64) -> Result<()>) -> Result<Staged> {
        let file = install::destination()?;
        // Retain the existing two-minute budget for smaller downloads and
        // allow the same transfer rate for builds over 128 MiB.
        let seconds = (self.size * 120).div_ceil(128 * 1024 * 1024).max(120);
        let mut response = request(Some(self.id), seconds)?;
        let mut reader = response.body_mut().as_reader().take(self.size + 1);
        self.stage(&file, &mut reader, &mut progress)
    }
}

#[cfg(test)]
mod tests;
