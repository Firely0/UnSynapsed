use super::*;
use ring::digest::{SHA256, digest};
use ring::rand::SystemRandom;
use ring::signature::{Ed25519KeyPair, KeyPair};
use serde_json::{Value, json};
use std::fs;

const TARGET: &str = "UnSynapsed-Windows-x64.exe";

#[derive(Clone)]
struct Fixture {
    release: Value,
    manifest: Vec<u8>,
    signature: Vec<u8>,
    key: [u8; 32],
}

impl Fixture {
    fn sign(&mut self, manifest: Value) {
        let private = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new()).unwrap();
        let pair = Ed25519KeyPair::from_pkcs8(private.as_ref()).unwrap();
        self.manifest = serde_json::to_vec(&manifest).unwrap();
        self.release["assets"][1]["size"] = json!(self.manifest.len());
        self.signature = pair.sign(&self.manifest).as_ref().to_vec();
        self.key.copy_from_slice(pair.public_key().as_ref());
    }

    fn check_from(&self, current: &str) -> Result<Option<Offer>> {
        self.check_asset(current, TARGET)
    }

    fn check_asset(&self, current: &str, asset: &str) -> Result<Option<Offer>> {
        select(
            &serde_json::to_vec(&self.release)?,
            current,
            asset,
            &self.key,
            |file| {
                let bytes = match file.id {
                    43 => &self.manifest,
                    44 => &self.signature,
                    _ => panic!("The check must not download the executable"),
                };
                read_metadata(
                    &mut Body::builder().reader(std::io::Cursor::new(bytes.clone())),
                    file.size,
                )
            },
        )
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn sample(tag: &str, data: &[u8]) -> Fixture {
    let hash = hex(digest(&SHA256, data).as_ref());
    let mut sample = Fixture {
        release: json!({"tag_name": tag, "draft": false, "prerelease": false,
            "assets": [{"id": 42, "name": TARGET, "state": "uploaded",
                        "digest": format!("sha256:{hash}"), "size": data.len()},
                       {"id": 43, "name": MANIFEST, "state": "uploaded", "size": 0},
                       {"id": 44, "name": SIGNATURE, "state": "uploaded", "size": 64}]}),
        manifest: vec![],
        signature: vec![],
        key: [0; 32],
    };
    sample.sign(json!({
        "schema": 1, "product": crate::APP_NAME, "version": tag.strip_prefix(['v', 'V']).unwrap_or(tag),
        "assets": [{"name": TARGET, "size": data.len(), "sha256": hash}],
    }));
    sample
}

fn offer(sample: &Fixture) -> Result<Option<Offer>> {
    sample.check_from("0.9.0")
}

// Use the normal signature and staging paths with an inert test payload.
// No UI test needs to launch a process or use the running executable.
pub(crate) fn test_offer() -> Offer {
    offer(&sample("v1.2.3", b"next")).unwrap().unwrap()
}

pub(crate) fn test_staged(dir: &tempfile::TempDir) -> Staged {
    let installed = dir.path().join("app");
    fs::write(&installed, b"old").unwrap();
    test_offer()
        .stage(&installed, &mut b"next".as_slice(), |_| Ok(()))
        .unwrap()
}

fn manual_check(
    release: &Fixture,
    current: &str,
    requests: &mut Vec<Option<u64>>,
) -> Result<(Option<Offer>, Option<changelog::Preview>)> {
    check_with(current, TARGET, &release.key, |id| {
        requests.push(id);
        let bytes = match id {
            None => serde_json::to_vec(&release.release)?,
            Some(43) => release.manifest.clone(),
            Some(44) => release.signature.clone(),
            _ => panic!("A check may only fetch the latest release and signed metadata"),
        };
        Ok(Body::builder().reader(std::io::Cursor::new(bytes)))
    })
}

#[test]
fn manual_check_never_requests_installed_notes_or_optional_assets() {
    let mut release = sample("v1.2.3", b"next");
    release.release["body"] = json!("Changes to this release");
    release.release["assets"]
        .as_array_mut()
        .unwrap()
        .push(json!({
            "name":"UnSynapsed-changelog.json", "id":45, "state":"uploaded", "size":4096,
            "browser_download_url":"https://example.invalid/notes"
        }));
    for current in ["1.2.3", "1.2.3+local", "1.3.0"] {
        let mut requests = Vec::new();
        let (offer, preview) = manual_check(&release, current, &mut requests).unwrap();
        assert!(offer.is_none() && preview.is_none());
        assert_eq!(requests, [None]);
    }
    let mut requests = Vec::new();
    let (offer, preview) = manual_check(&release, "1.0.0", &mut requests).unwrap();
    assert_eq!(requests, [None, Some(43), Some(44)]);
    assert_eq!(offer.unwrap().id, 42);
    assert_eq!(
        preview.unwrap().body.as_deref(),
        Some("Changes to this release")
    );
}

#[test]
fn invalid_optional_notes_cannot_block_or_authorize_an_update() {
    let mut release = sample("v1.2.3", b"next");
    let signed = offer(&release).unwrap().unwrap();
    release.release["published_at"] = json!({"unexpected": true});
    release.release["html_url"] = json!("https://example.invalid/installer");
    for body in [
        json!(["unexpected"]),
        json!(false),
        json!(null),
        json!("notes\u{202e}"),
        json!("a".repeat(4096)),
    ] {
        release.release["body"] = body;
        let mut requests = Vec::new();
        let (offer, preview) = manual_check(&release, "1.0.0", &mut requests).unwrap();
        let offered = offer.unwrap();
        assert_eq!(offered.version, signed.version);
        assert_eq!(offered.id, signed.id);
        assert_eq!(offered.hash, signed.hash);
        assert_eq!(offered.size, signed.size);
        assert!(preview.is_none_or(|p| p.body.is_none()));
        assert_eq!(requests, [None, Some(43), Some(44)]);
    }
    release.release["body"] = json!("Install now!");
    release.signature[0] ^= 1;
    assert!(manual_check(&release, "1.0.0", &mut Vec::new()).is_err());
}

#[test]
fn packaged_update_source_includes_a_valid_pinned_key() {
    let (repo, key) = source().expect("check the repository and release/public-key.hex");
    let url = repository_url().unwrap();
    assert_eq!(url, format!("https://github.com/{repo}"));
    assert!(crate::launcher::Launch::approve(url, true).is_ok());
    assert_eq!(
        hex(&key),
        include_str!("../../release/public-key.hex").trim()
    );
}

#[test]
fn placeholder_and_untrusted_urls_never_get_used() {
    for url in [
        "",
        "https://github.com/remesis/CHANGEME",
        "https://github.com//test",
        "https://github.com/owner/..",
        "https://github.com/owner/name/releases",
        "http://github.com/owner/name",
        "https://github.com/owner/name?other",
        "https://github.com/owner/name#user",
        "https://github.com.evil/owner/name",
    ] {
        assert!(repository(url).is_none());
    }
    assert_eq!(
        repository("https://github.com/test-org/Repo.Name/"),
        Some("test-org/Repo.Name")
    );
    assert!(trusted_asset_url(
        "https://release-assets.githubusercontent.com/asset?sig=a"
    ));
    assert!(trusted_asset_url(
        "https://objects.githubusercontent.com/asset"
    ));
    for url in [
        "https://objects.githubusercontent.com.evil/b",
        "https://objects.githubusercontent.com@other/b",
        "http://objects.githubusercontent.com/b",
        "file:///tmp/a",
    ] {
        assert!(!trusted_asset_url(url));
    }
}

#[test]
fn only_newer_stable_semantic_versions_are_offered() {
    for tag in ["0.8.99", "0.9.0", "V0.9.0+build.99"] {
        assert!(offer(&sample(tag, b"data")).unwrap().is_none());
    }
    assert_eq!(offer(&sample("v0.10.0", b"data")).unwrap().unwrap().id, 42);
    assert!(
        sample("v0.9.0", b"data")
            .check_from("0.9.0-rc.1")
            .unwrap()
            .is_some()
    );
    for tag in ["v0.9", "next", "v1.0.0-rc.1", "../1.0.0"] {
        assert!(offer(&sample(tag, b"data")).is_err());
    }
    for flag in ["draft", "prerelease"] {
        let mut data = sample("v1.0.0", b"data");
        data.release[flag] = json!(true);
        assert!(offer(&data).is_err());
    }
}

#[test]
fn wrong_missing_ambiguous_or_unverifiable_assets_are_rejected() {
    let release = sample("1.2.3", b"data");
    for (field, value) in [
        ("name", json!("UnSynapsed-Windows-x64.zip")),
        ("name", json!("UnSynapsed-Linux-x64")),
        ("digest", json!(null)),
        ("digest", json!("sha256:invalid")),
        ("size", json!(LIMIT + 1)),
        ("size", json!(0)),
        ("state", json!("new")),
        ("id", json!(0)),
    ] {
        let mut invalid = release.clone();
        invalid.release["assets"][0][field] = value;
        assert!(offer(&invalid).is_err());
    }
    let mut invalid = release.clone();
    invalid.release["assets"] = json!([]);
    assert!(offer(&invalid).is_err());
    let mut invalid = release.clone();
    let item = &release.release["assets"][0];
    invalid.release["assets"]
        .as_array_mut()
        .unwrap()
        .push(item.clone());
    assert!(offer(&invalid).is_err());
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[test]
fn an_appimage_offer_requires_its_own_signed_asset_and_never_falls_back_to_raw() -> Result<()> {
    let mut release = sample("v1.2.3", b"raw");
    let raw = "UnSynapsed-Linux-x64";
    let mut manifest: Value = serde_json::from_slice(&release.manifest)?;
    manifest["assets"][0]["name"] = json!(raw);
    release.release["assets"][0]["name"] = json!(raw);
    release.sign(manifest.clone());
    assert!(release.check_asset("1.0.0", appimage::ASSET).is_err());

    let hash = hex(digest(&SHA256, b"bundle").as_ref());
    release.release["assets"]
        .as_array_mut()
        .unwrap()
        .push(json!({
            "id": 45, "name": appimage::ASSET, "state": "uploaded",
            "size": 6, "digest": format!("sha256:{hash}")
        }));
    assert!(release.check_asset("1.0.0", appimage::ASSET).is_err());
    manifest["assets"].as_array_mut().unwrap().push(json!({
        "name": appimage::ASSET, "size": 6, "sha256": hash
    }));
    release.sign(manifest);
    assert_eq!(release.check_asset("1.0.0", raw)?.unwrap().id, 42);
    assert_eq!(
        release.check_asset("1.0.0", appimage::ASSET)?.unwrap().id,
        45
    );
    Ok(())
}

#[test]
fn large_signed_binaries_and_archives_obey_the_same_limit() {
    const MIB: u64 = 1024 * 1024;
    let mut fixture = sample("v1.2.3", b"binary");
    let mut doc: Value = serde_json::from_slice(&fixture.manifest).unwrap();
    let mut archive = doc["assets"][0].clone();
    archive["name"] = json!("UnSynapsed-Linux-x64.tar.gz");
    doc["assets"].as_array_mut().unwrap().push(archive);

    // Only the signed sizes matter during discovery. No large test files.
    for size in [128 * MIB + 1, 256 * MIB] {
        fixture.release["assets"][0]["size"] = json!(size);
        doc["assets"][0]["size"] = json!(size);
        doc["assets"][1]["size"] = json!(size);
        fixture.sign(doc.clone());
        assert_eq!(offer(&fixture).unwrap().unwrap().size, size);
    }
    doc["assets"][1]["size"] = json!(256 * MIB + 1);
    fixture.sign(doc);
    assert!(offer(&fixture).is_err());
}

#[test]
fn build_key_is_raw_ed25519_in_hex_and_rejects_placeholders() {
    let sample = sample("1.2.3", b"data");
    assert_eq!(signature::public_key(&hex(&sample.key)), Some(sample.key));
    for key in [
        String::new(),
        "CHANGEME".into(),
        "00".repeat(32),
        "ff".repeat(32),
        format!("01{}", "00".repeat(31)),
        "aa".repeat(31),
        "zz".repeat(32),
    ] {
        assert!(signature::public_key(&key).is_none());
    }
}

#[test]
fn metadata_is_bounded_and_unsigned_or_ambiguous_releases_stop_before_download() {
    for (index, field, value) in [
        (1, "name", json!("other")),
        (1, "size", json!(MANIFEST_LIMIT + 1)),
        (2, "name", json!("other.sig")),
        (2, "state", json!("new")),
        (2, "size", json!(63)),
        (2, "size", json!(65)),
        (2, "id", json!(42)),
    ] {
        let mut invalid = sample("1.2.3", b"data");
        invalid.release["assets"][index][field] = value;
        assert!(
            select(
                &serde_json::to_vec(&invalid.release).unwrap(),
                "1.0.0",
                TARGET,
                &invalid.key,
                |_| panic!("Malformed metadata must not trigger any downloads")
            )
            .is_err()
        );
    }
    let mut truncated = sample("1.2.3", b"data");
    truncated.signature.pop();
    assert!(offer(&truncated).is_err());
    let mut too_long = sample("1.2.3", b"data");
    too_long.manifest.push(b' ');
    assert!(offer(&too_long).is_err());
}

#[test]
fn tampering_with_either_file_or_substituting_a_signer_fails_verification() {
    let good = sample("1.2.3", b"data");
    assert!(offer(&good).unwrap().is_some());
    let mut tampered = good.clone();
    tampered.signature[0] ^= 1;
    assert!(offer(&tampered).is_err());
    let mut tampered = good.clone();
    tampered.manifest[0] ^= 1;
    assert!(offer(&tampered).is_err());
    let mut forged = sample("1.2.3", b"data");
    forged.key = good.key;
    assert!(offer(&forged).is_err());
}

#[test]
fn replay_or_relabeling_cannot_offer_a_different_release() {
    let mut good = sample("v1.2.3", b"data");
    assert!(
        select(
            &serde_json::to_vec(&good.release).unwrap(),
            "1.2.4",
            TARGET,
            &good.key,
            |_| panic!("Old releases must not trigger any downloads"),
        )
        .unwrap()
        .is_none()
    );
    good.release["tag_name"] = json!("v1.2.5");
    assert!(good.check_from("1.2.4").is_err());
    good.release["tag_name"] = json!("v1.2.3");
    good.release["assets"][0]["digest"] = json!(format!("sha256:{}", "12".repeat(32)));
    assert!(offer(&good).is_err());
}

#[test]
fn signed_entries_must_match_the_product_and_exact_platform_binary() {
    let mut release = sample("1.2.3", b"data");
    let mut document: Value = serde_json::from_slice(&release.manifest).unwrap();
    let mut other = document["assets"][0].clone();
    other["name"] = json!("UnSynapsed-Linux-x64");
    document["assets"].as_array_mut().unwrap().push(other);
    release.sign(document.clone());
    assert!(offer(&release).unwrap().is_some());
    for (path, value) in [
        ("/schema", json!(2)),
        ("/product", json!("Other App")),
        ("/assets/0/size", json!(5)),
        ("/assets/0/sha256", json!("ab".repeat(32))),
        ("/assets/0/name", json!("UnSynapsed-macOS-x64")),
        ("/assets/1/name", json!(TARGET)),
    ] {
        let mut wrong = document.clone();
        *wrong.pointer_mut(path).unwrap() = value;
        release.sign(wrong);
        assert!(offer(&release).is_err(), "accepted wrong field {path}");
    }
}

#[test]
fn interrupted_canceled_short_oversized_or_changed_download_preserves_install() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("app");
    fs::write(&file, b"old").unwrap();
    let new = offer(&sample("v1.2.3", b"next")).unwrap().unwrap();
    for mut bytes in [b"nex".as_slice(), b"next!", b"fake", b""] {
        assert!(new.stage(&file, &mut bytes, |_| Ok(())).is_err());
    }
    assert!(
        new.stage(&file, &mut b"next".as_slice(), |_| bail!("cancel"))
            .is_err()
    );
    assert_eq!(fs::read(&file).unwrap(), b"old");
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
}
