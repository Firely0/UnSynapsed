//! Synapse 2 stores the physical inputs and their actions together in a
//! Profile, not in Emily3 feature files. Convert only unambiguous inputs
//! from the active map and feed them into the normal catalog review.
use super::{doc::*, *};
use roxmltree::Node;

mod outputs;

/// The same ID may be braced in a macro and unbraced in an assignment.
/// Never turn the all-zero sentinel into a resolved profile or macro.
fn uuid(value: &str) -> Result<String> {
    let id = value
        .strip_prefix('{')
        .and_then(|s| s.strip_suffix('}'))
        .unwrap_or(value);
    ensure!(
        id.len() == 36
            && id.bytes().enumerate().all(|(i, b)| {
                if matches!(i, 8 | 13 | 18 | 23) {
                    b == b'-'
                } else {
                    b.is_ascii_hexdigit()
                }
            })
            && id.bytes().any(|c| c != b'0' && c != b'-'),
        INVALID
    );
    Ok(id.to_ascii_lowercase())
}

pub(super) fn read_macro(
    name: &str,
    bytes: &[u8],
    ambiguous: &mut BTreeSet<String>,
) -> Result<xml::Record> {
    let text = decode(bytes)?;
    let doc = doc::parse(&text)?;
    let root = doc.root_element();
    ensure!(root.has_tag_name("Macro"), INVALID);
    let mut record = xml::profile_macro(root, name);
    // Standalone XML imports keep v2 UUIDs unset to avoid matching v3
    // callers. Here even a rejected macro reserves its ID in this account.
    record.guid = match opt(root, "UUID") {
        Ok(value) => value.and_then(|v| uuid(v).ok()),
        Err(e) => {
            // A malformed record must not let a different macro claim
            // one of its IDs and silently take over its button.
            for node in root.children().filter(|n| n.has_tag_name("UUID")) {
                if let Some(value) = node.text().and_then(|s| uuid(s.trim()).ok()) {
                    ambiguous.insert(value);
                }
            }
            return Err(e);
        }
    };
    Ok(record)
}

pub(super) fn resolve(source: &mut Source, ambiguous: &BTreeSet<String>) {
    let known = source
        .macros
        .iter()
        .filter_map(|m| m.guid.as_deref())
        .filter(|id| !ambiguous.contains(*id))
        .collect::<BTreeSet<_>>();
    for row in &mut source.profiles {
        if let Some(mappings) = row.data["mappings"].as_array_mut() {
            let before = mappings.len();
            mappings.retain(|m| {
                m["outputType"] != "macroGroup"
                    || m["macroGroup"]["guid"]
                        .as_str()
                        .is_some_and(|id| known.contains(id))
            });
            row.skipped += before - mappings.len();
            if mappings.is_empty() {
                row.features.clear();
                row.supported = false;
            }
        }
    }
}

pub(super) fn profile(root: Node<'_, '_>, count: &mut usize) -> Result<DeviceProfile> {
    ensure!(one(root, "ProfileId")?.is_none(), INVALID);
    let device = section(root, "Device")?;
    ensure!(number(device, "VID")? == 0x1532, INVALID);
    let pid = number(device, "PID")?;
    ensure!(pid != 0, INVALID);
    let name = label(root, "ProfileName")?;
    let guid = uuid(field(root, "UUID")?)?;
    let editor = crate::profile_file::editor_pid(pid).unwrap_or(pid);
    let mut row = DeviceProfile {
        pid,
        name: name.into(),
        id: guid.clone(),
        editor,
        supported: false,
        selected: false,
        features: Vec::new(),
        omitted: Vec::new(),
        skipped: 0,
        data: json!({"guid":guid,"name":name}),
    };
    let Some(p) = PRODUCTS
        .get(&pid)
        .filter(|p| can_import(p) && p.can_assign())
    else {
        return Ok(row);
    };
    if let Some(family) = opt(device, "DeviceType")? {
        ensure!(family.eq_ignore_ascii_case(p.family), INVALID);
    }
    let mut keys = Keys::default();
    let active = active_map(root, &mut row.omitted)?;
    for tag in ["KeyList", "ButtonList", "DKMList"] {
        if let Some(list) = one(active, tag)? {
            keys.collect(p, list, count)?;
        }
    }
    if let Some(pages) = one(active, "DKMPages")? {
        // Multiple programmable pages can give the same physical key
        // different actions. Import only an unambiguous active page.
        let count_pages = pages.children().filter(|n| n.has_tag_name("Page")).count();
        let page = active_page(active, pages).and_then(|n| section(n, "DKMList"));
        if count_pages != 1 || page.is_err() {
            row.omitted.push("DKMPages".into());
        }
        if let Ok(list) = page {
            keys.collect(p, list, count)?;
        }
    }
    row.skipped = keys.skipped;
    let rows = keys.rows.into_values().flatten().collect::<Vec<_>>();
    if !rows.is_empty() {
        row.supported = true;
        row.features.push("Mappings".into());
        row.data["mappings"] = Value::Array(rows);
    }
    Ok(row)
}

fn active_page<'a, 'i>(root: Node<'a, 'i>, pages: Node<'a, 'i>) -> Result<Node<'a, 'i>> {
    let inside = opt(pages, "PageActive")?;
    let outside = opt(root, "PageActive")?;
    ensure!(inside.is_none() || outside.is_none(), INVALID);
    let mut selected = None;
    let active = inside.or(outside).map(str::parse::<u16>).transpose()?;
    for page in pages.children().filter(|n| n.has_tag_name("Page")) {
        if let Some(active) = active
            && number(page, "PageIndex")? != active
        {
            continue;
        }
        ensure!(selected.replace(page).is_none(), INVALID);
    }
    selected.context(INVALID)
}

fn active_map<'a, 'i>(root: Node<'a, 'i>, omitted: &mut Vec<String>) -> Result<Node<'a, 'i>> {
    let Some(map) = one(root, "Keymap")? else {
        return Ok(root);
    };
    for tag in ["KeyList", "ButtonList", "DKMList", "DKMPages"] {
        ensure!(one(root, tag)?.is_none(), INVALID);
    }
    let active = number(map, "ActiveKeymap")?;
    let mut selected = None;
    let mut others = false;
    for entry in map.children().filter(|n| n.has_tag_name("KeymapItem")) {
        if number(entry, "KeymapIndex")? == active {
            ensure!(selected.replace(entry).is_none(), INVALID);
        } else {
            others = true;
        }
    }
    if others {
        omitted.push("KeymapItem".into());
    }
    selected.context(INVALID)
}

#[derive(Default)]
struct Keys {
    rows: BTreeMap<String, Option<Value>>,
    skipped: usize,
    total: usize,
}

impl Keys {
    fn collect(&mut self, p: &Product, list: Node<'_, '_>, count: &mut usize) -> Result<()> {
        use std::collections::btree_map::Entry;
        for input in list.children().filter(Node::is_element) {
            *count += 1;
            self.total += 1;
            ensure!(*count <= 65_536 && self.total <= 2048, LIMIT);
            let Ok((key, mut row)) = physical(p, list.tag_name().name(), input) else {
                self.skipped += 1;
                continue;
            };
            let action =
                section(input, "Assignment").and_then(|action| outputs::convert(&mut row, action));
            let value = match action {
                Ok(true) if assignable(p, &row) => Some(row),
                Ok(false) => None,
                _ => {
                    self.skipped += 1;
                    None
                }
            };
            match self.rows.entry(key) {
                Entry::Vacant(slot) => {
                    slot.insert(value);
                }
                Entry::Occupied(mut slot) => {
                    self.skipped +=
                        usize::from(slot.insert(None).is_some()) + usize::from(value.is_some());
                }
            }
        }
        Ok(())
    }
}

fn assignable(p: &Product, row: &Value) -> bool {
    let Some((layer, key)) = input_for(p, row, None) else {
        return false;
    };
    // Reject unknown key codes, invalid modes and disallowed assignments
    // before the preview promises a profile that cannot be added.
    actions::action(row, p.family == "Mouse").is_ok_and(|action| {
        crate::product::defaults::allows_extra(p, key, layer == 1, &action.binding)
    })
}

fn usage(id: &str) -> Result<u8> {
    ensure!(
        matches!(id.len(), 6 | 8) && id.bytes().all(|b| b.is_ascii_hexdigit()),
        INVALID
    );
    let code = u32::from_str_radix(id, 16)?;
    ensure!(code >> 16 == 7, INVALID);
    u8::try_from(code & 0xffff).context(INVALID)
}

fn physical(p: &Product, list: &str, input: Node<'_, '_>) -> Result<(String, Value)> {
    let id = input.attribute("id").context(INVALID)?;
    let (kind, key) = match (list, input.tag_name().name()) {
        ("KeyList", "Key") => ("KeyInput", mappings::key_usage_input(p, usage(id)?)?),
        ("DKMList", "DKM") => {
            let suffix = id
                .strip_prefix("DKMKBM")
                .or_else(|| id.strip_prefix("DKMM"))
                .context(INVALID)?;
            let &[n @ b'1'..=b'9'] = suffix.as_bytes() else {
                bail!(INVALID)
            };
            ("DKMInput", format!("DKM_M_0{}", n as char))
        }
        ("ButtonList", "Button") if p.family == "Mouse" => {
            let code = id
                .strip_prefix("0x")
                .or_else(|| id.strip_prefix("0X"))
                .context(INVALID)?;
            ensure!(code.len() == 2, INVALID);
            let key = match u8::from_str_radix(code, 16)? {
                1 => "LeftClick",
                2 => "RightClick",
                3 => "ScrollButton",
                4 => "Button4",
                5 => "Button5",
                6 => "ScrollLeft",
                7 => "ScrollRight",
                9 => "ScrollUp",
                10 => "ScrollDown",
                _ => bail!(INVALID),
            };
            ("MouseInput", key.into())
        }
        _ => bail!(INVALID),
    };
    Ok((
        key.clone(),
        json!({"inputType":kind,"inputID":key,"isHyperShift":false}),
    ))
}
