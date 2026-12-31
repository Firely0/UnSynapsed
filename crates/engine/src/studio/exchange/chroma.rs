//! Synapse 3 and 4 Studio exports identify a light by its visual row and column.
//! Each region can have independent colors and timing. Split only at actual
//! device or region boundaries, preserving effect order and folder visibility.
use super::*;
use crate::catalog::{PRODUCTS, Product};
use serde_json::Value;

mod editions;
mod geometry;
pub(super) mod legacy;

fn audio_gain(boost: f64) -> u16 {
    (boost * 100.).round().clamp(1., f64::from(MAX_AUDIO_GAIN)) as u16
}

fn number(v: &Value) -> Option<u32> {
    if let Some(x) = v.as_u64() {
        return u32::try_from(x).ok();
    }
    if let Some(s) = v.as_str() {
        if let Some(s) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
            return u32::from_str_radix(s, 16).ok();
        }
        return s.parse().ok();
    }
    None
}
fn rgb(v: &Value) -> Result<Rgb> {
    let n = number(v)
        .filter(|&c| c <= 0xFFFFFF)
        .context("Check the RGB color.")?;
    Ok([(n >> 16) as u8, (n >> 8) as u8, n as u8])
}

const TIDAL_SPEED: &str = "Tidal uses speed 10 for values outside 0–50.";

// Studio 4 main.0b34ec4f.js modules 2904 and 6257 normalize the Tidal
// speed and supply split and angle defaults on its JSON regions only.
// Preserve explicit zeroes and an explicit duration in a custom file.
fn tidal_speed(value: &Value, notes: &mut BTreeSet<String>) -> Result<u16> {
    const INVALID: &str = "Check the effect speed, timing, width, gain and center point.";
    let n = number(value)
        .map(f64::from)
        .or_else(|| value.as_f64())
        .context(INVALID)?;
    if !(0.0..=50.0).contains(&n) {
        notes.insert(TIDAL_SPEED.into());
        return Ok(Kind::Tidal.base_speed());
    }
    ensure!(n.fract() == 0., INVALID);
    Ok(n as u16)
}

fn effect(name: &str) -> Result<Kind> {
    Ok(match name {
        "static" => Kind::Static,
        "wave" => Kind::Wave,
        "wheel" | "colorwheel" => Kind::Wheel,
        "fire" => Kind::Fire,
        "audio" | "audiometer" => Kind::Audio,
        "spectrum" => Kind::Spectrum,
        "starlight" => Kind::Starlight,
        "breathing" => Kind::Breathing,
        "tidal" => Kind::Tidal,
        "reactive" => Kind::Reactive,
        "ripple" => Kind::Ripple,
        _ => bail!(
            "Unsupported Studio effect “{}”.",
            name.chars().take(42).collect::<String>()
        ),
    })
}
// Studio 4 uses separate mode bits for any key, selected keys and
// toggle. The cycle count is independent of the activation mode.
fn playback(
    l: &mut Layer,
    start: Option<&str>,
    end: Option<&str>,
    notes: &mut BTreeSet<String>,
) -> Result<()> {
    use trigger::{Edge, Keys, Stop};
    let stop = match end {
        None | Some("never" | "after") => Stop::End,
        Some("toggle") => Stop::Toggle,
        Some("onRelease") => Stop::Release,
        _ => bail!("Invalid lighting trigger."),
    };
    l.motion.trigger = match start {
        None | Some("auto") if stop == Stop::End => None,
        Some("random") if stop == Stop::End => {
            notes.insert(trigger::RANDOM_REVIEW.into());
            Some(Trigger::Random)
        }
        Some(name @ ("onPress" | "onSelectedKeys" | "onRelease" | "onSelectedKeysRelease")) => {
            let keys = if matches!(name, "onPress" | "onRelease") {
                Keys::Any
            } else {
                Keys::Selected
            };
            let edge = if name.ends_with("Release") {
                Edge::Release
            } else {
                Edge::Press
            };
            ensure!(
                edge != Edge::Release || stop != Stop::Release,
                "Invalid lighting trigger."
            );
            notes.insert(trigger::INPUT_REVIEW.into());
            Some(Trigger::Input { keys, edge, stop })
        }
        _ => bail!("Invalid lighting trigger."),
    };
    Ok(())
}

fn params(l: &mut Layer, p: &Value, parent: &Value, notes: &mut BTreeSet<String>) -> Result<()> {
    // Studio exports put these on the region or its containing effect.
    // A region-specific playback choice takes precedence.
    let setting = |field: &str| -> Result<Option<&str>> {
        p.get(field)
            .or_else(|| parent.get(field))
            .filter(|v| !v.is_null())
            .map(|v| v.as_str().context("Invalid lighting trigger."))
            .transpose()
    };
    let start = setting("playbackStart")?;
    let end = setting("playbackEnd")?;
    if l.kind == Kind::Reactive {
        // Synapse Studio 4 (main.0b34ec4f.js, module 6257) triggers a
        // single fade per press. Its duration is independent of the clip.
        l.motion.period = Some(
            number(&p["duration"])
                .filter(|n| super::super::REACTIVE_DURATIONS.contains(n))
                .unwrap_or(1500),
        );
        l.motion.random_color = p["randomColor"] == true;
        if !p["color"].is_null() {
            let color = rgb(&p["color"])?;
            l.stops = BTreeMap::from([(0, color), (1000, color)]);
        }
        if end == Some("toggle") || start.is_some_and(|s| s != "onPress") {
            notes.insert("Reactive fades once per press.".into());
        }
        return l.motion.validate(l.kind);
    }
    if p["randomColor"] == true {
        notes.insert("Random colors use the stored colors.".into());
    }
    if start == Some("onSelectedKeys") && end == Some("toggle") {
        l.motion.toggle_on_keys = true;
    } else {
        playback(l, start, end, notes)?;
    }
    if end == Some("after") {
        l.motion.cycles = number(p.get("cycles").unwrap_or(&parent["cycles"]))
            .filter(|c| (1..=100).contains(c))
            .context("Invalid repeat count.")? as u8;
    }
    if let Some(n) = number(&p["duration"]) {
        l.motion.period = Some(n);
    }
    let tidal = l.kind == Kind::Tidal;
    let speed = if tidal && !p["speed"].is_null() {
        Some(tidal_speed(&p["speed"], notes)?)
    } else {
        number(&p["speed"]).map(u16::try_from).transpose()?
    };
    if let Some(n) = speed {
        l.motion.speed = Some(n);
        notes.insert("Travel speed uses the local canvas scale.".into());
    } else if tidal && l.motion.period.is_none() {
        l.motion.speed = Some(Kind::Tidal.base_speed());
    }
    if let Some(n) = number(&p["width"]) {
        l.motion.width = n.try_into()?;
    }
    if let Some(n) = number(&p["pause"]) {
        l.motion.pause = n;
    }
    l.motion.split = p["split"] == true || (tidal && p["split"].is_null());
    if let Some(n) = number(&p["density"]) {
        l.motion.density = n.try_into()?;
    }
    if let Some(n) = p["angle"].as_f64() {
        l.angle = (n.round().rem_euclid(360.)) as u16;
    } else if tidal && p["angle"].is_null() {
        l.angle = 160;
    }
    if l.kind == Kind::Audio {
        if let Some(n) = p["boost"].as_f64() {
            l.motion.set_audio_gain(audio_gain(n));
        }
        if p["autoBoost"] == true || !p["decay"].is_null() {
            notes.insert("Audio Meter uses local playback levels and fixed decay.".into());
        }
    }
    if let Some(values) = p["colorStops"].as_array().filter(|v| !v.is_empty()) {
        let stops = values.iter().map(|stop| {
            let time = number(&stop["Stop"])
                .filter(|v| *v <= 100)
                .context("Invalid color stop.")? as u16;
            Ok((time, rgb(&stop["Color"])?))
        });
        palette(l, stops, notes)?;
    } else if !p["color"].is_null() {
        let a = rgb(&p["color"])?;
        let b = if p["color2"].is_null() {
            a
        } else {
            rgb(&p["color2"])?
        };
        l.stops = BTreeMap::from([(0, a), (500, b), (1000, a)]);
    } else if !l.kind.has_gradient() {
        notes.insert("Missing colors use the local effect defaults.".into());
    }
    ensure!(
        l.motion.trigger.as_ref().is_none_or(|t| t.check(l)),
        "Invalid lighting trigger."
    );
    l.motion.validate(l.kind)
}

fn palette(
    l: &mut Layer,
    values: impl ExactSizeIterator<Item = Result<(u16, Rgb)>>,
    notes: &mut BTreeSet<String>,
) -> Result<()> {
    ensure!(values.len() <= 64, "Too many color stops.");
    l.stops.clear();
    for stop in values {
        let (time, color) = stop?;
        ensure!(time <= 100, "Invalid color stop.");
        if let Some(old) = l.stops.insert(time * 10, color)
            && old != color
        {
            notes.insert("Two colors at one time use the last color.".into());
        }
    }
    let first = *l.stops.first_key_value().context("Invalid color stop.")?.1;
    let last = *l.stops.last_key_value().unwrap().1;
    l.stops.entry(0).or_insert(first);
    l.stops.entry(1000).or_insert(last);
    l.motion.palette = l.kind.has_gradient() || l.kind == Kind::Audio;
    Ok(())
}

fn pid(v: &Value) -> Option<u16> {
    number(&v["productId"]).and_then(|id| id.try_into().ok())
}
fn device<'a>(item: &Value, inventory: &'a [Value]) -> Result<(u16, &'a Value)> {
    let mut matches = inventory.iter().enumerate().filter(|(_, v)| {
        if !item["id"].is_null() && item["id"] == v["id"] {
            return true;
        }
        pid(item).is_some() && pid(item) == pid(v) && v["instanceId"] == item["instanceId"]
    });
    let (index, d) = matches
        .next()
        .context("No matching lighting device in the file.")?;
    ensure!(
        matches.next().is_none() && pid(item).is_none_or(|p| Some(p) == pid(d)),
        "Ambiguous lighting device."
    );
    Ok((index as u16, d))
}
fn map_to_layer(
    l: &mut Layer,
    key: u16,
    v: &Value,
    leds: &[Value],
    notes: &mut BTreeSet<String>,
) -> Result<geometry::Source> {
    let id = pid(v).context("Missing product ID.")?;
    let p = PRODUCTS
        .get(&id)
        .with_context(|| format!("Unknown product {id:04X}."))?;
    let model = p.model;
    ensure!(
        v["vendorId"].is_null() || number(&v["vendorId"]) == Some(0x1532),
        "No matching lighting device in the file."
    );
    let mut edition = None;
    let invalid = || format!("Studio cannot map a lighting region on {}.", p.name);
    for key in ["editionId", "editionID", "edition"] {
        if !v[key].is_null() {
            let n = number(&v[key])
                .and_then(|n| u8::try_from(n).ok())
                .with_context(invalid)?;
            ensure!(edition.replace(n).is_none_or(|old| old == n), invalid());
        }
    }
    // An omitted layout can identify a single drawing. An explicitly
    // unknown layout must never silently inherit that drawing.
    let layout = if v["layout"].is_null() {
        // The Reclusa has nine regional variants. Only one matching
        // offline selection diagram is available in the base file.
        ensure!(model != 0x02e3, invalid());
        let mut variants = layout::design::variants(model);
        variants
            .next()
            .filter(|_| variants.next().is_none())
            .map(|(id, _)| id)
    } else {
        number(&v["layout"]).and_then(|n| u8::try_from(n).ok())
    }
    .with_context(invalid)?;
    ensure!(
        crate::catalog::strips::spec(model).is_none()
            && editions::accepts(id, model, layout, edition.unwrap_or(0)),
        invalid()
    );
    let map = layout::design::find(model, layout).with_context(invalid)?;
    let mut cells = BTreeSet::new();
    ensure!(
        !leds.is_empty() && leds.len() <= 4096,
        "Choose a nonempty LED region."
    );
    for led in leds {
        let val = |s: &str| {
            number(&led[s])
                .filter(|n| *n < 256)
                .context("Invalid LED coordinates.")
        };
        cells.insert(((val("row")? << 8) | val("col")?) as u16);
    }
    bind(l, p, layout, map, cells, notes)?;
    Ok(geometry::Source::json(key, v, map, notes))
}

// Neither format may supply a hardware address or widen an invalid selection.
fn bind(
    l: &mut Layer,
    p: &Product,
    id: u8,
    map: &layout::Layout,
    mut cells: BTreeSet<u16>,
    notes: &mut BTreeSet<String>,
) -> Result<()> {
    let target = Output::model(p.model);
    // These JIS layouts list the upper half of Enter at 2,14 without a
    // key, region or selectable shape. Its sole LED is the one assigned
    // to the selectable Enter key at 3,15. Keep that one owner even if
    // a file lists the two halves, or lists only the upper one.
    if matches!(p.model, 0x021e | 0x0221 | 0x025d) && id == 12 && cells.remove(&0x20e) {
        cells.insert(0x30f);
    }
    if p.model == 0x02f4 {
        // No selector above Delete on this keyboard. The ISO drawings
        // select the apostrophe at 2,11 and name its scan at 2,12.
        cells.remove(&0xf);
        if matches!(id, 3 | 4 | 6) && cells.remove(&0x20c) {
            cells.insert(0x20b);
        }
    }
    ensure!(
        cells.iter().all(|id| map.cells.iter().any(|c| c.id == *id)),
        "{} contains a light outside layout {id}.",
        p.name
    );
    let all = map.all();
    cells.retain(|id| all.contains(id));
    ensure!(!cells.is_empty(), "No visible LEDs in the region.");
    l.target = Some(target);
    if map.preview_only()
        || map.frames
            && matches!(target, Output::Product(_))
            && !(l.kind == Kind::Reactive && cells == all)
    {
        l.pixels = Some(layout::Selection { layout: id, cells });
    } else if cells != all {
        let ids = map
            .visible()
            .filter(|c| cells.contains(&c.id))
            .map(|c| c.region)
            .collect::<BTreeSet<_>>();
        ensure!(
            !ids.contains(&0)
                && map
                    .visible()
                    .all(|c| cells.contains(&c.id) == ids.contains(&c.region)),
            "{} supports only whole zones for this effect.",
            p.name
        );
        l.mask = ids;
    }
    if !map.individual_lights()
        && !matches!(
            l.kind,
            Kind::Static | Kind::Breathing | Kind::Spectrum | Kind::Audio
        )
    {
        notes.insert(format!("{} plays this effect per lighting zone.", p.name));
    }
    Ok(())
}
fn contents(s: &Value) -> Result<&[Value]> {
    s.as_array()
        .map(Vec::as_slice)
        .context("Missing lighting list.")
}

struct Reader<'a> {
    devices: &'a [Value],
    draft: Timeline,
    drawings: Vec<(geometry::Source, Option<[i32; 2]>)>,
    notes: &'a mut BTreeSet<String>,
    budget: usize,
}
impl Reader<'_> {
    fn layer(&mut self, v: &Value, folder: Option<&Folder>) -> Result<()> {
        let kind = effect(v["name"].as_str().context("Missing effect name.")?)?;
        let title = v["title"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| kind.label());
        let regions = contents(&v["regions"])?;
        ensure!(!regions.is_empty(), "No assigned lights in this layer.");
        for r in regions {
            let devices = contents(&r["devices"])?;
            ensure!(!devices.is_empty(), "The region has no devices.");
            for item in devices {
                self.budget = self
                    .budget
                    .checked_sub(1)
                    .context("Too many lighting regions.")?;
                let result = (|| -> Result<()> {
                    let (key, d) = device(item, self.devices)?;
                    let mut l = Layer::new(kind, self.draft.length);
                    l.folder = folder.cloned();
                    l.name = title.chars().filter(|c| !c.is_control()).take(48).collect();
                    l.visible = v["visible"] != false;
                    params(&mut l, &r["params"], &v["params"], self.notes)?;
                    let drawing =
                        map_to_layer(&mut l, key, d, contents(&item["leds"])?, self.notes)?;
                    if l.motion.toggle_on_keys && !l.can_toggle_keys() {
                        // Keep the trigger unresolved. A non-key destination
                        // needs an explicit source before playback.
                        l.motion.toggle_on_keys = false;
                        playback(&mut l, Some("onSelectedKeys"), Some("toggle"), self.notes)?;
                    }
                    l.reverse = r["params"]
                        .get("counterclockwise")
                        .unwrap_or(&v["params"]["counterclockwise"])
                        == true;
                    let point = if kind.has_center() {
                        geometry::center(&r["params"], &v["params"], self.notes)
                    } else {
                        None
                    };
                    self.drawings.push((drawing, point));
                    self.draft.layers.push(l);
                    Ok(())
                })();
                if let Err(e) = result {
                    self.notes.insert(format!(
                        "Skipped {}. {e:#}",
                        title.chars().take(48).collect::<String>()
                    ));
                }
            }
        }
        Ok(())
    }
    fn finish(mut self, profile: &Value) -> Result<Timeline> {
        let layers = contents(&profile["layers"])?;
        ensure!(
            layers.len() <= 256 && self.devices.len() <= 512,
            "Too many layers or devices."
        );
        for v in layers {
            if v["type"] == "group" || v["layers"].is_array() {
                let title = v["title"]
                    .as_str()
                    .map(str::trim)
                    .filter(|v| !v.is_empty())
                    .unwrap_or("Group");
                let folder = Folder {
                    name: self
                        .draft
                        .free_name(&title.chars().take(48).collect::<String>()),
                    visible: v["visible"] != false,
                };
                let children = contents(&v["layers"])?;
                ensure!(children.len() <= 256, "Too many grouped layers.");
                for child in children {
                    if let Err(e) = self.layer(child, Some(&folder)) {
                        self.notes.insert(format!("Skipped a layer. {e:#}"));
                    }
                }
            } else if let Err(e) = self.layer(v, None) {
                self.notes.insert(format!("Skipped a layer. {e:#}"));
            }
        }
        let mut room = geometry::Room::default();
        let mut seen = BTreeMap::new();
        let mut positions = BTreeMap::new();
        for (l, &(drawing, point)) in self.draft.layers.iter().zip(&self.drawings) {
            let target = l.target.expect("only mapped regions");
            if seen
                .insert(target, drawing.key)
                .is_some_and(|k| k != drawing.key)
            {
                room.active = true;
                self.notes
                    .insert("Instances of the same model share a lighting output.".into());
            }
            room.device(drawing);
            if let Some(origin) = drawing.origin {
                positions.insert(target, origin);
                if let Some(point) = point {
                    room.anchor(point)
                }
            }
        }
        for (l, (drawing, point)) in self.draft.layers.iter_mut().zip(self.drawings) {
            room.assign(l, drawing, point, self.notes);
        }
        if room.active {
            positions.clear();
        }
        scene(self.draft, positions, self.notes)
    }
}

const LONG_CLIP: &str = "Studio loops after 3600 seconds. Longer effects restart early.";

fn scene(
    mut draft: Timeline,
    positions: BTreeMap<Output, [i32; 2]>,
    notes: &mut BTreeSet<String>,
) -> Result<Timeline> {
    geometry::collapse(&mut draft);
    let layers = &mut draft.layers;
    ensure!(!layers.is_empty(), "No compatible layers in this timeline.");
    ensure!(
        layers.len() <= 32,
        "This scene expands to more than 32 device layers."
    );
    if positions.len() > 1 {
        let mut center = [0; 2];
        let mut scale = 1000;
        for axis in 0..2 {
            let a = positions.values().map(|v| v[axis]);
            let (min, max) = (a.clone().min().unwrap(), a.max().unwrap());
            center[axis] = (min + max) / 2;
            scale = scale.max((max - min + 1) / 2);
        }
        draft.positions = positions
            .into_iter()
            .map(|(target, p)| {
                (
                    target,
                    std::array::from_fn(|i| ((p[i] - center[i]) * 1000 / scale) as i16),
                )
            })
            .collect();
    }
    let duration = layers
        .iter()
        .map(|l| (l.period() + l.motion.pause) * u32::from(l.motion.cycles.max(1)))
        .max()
        .unwrap();
    if duration > MAX_LENGTH {
        notes.insert(LONG_CLIP.into());
    }
    draft.length = duration.clamp(100, MAX_LENGTH);
    for l in layers {
        // Keep even a single finite cycle at its original duration when
        // another region extends the scene. Continuous clips can stretch.
        if l.end != draft.length
            && l.motion.cycles != 0
            && l.motion.period.is_none()
            && l.motion.speed.is_none()
        {
            l.motion.period = Some(l.period());
        }
        l.end = draft.length;
    }
    Ok(draft)
}

pub(super) fn parse(bytes: &[u8]) -> Result<Vec<Entry>> {
    let input: Value = serde_json::from_slice(bytes)?;
    let profiles = contents(&input["profiles"])?;
    ensure!(
        (1..=256).contains(&profiles.len()),
        "Choose a file with 1 to 256 lighting profiles."
    );
    Ok(profiles
        .iter()
        .map(|p| {
            let mut entry = Entry::new(p["title"].as_str().unwrap_or("Timeline"));
            let result = contents(&p["devices"]).and_then(|devices| {
                Reader {
                    devices,
                    draft: Timeline {
                        layers: Vec::new(),
                        ..Timeline::default()
                    },
                    drawings: Vec::new(),
                    notes: &mut entry.notes,
                    budget: 1024,
                }
                .finish(p)
            });
            entry.finish(result);
            entry
        })
        .collect())
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn fixture() -> Value {
        json!({
            "profiles":[{
                "title":"Night",
                "devices":[{"id":"a","productId":619,"layout":1,"instanceId":0}],
                "layers":[{"type":"group","visible":true,"title":"Keys","layers":[
                    {"name":"static","title":"Movement","regions":[{"params":{"color":65280},
                     "devices":[{"id":"a","leds":[{"row":0,"col":0}]}]}]}
                ]}]
            }]
        })
    }
    #[test]
    fn finite_json_cycles_extend_the_scene_and_only_warn_when_truncated() {
        let mut file = fixture();
        let cell = layout::find(619, 1).unwrap().visible().next().unwrap();
        let layer = &mut file["profiles"][0]["layers"][0]["layers"][0];
        layer["name"] = json!("breathing");
        layer["regions"][0]["devices"][0]["leds"][0] = json!({"row":cell.id/256,"col":cell.id%256});
        for (duration, cycles, length, warning) in [
            (500_000, 4, 2_000_000, false),
            (3_600_000, 1, MAX_LENGTH, false),
            (3_600_000, 100, MAX_LENGTH, true),
        ] {
            file["profiles"][0]["layers"][0]["layers"][0]["regions"][0]["params"] = json!({
                "color":0x123456,"duration":duration,"playbackEnd":"after","cycles":cycles
            });
            let row = parse(file.to_string().as_bytes()).unwrap().remove(0);
            assert_eq!(row.notes.contains(LONG_CLIP), warning);
            let t = row.data.unwrap();
            assert_eq!(t.length, length);
            assert_eq!(t.layers[0].period(), duration);
            assert!(t.layers[0].progress(length - 1).is_some());
        }
    }

    #[test]
    fn a_single_implicit_cycle_ends_before_a_longer_region() {
        let mut file = fixture();
        let layer = &mut file["profiles"][0]["layers"][0]["layers"][0];
        layer["name"] = json!("breathing");
        let mut cells = layout::find(619, 1).unwrap().visible();
        let mut region = |params: Value| {
            let cell = cells.next().unwrap();
            json!({"params":params,"devices":[{"id":"a","leds":[{
                "row":cell.id/256,"col":cell.id%256
            }]}]})
        };
        layer["regions"] = json!([
            region(json!({"color":0x00ff00,"playbackEnd":"after","cycles":1})),
            region(json!({"color":0xff0000,"duration":9000})),
            region(json!({"color":0x0000ff,"playbackEnd":"never"}))
        ]);
        let t = parse(file.to_string().as_bytes())
            .unwrap()
            .remove(0)
            .data
            .unwrap();
        assert_eq!(t.length, 9000);
        assert_eq!(t.layers.len(), 3);
        let once = t.layers.iter().find(|l| l.motion.cycles == 1).unwrap();
        let implicit = Timeline::default().length;
        assert_eq!(once.period(), implicit);
        assert!(once.progress(implicit - 1).is_some());
        assert!(once.progress(implicit).is_none());
        assert!(
            t.layers
                .iter()
                .filter(|l| l.motion.cycles == 0)
                .all(|l| l.period() == 9000)
        );
    }

    #[test]
    fn import_uses_local_visual_ids_and_rgb_and_preserves_group_names() {
        let mut file = fixture();
        let ix = layout::find(619, 1).unwrap().visible().nth(10).unwrap().id;
        file["profiles"][0]["layers"][0]["layers"][0]["regions"][0]["devices"][0]["leds"][0] =
            json!({"row":ix/256,"col":ix%256,"DevicePos":[92,26]});
        let entries = parse(file.to_string().as_bytes()).unwrap();
        let e = &entries[0];
        assert!(e.selected, "{:?}", e.notes);
        let l = &e.data.as_ref().unwrap().layers[0];
        assert_eq!(l.name, "Movement");
        assert_eq!(l.gradient(0), [0, 255, 0]);
        assert_eq!(l.folder.as_ref().unwrap().name, "Keys");
        assert_eq!(l.pixels.as_ref().unwrap().cells, BTreeSet::from([ix]));
    }
    #[test]
    fn audio_meter_import_keeps_boost_and_warns_about_automatic_adjustments() -> Result<()> {
        for (boost, gain) in [(1.25, 125), (4., 400), (8., 800), (9., MAX_AUDIO_GAIN)] {
            let mut file = fixture();
            let id = layout::find(619, 1).unwrap().visible().next().unwrap().id;
            let layer = &mut file["profiles"][0]["layers"][0]["layers"][0];
            layer["name"] = json!("audiometer");
            layer["regions"][0]["devices"][0]["leds"][0] = json!({"row":id/256,"col":id%256});
            layer["regions"][0]["params"] =
                json!({"color":0x112233,"boost":boost,"autoBoost":true,"decay":3});
            let entries = parse(file.to_string().as_bytes())?;
            let layer = &entries[0].data.as_ref().unwrap().layers[0];
            assert_eq!(layer.kind, Kind::Audio);
            assert_eq!(layer.motion.audio_gain(), gain);
            assert!(
                entries[0]
                    .notes
                    .contains("Audio Meter uses local playback levels and fixed decay.")
            );
        }
        Ok(())
    }
    fn tidal(p: Value) -> Entry {
        let mut file = fixture();
        let id = layout::find(619, 1).unwrap().visible().next().unwrap().id;
        let layer = &mut file["profiles"][0]["layers"][0]["layers"][0];
        layer["name"] = json!("tidal");
        layer["regions"][0]["devices"][0]["leds"][0] = json!({"row":id/256,"col":id%256});
        layer["regions"][0]["params"] = p;
        parse(file.to_string().as_bytes()).unwrap().remove(0)
    }

    #[test]
    fn studio_json_still_imports_tidal_with_its_two_colors() {
        let row = tidal(json!({"color":0x112233,"color2":0x446688,"speed":10}));
        let layer = &row.data.as_ref().unwrap().layers[0];
        assert_eq!(layer.kind, Kind::Tidal);
        assert_eq!(layer.gradient(0), [17, 34, 51]);
        assert_eq!(layer.gradient(500), [68, 102, 136]);
        assert_eq!(layer.angle, 160);
        assert!(layer.motion.split);
        assert_eq!(layer.period(), 4000);
    }

    #[test]
    fn tidal_preserves_zero_values_and_reports_out_of_range_speed_before_selection() {
        for (speed, expected, corrected) in [
            (json!(0), 0, false),
            (json!(50), 50, false),
            (json!("15"), 15, false),
            (json!(null), 10, false),
            (json!(-1), 10, true),
            (json!(51), 10, true),
            (json!(65536), 10, true),
        ] {
            let row = tidal(
                json!({"color":0x112233,"color2":0x446688,"speed":speed,"angle":0,"split":false}),
            );
            let layer = &row.data.as_ref().unwrap().layers[0];
            assert_eq!(layer.motion.speed, Some(expected));
            assert!(!layer.motion.split);
            assert_eq!(layer.angle, 0);
            assert_eq!(row.notes.contains(TIDAL_SPEED), corrected);
            assert!(!corrected || !row.selected);
        }
        for speed in [json!({"value":40}), json!("bad"), json!(12.5)] {
            let row = tidal(json!({"speed":speed,"color":0x00FF00}));
            assert!(row.data.is_none() && !row.selected);
        }
    }

    #[test]
    fn tidal_keeps_custom_duration_trigger_and_direction_and_reviews_random_colors() {
        let row = tidal(json!({
            "color":0x00FF00,"color2":0x0000FF,"randomColor":true,"duration":570,
            "counterclockwise":true,"playbackStart":"random","playbackEnd":"after","cycles":3
        }));
        assert!(!row.selected);
        assert!(row.notes.contains(trigger::RANDOM_REVIEW));
        assert!(row.notes.contains("Random colors use the stored colors."));
        let timeline = row.data.unwrap();
        let l = &timeline.layers[0];
        assert!(l.reverse && l.motion.split);
        assert_eq!(l.motion.trigger, Some(Trigger::Random));
        assert_eq!(l.motion.speed, None);
        assert_eq!(l.period(), 570);
        assert_eq!(timeline.length, 1710);
        assert_eq!(l.gradient(0), [0, 255, 0]);
        assert_eq!(l.gradient(500), [0, 0, 255]);
        assert!(l.progress(1709).is_some());
        assert!(l.progress(1710).is_none());
    }

    #[test]
    fn json_retains_a_preview_selection_but_never_resolves_it_as_a_live_map() {
        let mut file = fixture();
        file["profiles"][0]["devices"][0]["productId"] = json!(545);
        file["profiles"][0]["layers"][0]["layers"][0]["regions"][0]["devices"][0]["leds"][0] =
            json!({"row":0,"col":1});
        let row = &parse(file.to_string().as_bytes()).unwrap()[0];
        assert!(!row.selected && row.notes.iter().any(|n| n.ends_with(PREVIEW)));
        let l = &row.data.as_ref().unwrap().layers[0];
        assert!(l.preview_only());
        assert_eq!(l.pixels.as_ref().unwrap().cells, [1].into());
        for (key, value) in [
            ("editionId", json!(42)),
            ("edition", json!(999)),
            ("vendorId", json!(42)),
            ("layout", json!("unknown")),
        ] {
            let mut invalid = file.clone();
            invalid["profiles"][0]["devices"][0][key] = value;
            let row = &parse(invalid.to_string().as_bytes()).unwrap()[0];
            assert!(row.data.is_none() && !row.selected, "{key}");
        }
    }

    #[test]
    fn regional_enter_and_apostrophe_aliases_never_remap_adjacent_layouts() {
        for (pid, id, col, expected) in [
            (0x021e, 1, 14, 0x20e),
            (0x021e, 12, 14, 0x30f),
            (0x02f4, 1, 12, 0x20c),
            (0x02f4, 3, 12, 0x20b),
            (0x02f5, 4, 12, 0x20b),
            (0x02f4, 12, 12, 0x20c),
            (0x02e4, 3, 12, 0x20c),
        ] {
            let mut file = fixture();
            let device = &mut file["profiles"][0]["devices"][0];
            device["productId"] = json!(pid);
            device["layout"] = json!(id);
            file["profiles"][0]["layers"][0]["layers"][0]["regions"][0]["devices"][0]["leds"][0] =
                json!({"row":2,"col":col,"DevicePos":[4,4]});
            let entry = parse(file.to_string().as_bytes()).unwrap().remove(0);
            let t = entry.data.unwrap();
            assert_eq!(
                t.layers[0].pixels.as_ref().unwrap().cells,
                [expected].into()
            );
        }
    }

    #[test]
    fn preview_maps_retain_the_exact_visual_id_in_both_generations_of_studio() {
        for pid in layout::design::models() {
            for (id, map) in layout::design::variants(pid).filter(|(_, m)| m.preview_only()) {
                let edition = if pid == 0x0209 && id >= 16 { 130 } else { 0 };
                let mut file = fixture();
                let v = &mut file["profiles"][0]["devices"][0];
                v["productId"] = json!(pid);
                v["layout"] = json!(id);
                v["editionId"] = json!(edition);
                let cell = map.visible().last().unwrap();
                let ix = cell.id;
                file["profiles"][0]["layers"][0]["layers"][0]["regions"][0]["devices"][0]["leds"]
                    [0] = json!({"row":ix/256,"col":ix%256, "DevicePos":[1,3]});
                let row = &parse(file.to_string().as_bytes()).unwrap()[0];
                assert!(
                    !row.selected && row.notes.iter().any(|n| n.ends_with(PREVIEW)),
                    "{pid:04X}.{id}: {:?}",
                    row.notes
                );
                if !layout::design::preview_only(pid) {
                    assert!(
                        row.notes
                            .contains(&format!("{} ({id}){PREVIEW}", PRODUCTS[&pid].name))
                    );
                }
                let t = row.data.as_ref().unwrap();
                let l = &t.layers[0];
                assert!(l.preview_only() && cell.leds.is_empty());
                assert_eq!(l.pixels.as_ref().unwrap().cells, [ix].into());
                assert_eq!(t.pixel(0, cell.region, map, cell, 0.).unwrap(), [0, 255, 0]);
                if let Some(other) = map.visible().find(|c| c.id != ix) {
                    assert_eq!(t.pixel(0, other.region, map, other, 0.).unwrap(), [0; 3]);
                }
                assert!(layout::find(pid, id).is_none());
            }
        }
    }

    #[test]
    fn a_single_reclusa_preview_never_guesses_an_omitted_regional_layout() {
        let mut file = fixture();
        file["profiles"][0]["devices"][0]["productId"] = json!(0x02e3);
        for (id, accepted) in [(Value::Null, false), (json!(3), false), (json!(1), true)] {
            file["profiles"][0]["devices"][0]["layout"] = id;
            let entry = parse(file.to_string().as_bytes()).unwrap().remove(0);
            assert!(!entry.selected);
            assert_eq!(entry.data.is_some(), accepted);
        }
    }

    #[test]
    fn imported_editions_do_not_cross_product_or_connection_boundaries() {
        for (pid, id, edition, expected) in [
            (0x0203, 1, 1, true),
            (0x0203, 7, 3, true),
            (0x0203, 7, 1, false),
            (0x0209, 18, 130, true),
            (0x0209, 18, 0, false),
            (0x0211, 1, 0, false),
            (0x0211, 1, 1, false),
            (0x0211, 7, 1, true),
            (0x0216, 6, 129, true),
            (0x0216, 6, 130, false),
            (0x0228, 2, 128, true),
            (0x0228, 4, 129, true),
            (0x0228, 4, 130, false),
            (0x0239, 1, 128, true),
            (0x0239, 3, 128, false),
            (0x024e, 1, 131, false),
            (0x024e, 1, 133, true),
            (0x024e, 5, 129, false),
            (0x024e, 5, 134, false),
            (0x024e, 12, 129, true),
            (0x025d, 12, 0, true),
            (0x025d, 12, 128, false),
            (0x02e0, 12, 0, false),
            (0x02e1, 12, 0, true),
            (0x0562, 0, 138, true),
            (0x0562, 0, 136, false),
            (0x056c, 0, 128, true),
            (0x02e3, 1, 0, true),
            (0x02e3, 1, 128, false),
            (0x02e3, 3, 0, false),
            (0x0574, 0, 0, true),
            (0x0574, 0, 128, true),
            (0x0574, 0, 129, true),
            (0x0574, 0, 130, false),
            (0x0574, 0, 131, true),
            (0x0588, 0, 129, true),
            (0x0589, 0, 129, false),
            (0x1012, 0, 0, false),
            (0x1013, 0, 133, true),
            (0x1013, 0, 134, false),
        ] {
            assert_eq!(
                editions::accepts(pid, PRODUCTS[&pid].model, id, edition),
                expected,
                "{pid:04X}/{edition}.{id}"
            );
        }
    }

    #[test]
    fn each_start_and_stop_keeps_its_scope_or_requires_review() {
        use trigger::{Edge, Keys, Stop};
        let mut file = fixture();
        let cell = layout::find(619, 1)
            .unwrap()
            .visible()
            .find(|c| c.key == Some(4))
            .unwrap();
        let layer = &mut file["profiles"][0]["layers"][0]["layers"][0];
        layer["name"] = json!("breathing");
        layer["regions"][0]["devices"][0]["leds"][0] = json!({"row":cell.id/256,"col":cell.id%256});
        let mut import = |start: &str, end: &str| {
            file["profiles"][0]["layers"][0]["layers"][0]["regions"][0]["params"] = json!({
                "color":0x445566,"playbackStart":start,"playbackEnd":end,"cycles":3
            });
            parse(file.to_string().as_bytes()).unwrap().remove(0)
        };
        for (start, keys, edge) in [
            ("onPress", Keys::Any, Edge::Press),
            ("onSelectedKeys", Keys::Selected, Edge::Press),
            ("onRelease", Keys::Any, Edge::Release),
            ("onSelectedKeysRelease", Keys::Selected, Edge::Release),
        ] {
            for (end, stop, cycles) in [
                ("never", Stop::End, 0),
                ("after", Stop::End, 3),
                ("toggle", Stop::Toggle, 0),
                ("onRelease", Stop::Release, 0),
            ] {
                let row = import(start, end);
                if stop == Stop::Release && edge == Edge::Release {
                    assert!(row.data.is_none());
                    continue;
                }
                let t = row.data.unwrap();
                let layer = &t.layers[0];
                assert_eq!(layer.motion.cycles, cycles);
                if start == "onSelectedKeys" && end == "toggle" {
                    assert!(layer.motion.toggle_on_keys);
                    continue;
                }
                assert!(!row.selected && row.notes.contains(trigger::INPUT_REVIEW));
                assert_eq!(
                    layer.motion.trigger,
                    Some(Trigger::Input {
                        keys: keys.clone(),
                        edge,
                        stop
                    })
                );
                assert_eq!(
                    layer.trigger_keys().unwrap().2.len() == 1,
                    keys == Keys::Selected
                );
                assert_eq!(
                    t.pixel(1200, 5, layout::find(619, 1).unwrap(), cell, 0.)
                        .unwrap(),
                    [0; 3]
                );
            }
        }
        assert_eq!(
            import("auto", "never").data.unwrap().layers[0]
                .motion
                .trigger,
            None
        );
        let random = import("random", "never");
        assert!(random.notes.contains(trigger::RANDOM_REVIEW));
        assert_eq!(
            random.data.unwrap().layers[0].motion.trigger,
            Some(Trigger::Random)
        );
        assert!(import("other", "never").data.is_none());
        assert!(import("onPress", "other").data.is_none());
    }

    #[test]
    fn huntsman_wave_keeps_selected_caps_lock_toggle_and_restarts_from_off() -> Result<()> {
        let mut file = fixture();
        let map = layout::find(0x26c, 1).unwrap();
        let key = map.visible().find(|c| c.key == Some(0x39)).unwrap();
        file["profiles"][0]["devices"][0]["productId"] = json!(0x26c);
        let l = &mut file["profiles"][0]["layers"][0]["layers"][0];
        l["name"] = json!("wave");
        l["regions"][0]["params"] = json!({
            "playbackStart":"onSelectedKeys", "playbackEnd":"toggle",
            "colorStops":[{"Stop":0,"Color":0x00ff00},{"Stop":100,"Color":0xff0000}]
        });
        l["regions"][0]["devices"][0]["leds"][0] = json!({"row":key.id/256,"col":key.id%256});
        let entries = parse(file.to_string().as_bytes())?;
        let e = &entries[0];
        assert!(e.selected && e.notes.is_empty(), "{:?}", e.notes);
        let timeline = e.data.as_ref().unwrap();
        assert_eq!(timeline.level, 35);
        assert!(timeline.layers[0].motion.toggle_on_keys);
        let mut backup = Backup::new(BTreeMap::from([("Night".into(), timeline.clone())]))?;
        assert_eq!(backup.version, 3);
        let parsed = super::super::parse(&serde_json::to_vec(&backup)?, true, &mut {
            16 * 1024 * 1024
        })?;
        assert_eq!(parsed[0].data.as_ref(), Some(timeline));
        backup.version = 2;
        assert!(backup.into_timelines().is_err());
        assert!(timeline.reactive());
        assert_eq!(
            timeline.layers[0].pixels.as_ref().unwrap().cells,
            BTreeSet::from([key.id])
        );
        let round: Timeline = serde_json::from_slice(&serde_json::to_vec(timeline)?)?;
        assert_eq!(timeline, &round);
        assert!(!crate::studio::Program::Layers(round).startup_safe(Output::Product(0x26c)));
        let color = |cell, state| {
            timeline.pixel_with_keys(
                2000,
                5,
                map,
                cell,
                0.,
                crate::studio::KeyFrame {
                    press: None,
                    elapsed: Some(&[state]),
                },
            )
        };
        assert_eq!(color(key, None)?, [0; 3]);
        assert_ne!(color(key, Some(0))?, [0; 3]);
        assert_eq!(color(key, Some(0))?, color(key, Some(timeline.length))?);
        let other = map.visible().find(|c| c.key == Some(4)).unwrap();
        assert_eq!(color(other, Some(0))?, [0; 3]);

        // Effect-wide options also occur in exports. Never make "any key"
        // listen globally when the user only selected one LED.
        let l = &mut file["profiles"][0]["layers"][0]["layers"][0];
        l["params"] = l["regions"][0]["params"].take();
        l["regions"][0]["params"] = json!({"color":0xff0000});
        assert!(
            parse(file.to_string().as_bytes())?[0]
                .data
                .as_ref()
                .unwrap()
                .layers[0]
                .motion
                .toggle_on_keys
        );
        file["profiles"][0]["layers"][0]["layers"][0]["regions"][0]["params"]["playbackStart"] =
            json!("onPress");
        let fallback = parse(file.to_string().as_bytes())?;
        assert!(
            !fallback[0].data.as_ref().unwrap().layers[0]
                .motion
                .toggle_on_keys
        );
        assert!(!fallback[0].notes.is_empty());
        Ok(())
    }

    #[test]
    fn reactive_import_preserves_the_trigger_color_duration_and_selected_key() {
        let mut file = fixture();
        let key = layout::find(619, 1)
            .unwrap()
            .visible()
            .find(|c| c.key.is_some())
            .unwrap()
            .id;
        let layer = &mut file["profiles"][0]["layers"][0]["layers"][0];
        layer["name"] = json!("reactive");
        layer["regions"][0]["params"] = json!({
            "color": 0x123456, "duration": 500, "playbackStart": "onPress",
            "playbackEnd":"after", "cycles":1, "randomColor":true,
        });
        layer["regions"][0]["devices"][0]["leds"][0] = json!({"row":key / 256, "col":key % 256});
        let entries = parse(file.to_string().as_bytes()).unwrap();
        let e = &entries[0];
        assert!(e.selected && e.notes.is_empty(), "{:?}", e.notes);
        let l = &e.data.as_ref().unwrap().layers[0];
        assert_eq!(l.kind, Kind::Reactive);
        assert!(l.motion.random_color);
        assert_eq!(l.motion.period, Some(500));
        assert_eq!(l.gradient(0), [0x12, 0x34, 0x56]);
        assert_eq!(l.pixels.as_ref().unwrap().cells, BTreeSet::from([key]));
    }
    #[test]
    fn wrong_layout_and_unknown_effect_do_not_silently_expand_to_every_light() {
        for (field, value) in [("layout", json!(999)), ("productId", json!(65280))] {
            let mut file = fixture();
            file["profiles"][0]["devices"][0][field] = value;
            assert!(
                parse(file.to_string().as_bytes()).unwrap()[0]
                    .data
                    .is_none()
            );
        }
        let mut file = fixture();
        file["profiles"][0]["layers"][0]["layers"][0]["name"] = json!("chroma-generate");
        let e = &parse(file.to_string().as_bytes()).unwrap()[0];
        assert!(e.data.is_none() && !e.selected && !e.notes.is_empty());
    }
}
