//! Reject untrusted macro payloads before constructing editor actions.
//! A native Switch row can carry arbitrary JSON. Even a small file could
//! expand into millions of heap-allocated values before the policy runs.
use super::*;
use serde::de::{Error as _, IgnoredAny, MapAccess, Visitor};

#[derive(Deserialize)]
struct Header {
    manifest: Version,
    #[serde(default)]
    profiles: Vec<IgnoredAny>,
    #[serde(default)]
    macros: Vec<Macro>,
    studio: Option<Version>,
}

#[derive(Deserialize)]
struct Version {
    version: u64,
}

#[derive(Deserialize)]
struct Macro {
    steps: Vec<Row>,
}

// Zero-sized rows count events without allocating a second event array.
// Inspect only the externally tagged variant and skip its payload. The
// ordinary typed decoder and positive list still check every accepted row.
struct Row;

impl<'de> Deserialize<'de> for Row {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        d.deserialize_any(Self)
    }
}

impl<'de> Visitor<'de> for Row {
    type Value = Self;

    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("a portable macro event")
    }

    fn visit_str<E: serde::de::Error>(self, name: &str) -> Result<Self, E> {
        if name != "LoopEnd" {
            return Err(E::custom("Unknown macro event"));
        }
        Ok(Self)
    }

    fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<Self, M::Error> {
        match map.next_key::<&str>()? {
            None | Some("Switch" | "Text" | "Launch" | "RunCommand" | "Macro" | "LegacyMacro") => {
                Err(M::Error::custom("Nonportable macro event"))
            }
            Some(_) => {
                map.next_value::<IgnoredAny>()?;
                Ok(Self)
            }
        }
    }
}

pub(super) fn check(data: &[u8]) -> Result<()> {
    let header: Header = serde_json::from_slice(data)?;
    ensure!(
        header.manifest.version == 1
            && header
                .studio
                .is_none_or(|s| exchange::Backup::supports_version(s.version)),
        Problem::Version
    );
    ensure!(
        header.profiles.len() <= MAX_ENTRIES
            && header.macros.len() <= MAX_ENTRIES
            && header.macros.iter().all(|seq| seq.steps.len() <= 100_000),
        Problem::Inventory
    );
    Ok(())
}

#[test]
fn compact_untrusted_actions_never_reach_the_native_action_decoder() {
    // Use a bounded string fixture. It expands into many separate JSON
    // numbers if the native editor decodes Switch::Choose before review.
    let payload = "0,".repeat(100_000);
    for key in [
        "Switch",
        r"Sw\u0069tch",
        "RunCommand",
        "Launch",
        "Text",
        "Macro",
        "LegacyMacro",
    ] {
        let row = format!(r#"{{"{key}":{{"Choose":{{"lighting":false,"source":[{payload}0]}}}}}}"#);
        let doc = format!(r#"{{"manifest":{{"version":1}},"macros":[{{"steps":[{row}]}}]}}"#);
        assert!(check(doc.as_bytes()).is_err(), "{key}");
    }
}

#[test]
fn unsupported_formats_and_overlong_inventories_are_distinct() -> Result<()> {
    check(br#"{"manifest":{"version":1},"studio":{"version":3}}"#)?;
    check(br#"{"manifest":{"version":1},"studio":{"version":4}}"#)?;
    check(br#"{"manifest":{"version":1},"studio":{"version":5}}"#)?;
    check(br#"{"manifest":{"version":1},"studio":{"version":6}}"#)?;
    for value in [
        serde_json::json!({"manifest":{"version":300}, "future":[]}),
        serde_json::json!({"manifest":{"version":1}, "studio":{"version":255}}),
    ] {
        let err = decode(&encode(&value)?).err().expect("unsupported format");
        assert_eq!(problem(&err), Problem::Version);
    }
    let too_many = serde_json::json!({
        "manifest":{"version":1},
        "profiles": vec![0; MAX_ENTRIES + 1]
    });
    let err = decode(&encode(&too_many)?)
        .err()
        .expect("overlong inventory");
    assert_eq!(problem(&err), Problem::Inventory);
    Ok(())
}

#[test]
fn maximum_draft_and_large_paths_survive_but_extra_rows_are_refused() -> Result<()> {
    use crate::bindings::motion::{Sample, Space, Stroke};
    let mut steps = vec![Step::Delay(1); 99_000];
    steps.push(Step::Path(
        Stroke {
            space: Space::Screen,
            samples: (0..1000).map(|x| Sample { x, y: 1, wait: 0 }).collect(),
        }
        .into(),
    ));
    let library = Library {
        macros: vec![Sequence {
            name: "Sketch".into(),
            steps,
        }],
        ..Default::default()
    };
    let export = prepare(library.clone(), BTreeMap::new(), BTreeMap::new())?;
    let mut b = decode(&export.bytes)?;
    assert_eq!(b.macros, library.macros);
    b.macros[0].steps = vec![Step::Delay(1); 100_000];
    let bytes = encode(&b)?;
    assert_eq!(decode(&bytes)?.macros[0].steps.len(), 100_000);
    b.macros[0].steps.push(Step::Delay(1));
    let err = decode(&encode(&b)?).err().expect("overlong draft");
    assert_eq!(problem(&err), Problem::Inventory);
    Ok(())
}

#[test]
fn only_verified_macro_calls_pass_preflight() -> Result<()> {
    // Use actual wire tags. The legacy variant serializes as Macro,
    // while the editor stores a verified reference as MacroRef.
    for (step, allowed) in [
        (Step::LegacyMacro("Tap".into()), false),
        (Step::Macro("Tap".into()), true),
    ] {
        let doc = serde_json::json!({
            "manifest": {"version": 1},
            "macros": [{"steps": [step]}]
        });
        assert_eq!(check(&serde_json::to_vec(&doc)?).is_ok(), allowed);
    }
    Ok(())
}
