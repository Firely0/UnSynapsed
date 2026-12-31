//! Manual, per-model lookup. Fetch one bounded JSON manifest on the
//! official host. Never follow redirects, execute middleware, request a
//! download or open a page without a separate click.
use super::{PRODUCT_HOST, PRODUCTS, Version};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Deserializer, de};
use std::{
    collections::BTreeMap,
    fmt,
    io::Read,
    sync::Mutex,
    time::{Duration, Instant},
};
use ureq::Agent;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Minimum {
    /// A compatibility flag in the specific Synapse module. This is
    /// neither the listed release nor an installer prerequisite.
    SynapseSupport(Version),
    Unconfirmed,
}

#[derive(Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Publication {
    pub device: Option<Version>,
    pub receiver: Option<Version>,
    // Retain the difference between no listing and an unrecognized value.
    // Never retain or display arbitrary strings from the remote manifest.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unsupported_device: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unsupported_receiver: bool,
    // Only the pinned manifest parser can supply an external link.
    #[serde(skip)]
    pub guide: Option<String>,
    #[serde(skip)]
    pub minimum: Option<Minimum>,
    pub requires: Vec<u16>,
}

const MAX_MANIFEST: u64 = 128 * 1024;
const ARTICLE: &str = "https://mysupport.razer.com/app/answers/detail/a_id/";

pub fn available(model: u16) -> bool {
    // Dashboard placeholder 680 has no middleware. Pass the base model,
    // never a receiver, interface, ambiguous shared PID or USB-only row.
    model != 0x02a8
        && PRODUCTS
            .get(&model)
            .is_some_and(|p| p.variant == "Main" && p.model == model)
}

fn manifest_url(model: u16) -> Option<String> {
    available(model).then(|| format!("{PRODUCT_HOST}/{model}/mw/manifest.json"))
}

#[derive(Default)]
struct Cooldowns {
    models: BTreeMap<u16, Instant>,
    global: Option<Instant>,
}

impl Cooldowns {
    fn remaining(&self, model: u16, now: Instant) -> u64 {
        let left = self
            .models
            .get(&model)
            .copied()
            .into_iter()
            .chain(self.global)
            .map(|until| until.saturating_duration_since(now))
            .max()
            .unwrap_or_default();
        left.as_secs() + u64::from(left.subsec_nanos() != 0)
    }

    fn reserve(&mut self, model: u16, now: Instant) -> bool {
        if self.remaining(model, now) != 0 {
            return false;
        }
        self.models.retain(|_, until| *until > now);
        self.models.insert(model, now + Duration::from_secs(30));
        true
    }

    fn rate_limit(&mut self, now: Instant, delay: u64) {
        let until = now
            .checked_add(Duration::from_secs(delay))
            .unwrap_or(now + Duration::from_secs(300));
        self.global = Some(self.global.map_or(until, |old| old.max(until)));
    }
}

static COOLDOWNS: std::sync::LazyLock<Mutex<Cooldowns>> =
    std::sync::LazyLock::new(|| Mutex::new(Cooldowns::default()));

pub fn cooldown_remaining(model: u16) -> u64 {
    COOLDOWNS
        .lock()
        .map_or(30, |state| state.remaining(model, Instant::now()))
}

pub fn check(model: u16) -> Result<Publication> {
    let url = manifest_url(model).context("Unknown firmware target")?;
    {
        let mut state = COOLDOWNS
            .lock()
            .map_err(|_| anyhow::anyhow!("Firmware lookup stopped."))?;
        ensure!(
            state.reserve(model, Instant::now()),
            "Razer is limiting firmware checks. Try again later."
        );
    }
    let agent = Agent::config_builder()
        .https_only(true)
        .http_status_as_error(false)
        .max_redirects(0)
        .timeout_global(Some(Duration::from_secs(12)))
        .user_agent("UnSynapsed")
        .build()
        .new_agent();
    let mut response = agent.get(&url).call().context("Could not reach Razer")?;
    if response.status() == 429 {
        let delay = response
            .headers()
            .get("retry-after")
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.trim().parse::<u64>().ok())
            .unwrap_or(300)
            .clamp(30, 86400);
        if let Ok(mut state) = COOLDOWNS.lock() {
            state.rate_limit(Instant::now(), delay);
        }
        anyhow::bail!("Razer is limiting firmware checks. Try again later.");
    }
    ensure!(
        response.status() == 200,
        "Razer returned {}",
        response.status()
    );
    parse(model, response.body_mut().as_reader())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Manifest {
    device_name: Option<String>,
    #[serde(deserialize_with = "translations")]
    product_translations: BTreeMap<String, Translation>,
    latest_firmware_info: Option<Listing>,
}

#[derive(Deserialize)]
struct Translation {
    en: English,
}

#[derive(Deserialize)]
struct English {
    #[serde(rename = "PRODUCT")]
    product: String,
}

// A duplicated key must not silently replace the identity used for a
// comparison. Serde already rejects duplicate fields within each struct.
fn translations<'de, D: Deserializer<'de>>(
    d: D,
) -> Result<BTreeMap<String, Translation>, D::Error> {
    struct Unique;
    impl<'de> de::Visitor<'de> for Unique {
        type Value = BTreeMap<String, Translation>;
        fn expecting(&self, fmt: &mut fmt::Formatter<'_>) -> fmt::Result {
            fmt.write_str("unique model translations")
        }
        fn visit_map<A: de::MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
            let mut result = BTreeMap::new();
            while let Some((key, value)) = map.next_entry()? {
                if result.insert(key, value).is_some() {
                    return Err(de::Error::custom("duplicate product translation"));
                }
            }
            Ok(result)
        }
    }
    d.deserialize_map(Unique)
}

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct Listing {
    version: String,
    #[serde(deserialize_with = "component")]
    version_device: Option<String>,
    #[serde(deserialize_with = "component")]
    version_dongle: Option<String>,
    guide: String,
    required_connected_devices: Vec<u16>,
    min_required_version: Option<serde_json::Value>,
    firmware_minimum_required: Option<de::IgnoredAny>,
}

// Missing fields and explicit nulls are different. A malformed component
// must never enable fallback to the package's version.
fn component<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    String::deserialize(d).map(Some)
}

fn normalized(name: &str) -> String {
    let name = name
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_ascii_lowercase();
    name.strip_prefix("razer ").unwrap_or(&name).to_owned()
}

impl Manifest {
    fn matches(&self, model: u16) -> bool {
        if !available(model) {
            return false;
        }
        let product = match model {
            0x0520 => "USB Audio Controller",
            0x0f1b => "Seiren Emote",
            _ => PRODUCTS[&model].name,
        };
        let expected = normalized(product);
        let key = format!("{model}_0");
        let names = &self.product_translations;
        if names
            .get(&key)
            .is_none_or(|entry| normalized(&entry.en.product) != expected)
        {
            return false;
        }
        // Some manifests carry names for other base models. In particular
        // the Huntsman V3 Pro 8KHz (719) also includes the non-8K (678).
        // Require a unique matching root name before using a shared listing.
        self.latest_firmware_info.as_ref().is_none_or(|listing| {
            listing.version.is_empty()
                && listing.version_device.is_none()
                && listing.version_dongle.is_none()
        }) || !names
            .keys()
            .any(|other| other != &key && other.ends_with("_0"))
            || (self
                .device_name
                .as_deref()
                .is_some_and(|s| normalized(s) == expected)
                && !names.iter().any(|(other, entry)| {
                    other != &key
                        && other.ends_with("_0")
                        && normalized(&entry.en.product) == expected
                }))
    }
}

fn parse(model: u16, source: impl Read) -> Result<Publication> {
    let mut bytes = vec![];
    source.take(MAX_MANIFEST + 1).read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 <= MAX_MANIFEST,
        "Unexpectedly large response from Razer"
    );
    let manifest: Manifest =
        serde_json::from_slice(&bytes).context("Incomplete firmware information from Razer")?;
    ensure!(
        manifest.matches(model),
        "Could not confirm the model in Razer's response"
    );
    let Some(listing) = manifest.latest_firmware_info else {
        // Static support links are independent of the online listing.
        // Never use them to authorize a comparison.
        return Ok(Publication::default());
    };
    let requires = listing.required_connected_devices;
    ensure!(
        requires.len() <= 16 && !requires.contains(&0),
        "Unknown firmware prerequisites"
    );
    // Ignore top-level middleware versions, updater package revisions and
    // nested BIOS, EC or VBIOS metadata. Never infer a missing component.
    let device_text = match (&listing.version_device, &listing.version_dongle) {
        (None, None) => Some(listing.version.as_str()),
        (value, _) => value.as_deref(),
    };
    let receiver_text = listing.version_dongle.as_deref();
    let device = device_text.and_then(version);
    let receiver = receiver_text.and_then(version);
    let guide = if device.is_some() || receiver.is_some() {
        guide(model, &listing.guide)
    } else {
        None
    };
    // Product 4115, main.81ed5dc91a596f97101f.js, compares the device
    // version to minRequiredVersion to set isFirmwareSupported. Blade's
    // firmwareMinimumRequired is a different field and can be SKU-specific.
    let minimum = if listing.firmware_minimum_required.is_some() {
        Some(Minimum::Unconfirmed)
    } else {
        listing
            .min_required_version
            .map(|value| match value.as_str().and_then(version) {
                Some(v @ Version([3, 0, 0, 0]))
                    if model == 0x1013 && guide.is_some() && device.is_some_and(|d| d >= v) =>
                {
                    Minimum::SynapseSupport(v)
                }
                _ => Minimum::Unconfirmed,
            })
    };
    Ok(Publication {
        device,
        receiver,
        unsupported_device: device.is_none() && device_text.is_some_and(|v| !v.is_empty()),
        unsupported_receiver: receiver.is_none() && receiver_text.is_some_and(|v| !v.is_empty()),
        guide,
        minimum,
        requires,
    })
}

fn version(value: &str) -> Option<Version> {
    let mut numbers = value.strip_prefix('v').unwrap_or(value).split('.');
    let mut parts = [0; 4];
    for part in &mut parts {
        let n = numbers.next()?;
        if !n.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        *part = n.parse().ok()?;
    }
    (numbers.next().is_none() && parts != [0; 4] && parts != [255; 4]).then_some(Version(parts))
}

// Positive pins from the public product manifests and Razer's article
// redirects. Never send a request to an arbitrary shortlink or pass a
// received URL to the OS. A reused or changed link falls back to Support.
fn guide(model: u16, url: &str) -> Option<String> {
    let url = url.trim();
    let short = url
        .strip_prefix("https://rzr.to/")
        .or_else(|| url.strip_prefix("http://rzr.to/"));
    let id = match short {
        Some(token) if !token.bytes().all(|c| c.is_ascii_digit()) => token,
        Some(_) => return None,
        None => {
            let id = url.strip_prefix(ARTICLE)?.split(['/', '?', '#']).next()?;
            if !id.bytes().all(|c| c.is_ascii_digit()) {
                return None;
            }
            id
        }
    };
    let article = match (model, id) {
        (0x0065, "1633") => 1633,
        (0x00a4, "XNt1KV") => 6387,
        (0x00a5, "6110") => 6110,
        (0x00a7, "gcjxuh") => 15091,
        (0x00aa, "4fkm21") => 15091,
        (0x00af, "dy0u26") => 15091,
        (0x00b3, "c3uq4Z") => 13746,
        (0x00be, "wntj75") => 20103,
        (0x00c0, "I5GeXB") => 14169,
        (0x00c4, "5nt8w0") => 14257,
        (0x00cc, "k522ox") => 15091,
        (0x00e5, "ln1qua") => 20803,
        (0x0241, "1650") => 1650,
        (0x028f, "gtlH3c") => 13275,
        (0x0294, "gcbgjd") => 21090,
        (0x02a2, "gcbgjd") => 21090,
        (0x02a6, "9TVnVI") => 13705,
        (0x02a7, "Q6lUoo") => 13706,
        (0x02b0, "zcDsnT") => 13707,
        (0x02b3, "9rw8vv") => 14621,
        (0x02b6, "5gx7l8") => 14881,
        (0x02b7, "tiqypg") => 14821,
        (0x02b8, "9vg4q6") => 14245,
        (0x02c4, "hrk14m") => 20438,
        (0x02c5, "br90yn") => 20635,
        (0x02c6, "k1kflh") => 19821,
        (0x02c7, "c0q4iz") => 19866,
        (0x02cc, "hp5hqx") => 20292,
        (0x02cd, "tikn11") => 19909,
        (0x02cf, "uue5oz") => 20396,
        (0x02d0, "el1uwd") => 20383,
        (0x02d4, "g2w3ni") => 20260,
        (0x02d7, "9cq7ad") => 20261,
        (0x02d8, "fpkodk") => 20505,
        (0x02e0, "2787wk") => 20854,
        (0x02e4, "knk5yk") => 20606,
        (0x02e5, "cw71ba") => 20538,
        (0x02e6, "bknfra") => 21346,
        (0x02ea, "bzi22g") => 20608,
        (0x02eb, "nw7wlq") => 20627,
        (0x053e, "noXGhN") => 6413,
        (0x0555, "9fekWr") => 13081,
        (0x055c, "13159") => 13159,
        (0x055e, "13158") => 13158,
        (0x0567, "764oqr") => 14927,
        (0x056a, "w1l939") => 21290,
        (0x0570, "kj97bn") => 19820,
        (0x0576, "uw7t3y") => 20270,
        (0x0579, "cjizmv") => 20314,
        (0x057c, "i8eq0v") => 20541,
        (0x058e, "v73afe") => 20631,
        (0x0a45, "edojpo") => 15239,
        (0x0a4c, "oscsn9") => 15029,
        (0x0a4e, "u9v9v8") => 20272,
        (0x0a51, "hhzy0c") => 20316,
        (0x0a54, "BlackSharkV3XXboxFW") => 20547,
        (0x0a61, "xqnraf") => 20837,
        (0x0a64, "h4mmyr") => 20838,
        (0x0a68, "y80tlr") => 21274,
        (0x0a6c, "595v4q") => 21275,
        (0x0a74, "usglo4") => 21789,
        (0x0e08, "9777") => 9777,
        (0x0e0b, "mrn2f5") => 20612,
        (0x0e0c, "ezte50") => 20613,
        (0x0f35, "atC1Lf") => 5995,
        (0x0f43, "ce50wu") => 14879,
        (0x0f66, "z44b9l") => 21052,
        (0x1013, "af09n1") => 14006,
        (0x101c, "8w9qtj") => 20271,
        (0x101e, "g9uipa") => 20315,
        (0x1022, "yc6eg0") => 20544,
        _ => return None,
    };
    Some(format!("{ARTICLE}{article}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn fixture(model: u16, listing: Value) -> Value {
        json!({
            "deviceName": PRODUCTS[&model].name,
            "productTranslations": {format!("{model}_0"): {
                "en": {"PRODUCT": format!("Razer {}", PRODUCTS[&model].name)}
            }},
            "latestFirmwareInfo": listing,
            "version": "12.2.3.4",
            "buildVersion": "12.34.56.78",
            "resourceManifest": {"Skip_FirmwareUpdater": {"version": "1.1.2.4"}}
        })
    }

    fn read(model: u16, manifest: &Value) -> Result<Publication> {
        parse(model, manifest.to_string().as_bytes())
    }

    #[test]
    fn request_contains_only_a_published_base_model() {
        assert_eq!(
            manifest_url(0xaa).unwrap(),
            "https://apps.razer.com/synapse/products/170/mw/manifest.json"
        );
        for pid in [0x02a8, 0x0904, 0x0a21, 0x0a65, 0xfd, 0xa8, 0xffff] {
            assert!(manifest_url(pid).is_none());
        }
        for p in PRODUCTS.values().filter(|p| p.variant != "Main") {
            assert!(!available(p.pid));
        }
    }

    #[test]
    fn model_identity_must_match_even_in_a_shared_manifest() -> Result<()> {
        let mut shared = fixture(
            719,
            json!({"version":"1.3.0.0","guide":"https://rzr.to/uue5oz"}),
        );
        shared["productTranslations"]["678_0"] = json!({"en":{"PRODUCT":"Razer Huntsman V3 Pro"}});
        assert_eq!(read(719, &shared)?.device, Some(Version([1, 3, 0, 0])));
        assert!(read(678, &shared).is_err());
        assert!(read(719, &fixture(678, json!({}))).is_err());
        shared["deviceName"] = Value::Null;
        assert!(read(719, &shared).is_err());
        // The Barracuda X Chroma includes a second ID with the same
        // name. An empty listing is harmless but cannot supply a version.
        let mut empty = fixture(1396, json!({}));
        empty["productTranslations"]["1395_0"] = empty["productTranslations"]["1396_0"].clone();
        assert_eq!(read(1396, &empty)?, Publication::default());
        empty["latestFirmwareInfo"] = json!({"version":"3.2.1.0"});
        assert!(read(1396, &empty).is_err());
        let mut alias = fixture(0x520, Value::Null);
        alias["productTranslations"]["1312_0"]["en"]["PRODUCT"] =
            json!("RAZER USB AUDIO CONTROLLER");
        assert_eq!(read(0x520, &alias)?, Publication::default());
        alias["productTranslations"]["1312_0"]["en"]["PRODUCT"] = json!("Razer Kraken V4");
        assert!(read(0x520, &alias).is_err());
        Ok(())
    }

    #[test]
    fn incomplete_oversized_and_ambiguous_responses_fail_closed() {
        let valid = fixture(
            170,
            json!({"version":"2.50.3.0", "requiredConnectedDevices":[207]}),
        )
        .to_string();
        for bad in [
            valid[..valid.len() - 1].to_owned(),
            valid.repeat(2),
            valid.replace(
                "\"170_0\":",
                r#""170_0":{"en":{"PRODUCT":"Wrong"}},"170_0":"#,
            ),
            valid.replace(
                "\"latestFirmwareInfo\":",
                r#""latestFirmwareInfo":{},"latestFirmwareInfo":"#,
            ),
            valid.replace("\"2.50.3.0\"", r#""1.0.0.0","version":"2.50.3.0""#),
            valid.replace("[207]", "null"),
            valid.replace("[207]", "[0]"),
            valid.replace("[207]", "[65536]"),
            valid.replace("[207]", r#"["207"]"#),
            format!("{valid}{}", " ".repeat(MAX_MANIFEST as usize)),
        ] {
            assert!(parse(170, bad.as_bytes()).is_err());
        }
    }

    #[test]
    fn article_pins_exclude_downloads_and_guides_copied_from_another_model() {
        assert_eq!(
            guide(0xa4, "https://rzr.to/XNt1KV"),
            Some(format!("{ARTICLE}6387"))
        );
        assert_eq!(
            guide(0xa54, "http://rzr.to/BlackSharkV3XXboxFW "),
            Some(format!("{ARTICLE}20547"))
        );
        assert_eq!(
            guide(0x567, "https://rzr.to/764oqr"),
            Some(format!("{ARTICLE}14927"))
        );
        assert_eq!(
            guide(0xa5, &format!("{ARTICLE}6110/kw/name")),
            Some(format!("{ARTICLE}6110"))
        );
        for url in [
            "https://rzr.to/../../XNt1KV",
            "https://rzr.to@elsewhere/XNt1KV",
            "https://rzr.to/XNt1KV?download",
            "https://rzr.to/unknown",
            "https://mysupport.razer.com/app/answers/detail/a_id/XNt1KV",
            "https://mysupport.razer.com/app/answers/detail/a_id/6110",
        ] {
            assert!(guide(0xa4, url).is_none());
        }
    }

    #[test]
    fn unconfirmed_listings_keep_the_device_version_and_never_pin_a_redirect() -> Result<()> {
        // See docs/firmware-listings.md for submodels and review date.
        for (model, token, article, listed) in [
            (0x00dd, "dy0u26", 15091, "1.0.0.0"),
            (0x00de, "I5GeXB", 14169, "1.0.0.0"),
            (0x00f1, "XNt1KV", 6387, "1.0.6.0"),
            (0x02e1, "c0q4iz", 19866, "0.0.1.0"),
            (0x0532, "imLZBc", 13176, "1.6.1.0"),
            (0x055a, "imLZBc", 13176, "1.6.1.0"),
            (0x05a3, "imLZBc", 13176, "0.3.0.0"),
            (0x0a5a, "9TVnVI", 13705, "1.0.9.0"),
            (0x1025, "oscsn9", 15029, "1.0.0.0"),
            (0x1030, "oscsn9", 15029, "1.0.0.0"),
            (0xb00a, "k522ox", 15091, "1.0.3.0"),
        ] {
            let required = if model == 0xb00a { vec![0xcf] } else { vec![] };
            for url in [
                format!("https://rzr.to/{token}"),
                format!("{ARTICLE}{article}"),
            ] {
                let mut listing = json!({
                    "version":listed, "guide":url, "requiredConnectedDevices":required
                });
                if matches!(model, 0x0532 | 0x055a | 0x05a3) {
                    listing["version"] = json!(if model == 0x05a3 {
                        "v0.3.0.0"
                    } else {
                        "v1.6.1_r1"
                    });
                    listing["versionDevice"] = json!(listed);
                }
                let item = read(model, &fixture(model, listing))?;
                assert_eq!(item.device, version(listed));
                assert!(item.device.is_some() && item.receiver.is_none());
                assert_eq!(item.requires, required);
                assert!(item.guide.is_none(), "{model:04X}");
            }
        }
        Ok(())
    }

    #[test]
    fn prerequisites_and_component_versions_survive_package_and_bios_metadata() -> Result<()> {
        let item = |listing| read(1392, &fixture(1392, listing));
        let m = item(json!({
            "version":"v1.1.2_r1", "versionDongle":"1.1.1.0", "versionDevice":"1.1.2.0",
            "url":"https://rzr.to/kj97bn", "requiredConnectedDevices":[207],
            "additional":[{"type":"bios", "version":"5.6.7.8", "guide":"https://rzr.to/kj97bn"}]
        }))?;
        assert_eq!(m.device, Some(Version([1, 1, 2, 0])));
        assert_eq!(m.receiver, Some(Version([1, 1, 1, 0])));
        assert_eq!(m.requires, [207]);
        assert!(m.guide.is_none());
        assert_eq!(item(json!({}))?, Publication::default());
        assert!(
            item(json!({"version":"4.3.2.1", "versionDongle":"1.2.3.4"}))?
                .device
                .is_none()
        );
        assert!(item(json!({"version":"4.3.2.1", "versionDevice":null})).is_err());
        assert!(version("1.10.0.0106") > version("1.9.0.255"));
        for v in [
            "",
            "1.2",
            "1.2.0.0.0",
            "0.0.0.0",
            "255.255.255.255",
            "1.2.3.4_extra",
        ] {
            assert!(version(v).is_none());
        }
        Ok(())
    }

    #[test]
    fn a_missing_value_and_an_unsupported_format_are_independent_for_each_component() -> Result<()>
    {
        let item = |listing| read(1392, &fixture(1392, listing));
        let partial = item(json!({
            "version":"9.8.7.6",
            "versionDevice":"2.3.4",
            "versionDongle":"1.0.0.3"
        }))?;
        assert!(partial.unsupported_device && !partial.unsupported_receiver);
        assert_eq!(partial.device, None);
        assert_eq!(partial.receiver, Some(Version([1, 0, 0, 3])));
        let receiver = item(json!({"version":"9.8.7.6", "versionDongle":"untrusted"}))?;
        assert!(receiver.unsupported_receiver && !receiver.unsupported_device);
        assert!(receiver.device.is_none() && receiver.receiver.is_none());
        let saved = serde_json::to_string(&receiver)?;
        assert!(!saved.contains("untrusted"));
        assert_eq!(serde_json::from_str::<Publication>(&saved)?, receiver);
        let old = r#"{"device":null,"receiver":null,"requires":[]}"#;
        assert_eq!(
            serde_json::from_str::<Publication>(old)?,
            Publication::default()
        );
        assert_eq!(item(json!({"version":""}))?, Publication::default());
        assert!(item(json!({"version":"1.2.3"}))?.unsupported_device);
        Ok(())
    }

    #[test]
    fn kitsune_support_floor_never_becomes_a_release_or_an_unrelated_sku_rule() -> Result<()> {
        let listed = json!({
            "version": "3.2.3.0", "guide": "https://rzr.to/af09n1", "minRequiredVersion": "3.0.0.0"
        });
        let kitsune = read(0x1013, &fixture(0x1013, listed.clone()))?;
        assert_eq!(kitsune.device, Some(Version([3, 2, 3, 0])));
        assert_eq!(
            kitsune.minimum,
            Some(Minimum::SynapseSupport(Version([3, 0, 0, 0])))
        );
        let saved: Publication = serde_json::from_str(&serde_json::to_string(&kitsune)?)?;
        assert_eq!(saved.minimum, None);
        for (pid, extra) in [
            (0x1013, json!({"minRequiredVersion":"9.8.7.6"})),
            (0x1013, json!({"minRequiredVersion":"untrusted"})),
            (0x1013, json!({"guide":"https://example.invalid"})),
            (0x1013, json!({"version":"2.0.0.0"})),
            (0x0a45, json!({})),
            (0x02c6, json!({"firmwareMinimumRequired": "1.8.0.0"})),
        ] {
            let mut data = listed.clone();
            data.as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            assert_eq!(
                read(pid, &fixture(pid, data))?.minimum,
                Some(Minimum::Unconfirmed)
            );
        }
        let blade = read(
            0x02c6,
            &fixture(
                0x02c6,
                json!({
                    "version":"1.8.0.0", "firmwareMinimumRequired":"1.8.0.0",
                    "additional": [{"type":"vbios", "model":"RTX 5090", "version":"98.3.5c.40.15"}]
                }),
            ),
        )?;
        assert_eq!(blade.minimum, Some(Minimum::Unconfirmed));
        assert_eq!(blade.device, Some(Version([1, 8, 0, 0])));
        Ok(())
    }

    #[test]
    fn support_only_guides_do_not_supply_a_version_or_pin_a_manifest() -> Result<()> {
        for (pid, article) in [
            (0x85, 4554),
            (0x91, 4540),
            (0x28d, 13898),
            (0x51c, 1640),
            (0xc01, 1637),
        ] {
            let mut source = fixture(pid, Value::Null);
            source.as_object_mut().unwrap().remove("latestFirmwareInfo");
            assert_eq!(read(pid, &source)?, Publication::default());
            let data = json!({"version":"1.2.3.4", "guide":format!("{ARTICLE}{article}")});
            let item = read(pid, &fixture(pid, data))?;
            assert!(item.device.is_some() && item.guide.is_none());
        }
        Ok(())
    }
}

#[cfg(test)]
mod cooldown_tests {
    use super::*;

    #[test]
    fn firmware_cooldown_is_per_model_and_rate_limit_is_global() {
        let now = Instant::now();
        let mut state = Cooldowns::default();
        assert!(state.reserve(1, now));
        assert_eq!(state.remaining(1, now), 30);
        assert!(!state.reserve(1, now));
        assert!(state.reserve(2, now));
        assert_eq!(state.remaining(3, now), 0);
        assert!(state.reserve(1, now + Duration::from_secs(30)));
        state.rate_limit(now, 300);
        assert_eq!(state.remaining(3, now), 300);
        assert!(!state.reserve(3, now));
        state.rate_limit(now, 60);
        assert_eq!(state.remaining(3, now), 300);
        assert!(state.reserve(3, now + Duration::from_secs(300)));
    }
}
