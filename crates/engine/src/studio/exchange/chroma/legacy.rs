//! Synapse 3 exports are ZIPs of independent LightingEffects documents.
//! Razer Studio main.0b34ec4f.js modules 8480, 2904 and 6257 describe the
//! conversion. Read only the visual data. No extraction, handles or scripts.
use super::*;
use roxmltree::{Document, Node, ParsingOptions};
use std::{io::Cursor, str::FromStr};
use zip::ZipArchive;

mod devices;
mod effects;
#[cfg(test)]
mod tests;

const BAD_FILE: &str = "Invalid Synapse archive";
const BAD_PROFILE: &str = "Invalid Synapse 3 lighting profile.";
const BAD_REGION: &str = "Invalid lighting region";
const TOO_LARGE: &str = "The lighting archive is too large. Export fewer scenes at once.";
const MAX_XML: u64 = 4 * 1024 * 1024;
const MAX_PROFILES: usize = 256;
const MAX_REGIONS: usize = 1024;
type Notes = BTreeSet<String>;
type Xml<'a> = Node<'a, 'a>;

#[derive(Default)]
struct Review {
    // A skipped part has no output to attach its warning to. Show it with
    // the whole import. Keep conversion notes on the devices they affect.
    shared: Notes,
    outputs: BTreeMap<Output, Notes>,
}

impl Review {
    fn for_part(&self, layers: &[Layer]) -> Notes {
        let mut notes = self.shared.clone();
        for target in layers
            .iter()
            .filter_map(|l| l.target)
            .collect::<BTreeSet<_>>()
        {
            if let Some(output) = self.outputs.get(&target) {
                notes.extend(output.iter().cloned());
            }
        }
        notes
    }
}

pub(in crate::studio::exchange) fn read(bytes: &[u8], remaining: &mut u64) -> Result<Vec<Entry>> {
    let mut zip = ZipArchive::new(Cursor::new(bytes)).map_err(|_| anyhow::anyhow!(BAD_FILE))?;
    // Check local names, flags, sizes and CRCs against the directory too.
    // This also rejects duplicates, overlaps and unlisted local headers.
    ensure!(
        (1..=MAX_PROFILES).contains(&zip.len()) && zip.validate_header_consistency().is_ok(),
        BAD_FILE
    );
    let mut names = BTreeSet::new();
    let mut result = Vec::new();
    for i in 0..zip.len() {
        let item = zip.by_index_raw(i).map_err(|_| anyhow::anyhow!(BAD_FILE))?;
        let name = item.name().map_err(|_| anyhow::anyhow!(BAD_FILE))?;
        // Only root XML entries belong to Studio. Never interpret the name
        // as a path, including on archives created on a different OS.
        if name.contains(['/', '\\', ':', '\0']) || !name.to_ascii_lowercase().ends_with(".xml") {
            continue;
        }
        ensure!(
            item.is_file()
                && !item.encrypted()
                && name.len() <= 255
                && names.insert(name.to_ascii_lowercase()),
            BAD_FILE
        );
        let size = item.size();
        ensure!(size <= (*remaining).min(MAX_XML), TOO_LARGE);
        *remaining -= size;
        drop(item);
        let mut data = Vec::new();
        let n = zip
            .by_index(i)
            .map_err(|_| anyhow::anyhow!(BAD_FILE))?
            .take(size + 1)
            .read_to_end(&mut data)
            .map_err(|_| anyhow::anyhow!(BAD_FILE))?;
        ensure!(n as u64 == size, BAD_FILE);
        match profile(&data) {
            Ok(entries) => result.extend(entries),
            Err(error) => {
                let mut entry = Entry::new(&format!("#{}", i + 1));
                entry.finish(Err(error));
                result.push(entry);
            }
        }
        ensure!(result.len() <= MAX_PROFILES, TOO_LARGE);
    }
    ensure!(
        !result.is_empty(),
        "Choose a file with 1 to 256 lighting profiles."
    );
    Ok(result)
}

// Only direct children are meaningful. Repeated scalar fields, nested
// markup and empty numbers must not turn into valid defaults.
fn optional<'a>(node: Xml<'a>, key: &str) -> Result<Option<Xml<'a>>> {
    let mut found = node.children().filter(|child| child.has_tag_name(key));
    let first = found.next();
    ensure!(found.next().is_none(), BAD_PROFILE);
    Ok(first)
}

fn one<'a>(node: Xml<'a>, key: &str) -> Result<Xml<'a>> {
    optional(node, key)?.context(BAD_PROFILE)
}

fn list<'a>(node: Xml<'a>, tag: &str, limit: usize) -> Result<Vec<Xml<'a>>> {
    let mut out = Vec::new();
    for item in node.children().filter(Node::is_element) {
        ensure!(item.has_tag_name(tag) && out.len() < limit, BAD_PROFILE);
        out.push(item);
    }
    Ok(out)
}

fn scalar(node: Xml<'_>) -> Result<&str> {
    let mut children = node.children();
    let first = children.next();
    ensure!(
        first.is_none_or(|c| c.is_text()) && children.next().is_none(),
        BAD_PROFILE
    );
    Ok(node.text().unwrap_or_default().trim())
}
fn text<'a>(node: Xml<'a>, key: &str) -> Result<Option<&'a str>> {
    optional(node, key)?.map(scalar).transpose()
}
fn field<T: FromStr>(node: Xml<'_>, key: &str) -> Result<Option<T>> {
    text(node, key)?
        .map(|s| s.parse().ok().context(BAD_PROFILE))
        .transpose()
}

fn clean(name: &str) -> String {
    clean_label(name, 48)
}

// roxmltree's node limit does not count attributes or the namespace bindings
// inherited by descendants. Bound those before building the tree. Studio
// writes its data as elements, with just the schema declarations on the root.
fn check_markup(xml: &str) -> Result<()> {
    let mut attributes = 0;
    let mut namespaces = 0;
    // A literal '<' is forbidden in an XML attribute. Inside a quoted
    // value, '>' and '=' are ordinary text and must not end or inflate a tag.
    let mut tags = xml.split('<').skip(1);
    while let Some(tag) = tags.next() {
        // Comments, CDATA and processing instructions may contain literal
        // examples of markup. They add no attributes to the document.
        if tag.starts_with(['?', '!']) {
            let end = if tag.starts_with("!--") {
                "-->"
            } else if tag.starts_with("![CDATA[") {
                "]]>"
            } else if tag.starts_with('?') {
                "?>"
            } else {
                bail!(BAD_PROFILE); // DTDs and other declarations
            };
            if !tag.contains(end) {
                tags.find(|part| part.contains(end)).context(BAD_PROFILE)?;
            }
            continue;
        }
        if tag.starts_with('/') {
            continue;
        }
        let mut quote = None;
        let mut local = 0;
        for (i, byte) in tag.bytes().enumerate() {
            if let Some(delimiter) = quote {
                if byte == delimiter {
                    quote = None;
                }
                continue;
            }
            match byte {
                b'>' => break,
                b'"' | b'\'' => quote = Some(byte),
                b'=' => {
                    local += 1;
                    attributes += 1;
                    let key = tag[..i]
                        .split_ascii_whitespace()
                        .next_back()
                        .unwrap_or_default();
                    if key == "xmlns" || key.starts_with("xmlns:") {
                        namespaces += 1;
                    }
                    ensure!(
                        local <= 64 && attributes <= 2048 && namespaces <= 64,
                        BAD_PROFILE
                    );
                }
                _ => {}
            }
        }
    }
    Ok(())
}

/// Review one Synapse 3 LightingEffects XML document from a local export.
/// Nothing is selected automatically. Batch callers must also cap the
/// aggregate XML input at 16 MiB and the resulting list at 256 entries.
pub fn legacy_profile(bytes: &[u8]) -> Result<Vec<Entry>> {
    ensure!(bytes.len() as u64 <= MAX_XML, TOO_LARGE);
    let entries = profile(bytes)?;
    ensure!(entries.len() <= MAX_PROFILES, TOO_LARGE);
    Ok(entries)
}

fn profile(bytes: &[u8]) -> Result<Vec<Entry>> {
    let xml = std::str::from_utf8(bytes).ok().context(BAD_PROFILE)?;
    check_markup(xml)?;
    let doc = Document::parse_with_options(
        xml,
        ParsingOptions {
            allow_dtd: false,
            nodes_limit: 128_000,
            ..Default::default()
        },
    )
    .ok()
    .context(BAD_PROFILE)?;
    let root = doc.root_element();
    ensure!(
        root.has_tag_name("LightingEffects")
            && text(root, "Mode")? == Some("advanced")
            && text(root, "Version")? == Some("3"),
        BAD_PROFILE
    );
    let title = clean(scalar(one(root, "Name")?)?);
    ensure!(!title.is_empty(), BAD_PROFILE);
    let mut review = Review::default();
    let inventory = devices::Inventory::read(root, &mut review)?;
    let layers = one(root, "EffectLayers")?;
    ensure!(
        layers
            .descendants()
            .filter(|n| n.has_tag_name("Item"))
            .count()
            <= MAX_REGIONS,
        "Too many lighting regions."
    );
    let mut draft = Timeline {
        layers: Vec::new(),
        ..Default::default()
    };
    let mut folder = None;
    for source in list(layers, "EffectLayer", 256)? {
        if let Err(error) = layer(source, &inventory, &mut draft, &mut folder, &mut review) {
            review.shared.insert(format!("Skipped a layer. {error}"));
        }
    }
    draft.layers.reverse();
    inventory.check_reactive(&mut draft.layers, &mut review.shared);
    let positions = inventory.positions(&draft.layers);
    Ok(entries(&title, draft, positions, review))
}

fn center(region: Xml<'_>) -> Option<[i32; 2]> {
    let item = one(region, "Center").ok()?;
    let axis = |name| {
        let value = field::<f64>(item, name).ok()??;
        (value.abs() <= 2500.).then(|| (value * 40.).round() as i32)
    };
    Some([axis("px")?, axis("py")?])
}

fn layer<'a>(
    source: Xml<'a>,
    inventory: &devices::Inventory,
    draft: &mut Timeline,
    folder: &mut Option<(&'a str, Folder, u8)>,
    review: &mut Review,
) -> Result<()> {
    // Take the group before parsing its successor. A broken group header
    // must never reveal its children under a previous group of the same name.
    let previous = folder.take();
    let name = scalar(one(source, "Effect")?)?;
    ensure!(!name.is_empty() && name == clean(name), BAD_PROFILE);
    let group = text(source, "GroupId")?.filter(|id| !id.is_empty());
    if name != "none" && group.is_some() {
        *folder = previous;
    }
    let visible = field(source, "Visible")?.context(BAD_PROFILE)?;
    let alpha = field::<u8>(source, "Alpha")?.unwrap_or(100);
    ensure!(alpha <= 100, BAD_PROFILE);
    if name == "none" {
        let id = group.context(BAD_PROFILE)?;
        let clean_id = clean(id);
        ensure!(!clean_id.is_empty(), BAD_PROFILE);
        *folder = Some((
            id,
            Folder {
                name: draft.free_name(&clean_id),
                visible,
            },
            alpha,
        ));
        return Ok(());
    }
    let kind = effect(name)?;
    // Neither Studio module 2904 nor the separate Synapse 3 account
    // migration converter defines XML Tidal colors, timing or center.
    ensure!(
        kind != Kind::Tidal,
        "Studio cannot import Tidal from Synapse 3 XML. Add the layer manually."
    );
    let mut base = Layer::new(kind, draft.length);
    if let Some(title) = text(source, "Name")?.map(clean).filter(|s| !s.is_empty()) {
        base.name = title;
    }
    base.visible = visible;
    base.opacity = alpha;
    if let Some(id) = group {
        let (_, parent, a) = folder
            .as_ref()
            .filter(|(key, ..)| *key == id)
            .context(BAD_PROFILE)?;
        base.folder = Some(parent.clone());
        base.opacity = ((u16::from(alpha) * u16::from(*a) + 50) / 100) as u8;
    }
    let regions = list(one(source, "Regions")?, "EffectRegion", MAX_REGIONS)?;
    ensure!(!regions.is_empty(), "No assigned lights in this layer.");
    let mut layer_notes = Notes::new();
    let mut anchor = None;
    if kind == Kind::Wheel {
        // Studio takes both controls from the first region for the whole
        // wheel. Its global canvas center is not a per-device percentage.
        base.reverse = optional(regions[0], "Direction")?.is_some();
        if optional(regions[0], "Center")?.is_some() {
            anchor = center(regions[0]);
            if anchor.is_none() {
                layer_notes.insert(geometry::CENTER_NOTE.into());
            }
        }
    }
    let first = draft.layers.len();
    let mut merge_from = first;
    let mut previous = Vec::new();
    for region in regions {
        // Two different triggers or gradients can have the same approximate
        // rendering. Only join selections when the source settings match too.
        let params = region
            .children()
            .filter(|n| n.is_element() && !n.has_tag_name("Cells"))
            .map(|n| &n.document().input_text()[n.range()])
            .collect::<Vec<_>>();
        if previous != params {
            previous = params;
            merge_from = draft.layers.len();
        }
        let mut layer = base.clone();
        let mut notes = layer_notes.clone();
        let result = effects::apply(&mut layer, region, &mut notes).and_then(|()| {
            let items = list(one(region, "Cells")?, "Item", 512)?;
            ensure!(!items.is_empty(), "The region has no devices.");
            Ok(items)
        });
        let items = match result {
            Ok(items) => items,
            Err(e) => {
                review.shared.insert(format!("Skipped lighting · {e}"));
                continue;
            }
        };
        for item in items {
            let mut mapped = layer.clone();
            let mut item_notes = notes.clone();
            match inventory.assign(&mut mapped, item, anchor, &mut item_notes) {
                Ok(()) => {
                    let target = mapped.target.expect("only mapped regions");
                    review.outputs.entry(target).or_default().extend(item_notes);
                    add_region(&mut draft.layers, merge_from, mapped);
                }
                Err(e) => {
                    review.shared.insert(format!("Skipped lighting · {e}"));
                }
            }
        }
    }
    // Synapse 3 stores bottom-to-top layers (including folder members).
    // Leave device and region order *within* each layer untouched.
    draft.layers[first..].reverse();
    Ok(())
}

// Coalesce only disjoint selections in the very same source layer, with
// identical behavior and no intervening region for that output. Overlaps
// must still composite twice, e.g. at 50% opacity.
fn add_region(layers: &mut Vec<Layer>, first: usize, l: Layer) {
    if let Some(prev) = layers[first..]
        .iter_mut()
        .rev()
        .find(|p| p.target == l.target)
    {
        let mut same = l.clone();
        same.pixels.clone_from(&prev.pixels);
        same.mask.clone_from(&prev.mask);
        if *prev == same {
            match (&mut prev.pixels, &l.pixels) {
                (Some(a), Some(b)) if a.layout == b.layout && a.cells.is_disjoint(&b.cells) => {
                    a.cells.extend(&b.cells);
                    return;
                }
                (None, None)
                    if !prev.mask.is_empty()
                        && !l.mask.is_empty()
                        && prev.mask.is_disjoint(&l.mask) =>
                {
                    prev.mask.extend(&l.mask);
                    return;
                }
                _ => {}
            }
        }
    }
    layers.push(l);
}

fn finish(
    title: &str,
    draft: Timeline,
    positions: BTreeMap<Output, [i32; 2]>,
    notes: Notes,
) -> Entry {
    let mut entry = Entry::new(title);
    entry.notes = notes;
    let result = scene(draft, positions, &mut entry.notes);
    entry.finish(result);
    // Require a deliberate choice even for a fully mapped legacy scene.
    entry.selected = false;
    entry
}

fn entries(
    title: &str,
    draft: Timeline,
    positions: BTreeMap<Output, [i32; 2]>,
    mut review: Review,
) -> Vec<Entry> {
    if draft.layers.len() <= 32 {
        let notes = review.for_part(&draft.layers);
        return vec![finish(title, draft, positions, notes)];
    }
    // Keep each output together where possible. Oversize imports are for
    // review only and require the user to opt in to each independent part.
    review.shared.insert(SPLIT.into());
    let mut by_target = BTreeMap::<_, Vec<Layer>>::new();
    for layer in draft.layers {
        by_target
            .entry(layer.target.expect("only mapped regions"))
            .or_default()
            .push(layer);
    }
    let mut entries = Vec::new();
    for (target, layers) in by_target {
        let total = layers.len().div_ceil(32);
        for (index, part) in layers.rchunks(32).enumerate() {
            let suffix = if total > 1 {
                format!(" {}/{total}", index + 1)
            } else {
                String::new()
            };
            let device = match target {
                Output::Product(model)
                    if target.name().chars().count() + title.chars().count() + suffix.len()
                        > 45 =>
                {
                    format!("{model:04X}")
                }
                _ => target.name().to_owned(),
            };
            let stem = title
                .chars()
                .take(45 - device.chars().count() - suffix.len())
                .collect::<String>();
            entries.push(finish(
                &format!("{stem} · {device}{suffix}"),
                Timeline {
                    layers: part.to_vec(),
                    ..Default::default()
                },
                BTreeMap::new(),
                review.for_part(part),
            ));
        }
    }
    entries
}
