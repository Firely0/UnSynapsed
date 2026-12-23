//! G HUB's DATA.FILE is a UTF-8 settings document. The protobuf JSON
//! stored there omits defaults, e.g. a missing isDown is a release.
//! Card and settings samples: github.com/YannBirba/openghub/tree/main/crates/ogh-model/tests/fixtures
use super::{Batch, Timeline};
use crate::bindings::{MacroPart, Step};
use anyhow::{Context, Result, bail, ensure};
use rusqlite::{Connection, types::ValueRef};
use serde::Deserialize;
use serde_json::{Value, value::RawValue};

pub(super) fn database(db: &Connection, batch: &mut Batch) -> Result<bool> {
    // Many other vendors use SQLite. Accept only an ordinary table, never
    // a view, virtual table or computed column supplied by the input.
    if !db.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_list WHERE schema='main'
             AND name='DATA' COLLATE NOCASE AND type='table')",
        [],
        |row| row.get::<_, bool>(0),
    )? || !db.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_xinfo('DATA', 'main')
             WHERE name='FILE' COLLATE NOCASE AND hidden=0)",
        [],
        |row| row.get::<_, bool>(0),
    )? {
        return Ok(false);
    }
    // Each settings row is a complete snapshot. Importing every row brings
    // back deleted macros. Select the newest one like G HUB's settings
    // readers on both Windows and macOS (gabfv/logitech-g-hub-settings-extractor).
    let snapshots = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_xinfo('DATA', 'main')
             WHERE name='_id' COLLATE NOCASE AND hidden=0)",
        [],
        |row| row.get::<_, bool>(0),
    )?;
    let mut query = db.prepare(if snapshots {
        "SELECT FILE FROM main.DATA WHERE _id=(SELECT max(_id) FROM main.DATA)
            AND typeof(_id)='integer' LIMIT 2"
    } else {
        "SELECT FILE FROM main.DATA LIMIT 2"
    })?;
    let mut rows = query.query([])?;
    let Some(row) = rows.next()? else {
        return Ok(false);
    };
    let (ValueRef::Blob(bytes) | ValueRef::Text(bytes)) = row.get_ref(0)? else {
        return Ok(false);
    };
    let Ok(text) = std::str::from_utf8(bytes) else {
        return Ok(false);
    };
    if !document(text.trim_start_matches('\u{feff}'), batch)? {
        return Ok(false);
    }
    ensure!(rows.next()?.is_none(), "Ambiguous G HUB settings database");
    Ok(true)
}

// Borrow the cards out of potentially large settings files, leaving unrelated
// device settings, application lists and scripts unmaterialized.
#[derive(Deserialize)]
struct Envelope<'a> {
    #[serde(borrow)]
    cards: Option<&'a RawValue>,
}

#[derive(Deserialize)]
struct Card<'a> {
    attribute: Option<String>,
    #[serde(default, rename = "readOnly")]
    read_only: bool,
    name: Option<String>,
    #[serde(borrow, rename = "macro")]
    body: Option<&'a RawValue>,
}

pub(super) fn document(text: &str, batch: &mut Batch) -> Result<bool> {
    if !text.contains("MACRO_PLAYBACK") {
        return Ok(false);
    }
    let mut root = serde_json::from_str::<&RawValue>(text)?;
    // Both settings {cards: {cards: [...]}} and exported card collections
    // {cards: [...]} use the same individual records.
    for _ in 0..2 {
        if !root.get().starts_with('{') {
            break;
        }
        let Some(inner) = serde_json::from_str::<Envelope>(root.get())?.cards else {
            break;
        };
        root = inner;
    }

    let cards = if root.get().starts_with('[') {
        array(root, 32_768)?
    } else {
        vec![root]
    };
    let mut found = false;
    for raw in cards {
        if !raw.get().starts_with('{') || !raw.get().contains("MACRO_PLAYBACK") {
            continue;
        }
        let card = serde_json::from_str::<Card>(raw.get()).context("Invalid G HUB card")?;
        let Some(raw) = card.body else { continue };
        if card.attribute.as_deref() != Some("MACRO_PLAYBACK") {
            continue;
        }
        found = true;
        if card.read_only {
            continue;
        }
        batch.record(card.name.as_deref().unwrap_or_default(), |out| {
            let body: Body = serde_json::from_str(raw.get()).context("invalid G HUB macro")?;
            if body.kind == "SEQUENCE" {
                let seq = body.sequence.context("missing G HUB sequence")?;
                sequence(out, seq)
            } else {
                component(out, &payload(raw)?, false)
            }
        })?;
    }
    Ok(found)
}

// Bound nested arrays before allocating their entries, even when a document
// contains millions of very small values.
fn array(raw: &RawValue, limit: usize) -> Result<Vec<&RawValue>> {
    struct List(usize);
    impl<'de> serde::de::Visitor<'de> for List {
        type Value = Vec<&'de RawValue>;
        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("a G HUB list")
        }
        fn visit_seq<A: serde::de::SeqAccess<'de>>(
            self,
            mut seq: A,
        ) -> Result<Self::Value, A::Error> {
            let mut values = vec![];
            while let Some(raw) = seq.next_element()? {
                if values.len() == self.0 {
                    return Err(serde::de::Error::custom("too many G HUB entries"));
                }
                values.push(raw);
            }
            Ok(values)
        }
    }
    let mut de = serde_json::Deserializer::from_str(raw.get());
    Ok(serde::Deserializer::deserialize_seq(&mut de, List(limit))?)
}

#[derive(Deserialize)]
struct Body<'a> {
    #[serde(rename = "type")]
    kind: String,
    #[serde(borrow, alias = "sequences")]
    sequence: Option<Sequence<'a>>,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Sequence<'a> {
    #[serde(borrow)]
    simple_sequence: Block<'a>,
    #[serde(borrow)]
    toggle_sequence: Block<'a>,
    #[serde(borrow)]
    press_sequence: Block<'a>,
    #[serde(borrow)]
    held_sequence: Block<'a>,
    #[serde(borrow)]
    release_sequence: Block<'a>,
    use_default_delay: bool,
    default_delay: u32,
    use_simple_actions: bool,
    use_toggle_actions: bool,
    use_repeat_actions: bool,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Block<'a> {
    #[serde(borrow)]
    components: Option<&'a RawValue>,
    interruptible: bool,
}

impl Block<'_> {
    fn read(&self, out: &mut Timeline, gap: Option<u32>) -> Result<()> {
        let Some(raw) = self.components else {
            return Ok(());
        };
        let start = out.steps.len();
        for raw in array(raw, 100_000)? {
            let value = payload(raw)?;
            if let Some(ms) = gap {
                // "Use standard delays" replaces recorded delays, including
                // zeroes. The gap belongs between actions, not within a chord.
                if value.get("delay").is_some() {
                    action(&value)?;
                    delay(&value["delay"])?;
                    continue;
                }
                if out.steps.len() != start {
                    out.push(Step::Delay(ms))?;
                }
            }
            component(out, &value, true)?;
        }
        if self.interruptible && out.steps.len() > start {
            out.notes
                .insert("G HUB’s interruptible playback setting does not transfer.");
        }
        Ok(())
    }

    fn active(&self) -> bool {
        self.components.is_some_and(|raw| {
            raw.get()
                .strip_prefix('[')
                .is_none_or(|rest| rest.trim_start() != "]")
        })
    }
}

fn sequence(out: &mut Timeline, seq: Sequence<'_>) -> Result<()> {
    let gap = seq.use_default_delay.then_some(if seq.default_delay == 0 {
        50
    } else {
        seq.default_delay
    });
    let simple = seq.simple_sequence.active();
    let toggle = seq.toggle_sequence.active();
    let phases =
        seq.press_sequence.active() || seq.held_sequence.active() || seq.release_sequence.active();
    ensure!(
        u8::from(simple) + u8::from(toggle) + u8::from(phases) == 1
            && (!seq.use_simple_actions || simple)
            && (!seq.use_toggle_actions || toggle)
            && (!seq.use_repeat_actions || phases),
        "empty or conflicting G HUB playback modes"
    );
    if simple {
        seq.simple_sequence.read(out, gap)?;
    } else if toggle {
        seq.toggle_sequence.read(out, gap)?;
        out.toggle();
    } else {
        out.push(Step::Part(MacroPart::Press))?;
        seq.press_sequence.read(out, gap)?;
        out.push(Step::Part(MacroPart::Hold))?;
        // A repeat must be independently balanced. Keys held from Press
        // through Release remain owned by the outer sections.
        let mut held = Timeline::default();
        seq.held_sequence.read(&mut held, gap)?;
        ensure!(
            held.keys.is_empty() && held.buttons == 0,
            "an unbalanced hold section cannot repeat"
        );
        for step in held.steps {
            let conflict = match step {
                Step::Up(k) | Step::Down(k) => out.keys.contains(&k),
                Step::Buttons(_) | Step::DoubleClick(_) => out.buttons != 0,
                Step::Text(_) => !out.keys.is_empty() || out.buttons != 0,
                _ => false,
            };
            ensure!(!conflict, "hold section takes over a pressed input");
            out.push(step)?;
        }
        out.notes.extend(held.notes);
        out.push(Step::Part(MacroPart::Release))?;
        seq.release_sequence.read(out, gap)?;
        ensure!(out.steps.len() > 3, "empty G HUB sequence");
    }
    Ok(())
}

fn payload(raw: &RawValue) -> Result<Value> {
    ensure!(raw.get().len() <= 512 * 1024, "oversized G HUB action");
    let value: Value = serde_json::from_str(raw.get()).context("invalid G HUB action")?;
    ensure!(value.is_object(), "expected a G HUB action");
    Ok(value)
}

// The nested value identifies its type. Recorded inputs can have "type":
// "INVALID" even in a fully populated G HUB export.
fn action(value: &Value) -> Result<&str> {
    let mut names = value
        .as_object()
        .context("invalid G HUB component")?
        .keys()
        .filter(|k| !matches!(k.as_str(), "name" | "type"));
    let name = names.next().context("missing G HUB action")?;
    ensure!(names.next().is_none(), "ambiguous G HUB action");
    Ok(name)
}

fn flag(v: &Value, key: &str) -> Result<bool> {
    match v.get(key) {
        None => Ok(false),
        Some(v) => v.as_bool().context("invalid G HUB flag"),
    }
}

fn usage(v: &Value) -> Result<u8> {
    v.as_u64()
        .and_then(|n| n.try_into().ok())
        .or_else(|| v.as_str()?.parse().ok())
        .context("invalid HID usage")
}

fn delay(v: &Value) -> Result<u32> {
    let obj = v.as_object().context("invalid G HUB delay")?;
    if obj.is_empty() {
        return Ok(0);
    }
    v["durationMs"]
        .as_u64()
        .and_then(|n| n.try_into().ok())
        .context("invalid G HUB duration")
}

fn component(out: &mut Timeline, value: &Value, nested: bool) -> Result<()> {
    let kind = if nested {
        action(value)?
    } else {
        match value["type"].as_str() {
            Some("KEYSTROKE") => "keystroke",
            Some("MOUSE") => "mouse",
            Some("MEDIA") => "media",
            Some("TEXT" | "TEXT_BLOCK") => "textBlock",
            Some("LAUNCH_APPLICATION") => "app",
            Some("ACTION") => bail!("requires a G HUB application integration"),
            _ => bail!("unsupported G HUB action"),
        }
    };
    let body = &value[kind];
    match kind {
        "keyboard" => out.key(usage(&body["hidUsage"])?, flag(body, "isDown")?),
        "delay" => out.push(Step::Delay(delay(body)?)),
        "mouse" if nested => match (body.get("button"), body.get("wheel")) {
            (Some(button), None) => {
                let index = usage(&button["hidUsage"])?
                    .checked_sub(1)
                    .context("invalid mouse button")?;
                out.button(index, flag(button, "isDown")?)
            }
            (None, Some(wheel)) => {
                let positive = flag(wheel, "isPositive")?;
                match usage(&wheel["hidUsage"])? {
                    6 => out.push(Step::Wheel(positive)),
                    7 => out.push(Step::HorizontalWheel(positive)),
                    _ => bail!("unknown scroll axis"),
                }
            }
            _ => bail!("unknown G HUB mouse event"),
        },
        "mouse" | "mouseMacro" => match body["action"].as_str() {
            Some("BUTTON") => out.click(
                usage(&body["hidUsage"])?
                    .checked_sub(1)
                    .context("invalid mouse button")?,
            ),
            Some("BUTTON_DOUBLE_CLICK") => out.double_click(),
            Some("WHEEL_UP") => out.push(Step::Wheel(true)),
            Some("WHEEL_DOWN") => out.push(Step::Wheel(false)),
            Some("WHEEL_LEFT") => out.push(Step::HorizontalWheel(false)),
            Some("WHEEL_RIGHT") => out.push(Step::HorizontalWheel(true)),
            _ => bail!("unsupported G HUB mouse action"),
        },
        "textBlock" => {
            let text = body["text"]
                .as_str()
                .filter(|s| !s.is_empty())
                .context("empty text block")?;
            out.push(Step::Text(text.to_owned()))
        }
        "keystroke" => {
            let mut modifiers = vec![];
            if let Some(raw) = body.get("modifiers") {
                let ids = raw.as_array().context("invalid modifiers")?;
                ensure!(ids.len() <= 8, "too many modifiers");
                for id in ids {
                    modifiers.push(usage(id)?);
                }
            }
            out.chord(usage(&body["code"])?, &modifiers)
        }
        "media" => out.media_tap(body["usage"].as_str().context("missing media usage")?),
        "app" => {
            ensure!(
                body.get("argumentList")
                    .is_none_or(|v| v.as_array().is_some_and(Vec::is_empty)),
                "application launch arguments cannot be represented safely"
            );
            out.launch(
                body["executablePath"]
                    .as_str()
                    .context("missing application path")?,
            )
        }
        _ => bail!("unsupported G HUB sequence component"),
    }
}
