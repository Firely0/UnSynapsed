//! Keep the editable dictionaries out of the binary. Store the English keys
//! once, with one separately compressed column per selectable language.
use flate2::{Compression, write::ZlibEncoder};
use std::{collections::BTreeMap, fs, io::Write, path::Path};

fn slots(line: &str) -> Vec<usize> {
    let mut slots = Vec::new();
    for (i, run) in line.split('{').enumerate() {
        let tail = if i == 0 {
            run
        } else {
            let (slot, rest) = run
                .split_once('}')
                .unwrap_or_else(|| panic!("Unclosed slot in {line:?}"));
            let index = slot
                .parse::<usize>()
                .unwrap_or_else(|_| panic!("Invalid slot in {line:?}"));
            assert_eq!(slot, index.to_string(), "Noncanonical slot in {line:?}");
            slots.push(index);
            rest
        };
        assert!(!tail.contains('}'), "Unexpected brace in {line:?}");
    }
    slots.sort_unstable();
    slots
}

fn write(out: &Path, code: &str, rows: Vec<String>) {
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::best());
    encoder.write_all(rows.join("\0").as_bytes()).unwrap();
    fs::write(out.join(format!("{code}.z")), encoder.finish().unwrap()).unwrap();
}

pub fn pack(out: &Path) {
    println!("cargo:rerun-if-changed=locales");
    let mut keys: Option<Vec<String>> = None;
    for entry in fs::read_dir("locales").unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_none_or(|ext| ext != "json") {
            continue;
        }
        let code = path.file_stem().unwrap().to_str().unwrap();
        assert_ne!(code, "en", "English is the source language");
        let source = fs::read_to_string(&path).unwrap();
        let table: BTreeMap<String, String> =
            serde_json::from_str(&source).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        // Check the on-disk representation as well. A duplicate key would
        // otherwise silently replace a translator's previous entry.
        assert!(
            serde_json::to_string_pretty(&table).unwrap() == source.trim().replace("\r\n", "\n"),
            "{} must have sorted unique keys and two-space indentation",
            path.display()
        );
        let expected = keys.get_or_insert_with(|| table.keys().cloned().collect());
        for key in expected {
            let value = table
                .get(key)
                .unwrap_or_else(|| panic!("{code} is missing {key:?}"));
            for text in [key, value] {
                assert!(
                    !text.is_empty()
                        && text.trim() == text
                        && !text.contains(['\0', '\r', '\u{fffd}']),
                    "Invalid entry in {code}: {key:?}"
                );
            }
            assert!(
                value
                    .strip_prefix('=')
                    .is_none_or(|other| !table.contains_key(other)),
                "Unresolved translation reference in {code}: {key:?}"
            );
            assert_eq!(
                key.matches('\n').count(),
                value.matches('\n').count(),
                "Changed line breaks in {code}: {key:?}"
            );
            assert_eq!(
                slots(key),
                slots(value),
                "Changed placeholders in {code}: {key:?}"
            );
        }
        assert_eq!(
            table.len(),
            keys.as_ref().unwrap().len(),
            "Extra entries in {code}"
        );
        write(out, code, table.into_values().collect());
    }
    write(out, "en", keys.expect("Missing translations"));
}
