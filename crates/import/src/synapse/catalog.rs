//! Offline comparison with the dashboard's device index. This never imports
//! code or authorizes HID reports from an untrusted file.
use crate::catalog::PRODUCTS;
use anyhow::{Context, Result, ensure};
use serde_json::Value;
use std::{collections::BTreeMap, collections::BTreeSet, fs, path::Path};

const INDEX: &[u8] = if cfg!(target_os = "macos") {
    b"https://apps-mac.razer.com/synapse/dashboard/AvailableDevices.json"
} else {
    b"https://apps.razer.com/synapse/dashboard/AvailableDevices.json"
};
pub fn check(path: Option<&str>) -> Result<String> {
    let bytes = if let Some(path) = path {
        ensure!(
            fs::metadata(path)?.len() <= 1024 * 1024,
            "Device index too large"
        );
        fs::read(path)?
    } else {
        let store = super::default_store()?;
        let folder = store
            .parent()
            .and_then(Path::parent)
            .context("Missing Razer device cache")?
            .join("Service Worker/CacheStorage");
        cached(&folder)?
    };
    compare(&serde_json::from_slice::<Vec<Value>>(
        bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes),
    )?)
}

fn cached(root: &Path) -> Result<Vec<u8>> {
    use std::io::Read;
    let mut latest = None;
    // Chromium simple cache uses two directory levels and a 24-byte header.
    // Read only enough of each cache key to compare with the static index URL.
    for origin in fs::read_dir(root)? {
        let origin = origin?;
        if !origin.file_type()?.is_dir() {
            continue;
        }
        for group in fs::read_dir(origin.path())? {
            let group = group?;
            if !group.file_type()?.is_dir() {
                continue;
            }
            for entry in fs::read_dir(group.path())? {
                let entry = entry?;
                if !entry.file_name().to_string_lossy().ends_with("_0")
                    || !entry.file_type()?.is_file()
                {
                    continue;
                }
                let Ok(mut f) = fs::File::open(entry.path()) else {
                    continue;
                };
                let mut header = [0; 24 + INDEX.len()];
                if f.read_exact(&mut header).is_err()
                    || &header[24..] != INDEX
                    || u32::from_le_bytes(header[12..16].try_into()?) as usize != INDEX.len()
                {
                    continue;
                }
                let time = f.metadata()?.modified()?;
                let mut bytes = vec![];
                f.take(1024 * 1024).read_to_end(&mut bytes)?;
                if let Some(end) = bytes
                    .windows(8)
                    .position(|w| w == [216, 65, 13, 151, 69, 111, 250, 244])
                {
                    bytes.truncate(end);
                    if latest.as_ref().is_none_or(|(prev, _)| time > *prev) {
                        latest = Some((time, bytes));
                    }
                }
            }
        }
    }
    latest
        .map(|(_, b)| b)
        .context("No local dashboard device index. Supply AvailableDevices.json")
}

fn id(value: &Value) -> Result<u16> {
    let n = u16::try_from(value.as_u64().context("Numeric USB ID required")?)?;
    ensure!(n != 0, "Invalid product ID");
    Ok(n)
}

fn compare(data: &[Value]) -> Result<String> {
    let mut ids = BTreeMap::<u16, BTreeSet<u16>>::new();
    let mut primary = BTreeSet::new();
    ensure!(!data.is_empty(), "Empty catalog");
    for row in data {
        let model = id(&row["productId"])?;
        ensure!(primary.insert(model), "Duplicate product");
        for field in [
            "productId",
            "wiredId",
            "bleId",
            "dongleId",
            "xBoxId",
            "psModeIds",
            "monitorPortIds",
        ] {
            let Some(value) = row.get(field) else {
                continue;
            };
            let variants = value
                .as_array()
                .map_or(std::slice::from_ref(value), Vec::as_slice);
            for variant in variants {
                ids.entry(id(variant)?).or_default().insert(model);
            }
        }
    }
    let mut supported = BTreeSet::new();
    let mut missing = vec![];
    for (pid, models) in &ids {
        match PRODUCTS.get(pid) {
            Some(p) if models.len() == 1 && models.contains(&p.model) => {
                if p.has_hardware() {
                    supported.insert(p.model);
                }
            }
            Some(p) if models.len() > 1 && p.variant == "Shared" && p.controls.is_empty() => (),
            _ => missing.push(format!("{pid:04X}")),
        }
    }
    ensure!(
        missing.is_empty(),
        "Unrecognized or changed IDs: {}",
        missing.join(", ")
    );
    Ok(format!(
        "{} products, {} distinct IDs, {} products with hardware operations (including reads, pairing and Wi-Fi), {} without hardware controls",
        primary.len(),
        ids.len(),
        supported.len(),
        primary.len() - supported.len()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn cache_comparison_accepts_only_the_current_platforms_dashboard_origin() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let group = temp.path().join("first/second");
        fs::create_dir_all(&group)?;
        let entry = |origin: &[u8]| {
            let mut b = vec![0; 24];
            b[12..16].copy_from_slice(&(origin.len() as u32).to_le_bytes());
            b.extend_from_slice(origin);
            b.extend_from_slice(br#"[{"productId":167}]"#);
            b.extend_from_slice(&[216, 65, 13, 151, 69, 111, 250, 244]);
            b
        };
        let windows = b"https://apps.razer.com/synapse/dashboard/AvailableDevices.json".as_slice();
        let mac = b"https://apps-mac.razer.com/synapse/dashboard/AvailableDevices.json".as_slice();
        let (local, other) = if cfg!(target_os = "macos") {
            (mac, windows)
        } else {
            (windows, mac)
        };
        fs::write(group.join("other_0"), entry(other))?;
        assert!(cached(temp.path()).is_err());
        fs::write(group.join("actual_0"), entry(local))?;
        assert_eq!(cached(temp.path())?, br#"[{"productId":167}]"#);
        Ok(())
    }

    #[test]
    fn mac_dashboard_primary_ids_are_known_without_inventing_connection_aliases() {
        // Public Mac dashboard index, SHA-256 a4191e9ca7be45f1…
        let entries = [
            0x02a5, 0x028d, 0x02cd, 0x0287, 0x02b0, 0x02d0, 0x02cf, 0x02b3, 0x02c4, 0x02cc, 0x02d7,
            0x02d8, 0x00c0, 0x00de, 0x00aa, 0x00b6, 0x00c2, 0x00cb, 0x00cc, 0x00d0, 0x00d6, 0x00a7,
            0x00af, 0x00be, 0x00d3, 0x00c7, 0x00e5, 0x0c08, 0x00a4, 0x00b3, 0x0f52, 0x02d4, 0x0e0b,
        ]
        .map(|pid| json!({"productId":pid}));
        assert!(
            compare(&entries)
                .unwrap()
                .starts_with("33 products, 33 distinct IDs")
        );
    }

    #[test]
    fn wifi_and_pairing_only_entries_count_as_hardware() {
        let records = [
            json!({"productId":780}),
            json!({"productId":207}),
            json!({"productId":680}),
        ];
        let summary = compare(&records).unwrap();
        assert!(summary.contains("2 products with hardware operations"));
        assert!(summary.ends_with("1 without hardware controls"));
    }
    #[test]
    fn validate_shared_receivers_and_variants() {
        let records = [
            json!({"productId":117,"dongleId":2308}),
            json!({"productId":574,"dongleId":[2308]}),
            json!({"productId":231,"dongleId":232,"bleId":233}),
        ];
        assert!(
            compare(&records)
                .unwrap()
                .starts_with("3 products, 6 distinct IDs, 3 products")
        );
        assert!(compare(&[json!({"productId":231,"dongleId":168})]).is_err());
        assert!(compare(&[json!({"productId":65535})]).is_err());
    }
}
