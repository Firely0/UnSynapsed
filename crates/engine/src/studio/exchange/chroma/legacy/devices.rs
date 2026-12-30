//! Synapse 3 visual selections are relative to their declared device or
//! region. Resolve each one against the catalog before adding any layer.
use super::*;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Device {
    model: u16,
    layout: u8,
    edition: u8,
    region: Option<u32>,
}

impl Device {
    fn read(node: Xml<'_>) -> Result<Self> {
        ensure!(
            field::<u16>(node, "Vendor_ID")? == Some(0x1532),
            "No matching lighting device in the file."
        );
        let pid = field::<u16>(node, "Product_ID")?.context("Missing product ID.")?;
        let product = PRODUCTS
            .get(&pid)
            .with_context(|| format!("Unknown product {pid:04X}."))?;
        let model = product.model;
        let layout = field(node, "Layout")?.unwrap_or(0);
        let edition = field(node, "Edition_ID")?.unwrap_or(0);
        ensure!(
            editions::accepts(pid, model, layout, edition),
            "Studio cannot map a lighting region on {}.",
            product.name
        );
        Ok(Self {
            model,
            layout,
            edition,
            region: field(node, "RegionId")?,
        })
    }
}

fn key(item: Xml<'_>) -> Result<Device> {
    Device::read(one(one(item, "Key")?, "Device")?)
}

#[derive(Default)]
pub(super) struct Inventory {
    known: BTreeSet<Device>,
    ambiguous: BTreeSet<u16>,
    positions: BTreeMap<Device, [i32; 2]>,
    sources: BTreeMap<Device, geometry::Source>,
    room: geometry::Room,
}

impl Inventory {
    fn register(&mut self, device: Device) {
        // Multiple physical instances (including two connection aliases)
        // cannot be addressed independently by a model-scoped timeline.
        if self.known.iter().any(|d| {
            d.model == device.model
                && (d.layout != device.layout
                    || d.edition != device.edition
                    || d.region.is_none()
                    || device.region.is_none())
        }) || !self.known.insert(device)
        {
            self.ambiguous.insert(device.model);
        }
    }

    pub(super) fn read(root: Xml<'_>, review: &mut Review) -> Result<Self> {
        let mut inventory = Self::default();
        let declared = optional(root, "Devices")?;
        if let Some(listing) = declared {
            for device in list(listing, "Device", 512)? {
                // Unused devices are common. Report omissions only for a
                // region that references this product later.
                if let Ok(d) = Device::read(device) {
                    inventory.register(d);
                }
            }
        }
        if let Some(layout) = optional(root, "DeviceLayout")?
            && let Some(positions) = optional(layout, "DevPositions")?
        {
            for item in list(positions, "Item", 512)? {
                let Ok(d) = key(item) else { continue };
                if declared.is_none() {
                    inventory.register(d);
                }
                if !inventory.known.contains(&d) {
                    continue;
                }
                let notes = review.outputs.entry(Output::model(d.model)).or_default();
                let Ok((xy, angle)) = position(item) else {
                    notes.insert("Invalid Studio device position".into());
                    continue;
                };
                if let Some(map) = layout::design::find(d.model, d.layout) {
                    let turn = geometry::turn(angle, notes);
                    let source =
                        geometry::Source::new(inventory.sources.len() as u16, Some(xy), map, turn);
                    inventory.sources.insert(d, source);
                    inventory.room.device(source);
                }
                if inventory.positions.insert(d, xy).is_some() {
                    inventory.ambiguous.insert(d.model);
                }
            }
        }
        // Include off-device centers before converting the first layer.
        // A single scale preserves relative positions on every output.
        if !inventory.sources.is_empty() {
            for layer in list(one(root, "EffectLayers")?, "EffectLayer", 256)? {
                if matches!(text(layer, "Effect"), Ok(Some("wheel" | "colorwheel")))
                    && let Ok(regions) = one(layer, "Regions")
                    && let Some(first) = regions.children().find(|n| n.has_tag_name("EffectRegion"))
                    && let Some(point) = center(first)
                {
                    inventory.room.anchor(point);
                }
            }
        }
        Ok(inventory)
    }

    pub(super) fn positions(&self, layers: &[Layer]) -> BTreeMap<Output, [i32; 2]> {
        if self.room.active {
            return BTreeMap::new();
        }
        // A single output can have separately positioned halves (speakers).
        let mut bounds = BTreeMap::new();
        for (&device, &xy) in &self.positions {
            let target = Output::model(device.model);
            if !layers.iter().any(|l| l.target == Some(target)) {
                continue;
            }
            let (a, b) = bounds.entry(target).or_insert((xy, xy));
            for i in 0..2 {
                a[i] = a[i].min(xy[i]);
                b[i] = b[i].max(xy[i]);
            }
        }
        bounds
            .into_iter()
            .map(|(target, (a, b))| (target, std::array::from_fn(|i| (a[i] + b[i]) / 2)))
            .collect()
    }

    pub(super) fn assign(
        &self,
        layer: &mut Layer,
        item: Xml<'_>,
        point: Option<[i32; 2]>,
        notes: &mut Notes,
    ) -> Result<()> {
        let d = key(item)?;
        ensure!(
            !self.ambiguous.contains(&d.model),
            "Ambiguous lighting device."
        );
        ensure!(
            self.known.contains(&d),
            "No matching lighting device in the file."
        );
        let p = PRODUCTS
            .get(&d.model)
            .context("No matching lighting device in the file.")?;
        let map = layout::design::find(d.model, d.layout)
            .with_context(|| format!("{} layout {} is unavailable.", p.name, d.layout))?;
        let values = one(one(item, "Value")?, "ArrayOfDeviceCell")?;
        let mut cells = BTreeSet::new();
        for cell in list(values, "DeviceCell", 4096)? {
            let row = field::<u8>(cell, "Row")?.context("Invalid LED coordinates.")?;
            let mut column = field::<u8>(cell, "Col")?.context("Invalid LED coordinates.")?;
            // The Studio migration shifts the Firefly V2 Pro's 1-based
            // columns and reconciles the two left Shift positions below.
            if d.model == 0x0c08 {
                column = column.checked_sub(1).context("Invalid LED coordinates.")?;
            }
            cells.insert(u16::from_be_bytes([row, column]));
        }
        ensure!(!cells.is_empty(), "Choose a nonempty LED region.");
        ensure!(
            crate::catalog::strips::spec(d.model).is_none() && d.region.is_none_or(|id| id <= 255),
            "Studio cannot map a lighting region on {}.",
            p.name
        );
        if let Some(id) = d.region {
            cells = complete_zone(map, id, cells).with_context(|| {
                format!("{} supports only whole zones for this effect.", p.name)
            })?;
        } else if p.family == "Keyboard" {
            for (from, to) in [(0x400, 0x401), (0x401, 0x400)] {
                if cells.contains(&from)
                    && !cells.contains(&to)
                    && !map.visible().any(|c| c.id == from)
                    && map.visible().any(|c| c.id == to && c.key == Some(0xe1))
                {
                    cells.remove(&from);
                    cells.insert(to);
                    break;
                }
            }
        }
        if layer.kind == Kind::Reactive {
            ensure!(
                matches!(p.family, "Mouse" | "Keyboard" | "Keypad" | "Laptop"),
                "Reactive needs a compatible mouse or keyboard"
            );
        }
        bind(layer, p, d.layout, map, cells, notes)?;
        if let Some(&source) = self.sources.get(&d) {
            self.room.assign(layer, source, point, notes);
        } else if point.is_some() {
            notes.insert(geometry::CENTER_NOTE.into());
        }
        Ok(())
    }

    fn keyed(&self, l: &Layer, target: Output) -> bool {
        let Output::Product(id) = target else {
            return false;
        };
        if !matches!(PRODUCTS[&id].family, "Keyboard" | "Keypad") {
            return false;
        }
        self.known
            .iter()
            .filter(|d| d.model == id)
            .filter_map(|d| layout::design::find(id, d.layout))
            .any(|map| {
                map.individual_lights()
                    && map.visible().any(|cell| {
                        cell.key
                            .is_some_and(crate::catalog::onboard::output::supports)
                            && l.pixels.as_ref().is_none_or(|s| s.cells.contains(&cell.id))
                    })
            })
    }

    // Like scenes::reactive, allow a standalone firmware fade or a layer
    // over mapped keys. A mouse-only Reactive overlay would prevent the
    // remaining effects for that output from starting.
    pub(super) fn check_reactive(&self, layers: &mut Vec<Layer>, notes: &mut Notes) {
        let mut count = BTreeMap::new();
        for layer in layers.iter().filter(|l| l.enabled()) {
            *count.entry(layer.target).or_insert(0) += 1;
        }
        layers.retain(|l| {
            if l.kind != Kind::Reactive || !l.enabled() {
                return true;
            }
            let native = count[&l.target] == 1
                && l.pixels.is_none()
                && !l.motion.random_color
                && l.opacity == 100;
            let target = l.target.expect("only mapped regions");
            let keyed = self.keyed(l, target);
            if !native && !keyed {
                notes.insert(format!(
                    "Skipped {}. Layered Reactive needs a per-key lighting layout",
                    target.name()
                ));
            }
            native || keyed
        });
    }
}

fn position(item: Xml<'_>) -> Result<([i32; 2], f64)> {
    let pos = one(one(item, "Value")?, "DevPos")?;
    let axis = |key| -> Result<i32> {
        // The Studio grid uses 40 canvas units per Synapse 3 coordinate.
        let value = field::<f64>(pos, key)?.unwrap_or(0.);
        ensure!((-2500.0..=2500.0).contains(&value), BAD_PROFILE);
        Ok((value * 40.).round() as i32)
    };
    let angle = field::<f64>(pos, "Angle")?.unwrap_or(0.);
    ensure!(angle.is_finite(), BAD_PROFILE);
    Ok(([axis("X")?, axis("Y")?], angle))
}

// Separately positioned regions can reuse the same local rows and columns.
// For example both Nommo rings start at local column zero. Accept a region
// only if it identifies a real catalog zone and its entire shape matches.
// High-bit strip instance IDs are not zones or hardware addresses.
fn complete_zone(map: &layout::Layout, id: u32, cells: BTreeSet<u16>) -> Option<BTreeSet<u16>> {
    let zone = u8::try_from(id).ok().filter(|&n| n != 0)?;
    let target = map
        .visible()
        .filter(|c| c.region == zone)
        .map(|c| c.id)
        .collect::<BTreeSet<_>>();
    if target != cells {
        let row = target.first()? & 0xff00;
        let col = target.iter().map(|id| id & 0xff).min()?;
        if !target.iter().map(|id| id - row - col).eq(cells) {
            return None;
        }
    }
    Some(target)
}
