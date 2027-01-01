//! Chroma 2.5 volatile frame output. Do not use the frame command as an
//! effect on a saved profile. It requires the live all-regions selector,
//! ownership of every region, and a validated device-specific layout.
use super::*;
use crate::catalog::legacy_matrix;
use crate::studio::{
    Timeline,
    layout::{self, Cell, Layout},
};

mod blackwidow;
mod hdk;

pub(super) const CUSTOM: Value = Value::Effect(8, [0; 3]);

/// A zone can still play quick effects when per-LED playback is unavailable.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FrameIssue {
    UnknownLayout,
    ZonesOnly,
    NoCustomFrame,
    Unverified,
    OtherRegions,
    NotRgb,
    Dimensions([u8; 2]),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Coverage {
    Full,
    Hdk([u8; 4]),
    // Preserve the observed edition across preflight and periodic checks,
    // including transitions between two editions with the same omissions.
    EliteSingleMedia(u8),
    V3WithoutMedia(u8),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Map {
    pub(super) id: u8,
    pub(super) frames: Result<Coverage, FrameIssue>,
    pub(super) ports: Option<strips::Ports>,
}
fn edition(l: &mut Link, model: u16, tx: u8) -> Option<(u8, u8)> {
    if layout::find(model, 0).is_some() {
        return Some((0, 0));
    }
    // Protocol 2.5 Get Edition Information. Only use a known layout.
    let data = l.request(tx, 0, 0x86, 3, &[]).ok()?;
    let &[id, edition, ..] = data.as_slice() else {
        return None;
    };
    let id = id & 0x7f;
    let id = if id == 0 { 1 } else { id };
    if !supports_edition(l.pid, model, id, edition) {
        return None;
    }
    layout::find(model, id).map(|_| (id, edition))
}

pub(super) fn media_editions(model: u16) -> bool {
    matches!(model, 0x0228 | 0x024e)
}

pub(crate) fn supports_edition(pid: u16, model: u16, id: u8, edition: u8) -> bool {
    // Synapse keys its LED tables by product, edition and regional layout.
    // Some layouts exist only on a particular edition. Other editions reuse
    // a layout number with different LED or key addresses. In those cases
    // keep quick effects available but never stream an unverified map.
    if media_editions(model) {
        if pid != model {
            return false;
        }
        if blackwidow::reduced(pid, id, edition).is_some() {
            return true;
        }
    }
    match (model, id) {
        (elite_lighting::PID, _) => pid == model && id == 0 && edition == 0,
        (0x05b6, _) => pid == model && id == 0 && matches!(edition, 0 | 128 | 129),
        (0x059f | wired::MAKO_X | 0x05b9, _) => pid == model && id == 0 && edition == 0,
        (0x1013, 0) => pid == model && matches!(edition, 0 | 128..=133),
        (0x1013, _) => false,
        // On the Ornata Chroma a single Enter key owns both halves of
        // the JIS outline. The V2 also aliases two selectable keys, the
        // Yen and Media 4 keys, so it has no verified JIS frame map.
        (0x021e, 12) => pid == model && edition == 0,
        (0x025d, 12) => false,
        (0x021e, 1) => matches!(edition, 0 | 128 | 129),
        (0x025d, 1) => matches!(edition, 0 | 128),
        (0x021e | 0x025d, _) => edition == 0 && layout::find(model, id).is_some(),
        // The embedded products are 02E4 and 0573 respectively. No
        // matching child map has been verified for these parent products.
        (0x02e3 | 0x0574, _) => false,
        // The Reclusa Mini has separate USB and receiver definitions.
        // The BLE definition explicitly disables Studio.
        (0x02f4, _) => {
            matches!(pid, 0x02f4 | 0x02f5)
                && edition == 0
                && matches!(id, 1 | 3 | 4 | 6 | 8 | 9 | 12)
        }
        (0x0257, 18) => edition == 129,
        (0x0293, 16..=18) | (0x02b1, 2 | 10 | 16 | 18) => edition == 128,
        (0x0298, 5) => matches!((pid, edition), (0x0296, 128 | 130) | (0x0298, 128)),
        _ if edition == 0 => true,
        (0x0228, 4 | 10 | 15..=18) => edition == 128,
        (0x024e, 1 | 7 | 8 | 9 | 11 | 12 | 19) => edition == 134,
        (0x0228, 2 | 5 | 8 | 9 | 11)
        | (0x024e, 5)
        | (0x026c, 8)
        | (0x0295, 16)
        | (0x02b0, 4 | 6..=9) => false,
        _ => true,
    }
}

pub(super) fn probe(l: &mut Link, zones: &BTreeMap<u8, Region>) -> Option<Map> {
    let model = PRODUCTS.get(&l.pid)?.model;
    layout::variants(model).next()?;
    let tx = zones.values().next()?.tx;
    if model == 0x02f4
        && (!matches!((l.pid, tx), (0x02f4, 0x1f) | (0x02f5, 0x9f))
            || l.io.paired_receiver().is_some())
    {
        return None;
    }
    let (id, variant) = edition(l, model, tx)?;
    let geometry = layout::find(model, id)?;
    let reduced = blackwidow::reduced(l.pid, id, variant);
    let external = strips::spec(l.pid).is_some();
    let ports = external
        .then(|| strips::Ports::read(l).ok())
        .flatten()
        .filter(|p| p.limits(l.pid).is_ok() && p.total() > 0);
    let frames = if !geometry.frames {
        Err(FrameIssue::ZonesOnly)
    } else if let Some(coverage) = reduced
        && (tx != 0x1f
            || l.io.paired_receiver().is_some()
            || !zones.keys().copied().eq([5])
            || !blackwidow::matches_map(geometry, coverage))
    {
        Err(FrameIssue::Unverified)
    } else if external
        && !ports.is_some_and(|p| {
            (0..6).all(|i| p.physical[i] == 0 || zones.contains_key(&(26 + i as u8)))
        })
    {
        Err(FrameIssue::Unverified)
    } else if zones.values().any(|z| z.tx != tx) {
        Err(FrameIssue::OtherRegions)
    } else if zones.values().any(|z| z.mask & (1 << 8) == 0) {
        Err(FrameIssue::NoCustomFrame)
    } else {
        verify(l, tx, zones, geometry, ports).map(|normal| reduced.unwrap_or(normal))
    };
    let ports = if l.pid == strips::USB {
        ports.map(strips::Ports::playback_inventory)
    } else {
        ports
    };
    Some(Map { id, frames, ports })
}

fn verify(
    l: &mut Link,
    tx: u8,
    zones: &BTreeMap<u8, Region>,
    layout: &Layout,
    inventory: Option<strips::Ports>,
) -> Result<Coverage, FrameIssue> {
    if wired::supported(l.pid) {
        let zone = wired::region(l).map_err(|_| FrameIssue::Unverified)?;
        if (layout.rows, layout.cols) != (1, wired::width(l.pid))
            || zones.len() != 1
            || zones.get(&zone.id) != Some(&zone)
        {
            return Err(FrameIssue::OtherRegions);
        }
        return Ok(Coverage::Full);
    }
    if l.pid == kitsune::PID {
        let strip = kitsune::region(l).map_err(|_| FrameIssue::Unverified)?;
        if (layout.rows, layout.cols) != (1, 32)
            || zones.len() != 1
            || zones.get(&strip.id) != Some(&strip)
        {
            return Err(FrameIssue::OtherRegions);
        }
        return Ok(Coverage::Full);
    }
    if let Some(spec) = legacy_matrix::find(l.pid) {
        let (&id, zone) = zones.first_key_value().ok_or(FrameIssue::OtherRegions)?;
        if zones.len() != 1 || (layout.rows, layout.cols) != spec.size {
            return Err(FrameIssue::OtherRegions);
        }
        let (live, size) = spec.region(l, tx).map_err(|_| FrameIssue::Unverified)?;
        let effects = effect_control(l, tx, id).map_err(|_| FrameIssue::Unverified)?;
        if live != zone.level() || zone.legacy_size != Some(size) || effects != zone.color() {
            return Err(FrameIssue::Unverified);
        }
        if size != spec.size {
            return Err(FrameIssue::Dimensions([size.1, size.0]));
        }
        return Ok(Coverage::Full);
    }
    if matches!(l.pid, 0x02f4 | 0x02f5)
        && ((layout.rows, layout.cols) != (5, 16) || zones.len() != 1 || !zones.contains_key(&5))
    {
        return Err(FrameIssue::OtherRegions);
    }
    // These captures are for the direct USB backlight.
    // A different selector or another region cannot share this map.
    if matches!(l.pid, 0x022b | 0x028d | 0x0298) {
        if tx != 0x1f || l.io.paired_receiver().is_some() {
            return Err(FrameIssue::Unverified);
        }
        if zones.len() != 1 || !zones.contains_key(&5) {
            return Err(FrameIssue::OtherRegions);
        }
    }
    let raw = l.request(tx, 15, 0x80, 80, &[]).map_err(|e| {
        if frame_debug(l.pid) {
            eprintln!("[FRAME {:04X}] 0F/80 layout GET FAILED: {e:#}", l.pid);
        }
        FrameIssue::Unverified
    })?;
    let raw = crate::catalog::region_records(&raw).map_err(|_| FrameIssue::Unverified)?;
    if l.pid == strips::HDK {
        return hdk::verify(l, tx, zones, layout, raw);
    }
    if super::super::aggregate_argb(l.pid, tx, raw) {
        // One 6 x 80 report describes the full controller, not a single
        // port. Require precisely the active ports and the same dimensions
        // as the long-frame transport before taking ownership.
        if l.io.paired_receiver().is_some() || (layout.rows, layout.cols) != (6, 80) {
            return Err(FrameIssue::Unverified);
        }
        let shared = zones.values().any(|r| r.shared_argb);
        let ports = if shared {
            inventory.ok_or(FrameIssue::Unverified)?
        } else {
            strips::Ports::read(l).map_err(|_| FrameIssue::Unverified)?
        };
        ports.limits(l.pid).map_err(|_| FrameIssue::Unverified)?;
        let active = (0..6)
            .filter(|&i| ports.length(i) > 0)
            .map(|i| 26 + i as u8)
            .collect::<Vec<_>>();
        if active.is_empty() || !zones.keys().copied().eq(active) {
            return Err(FrameIssue::OtherRegions);
        }
        if shared {
            let ids = zones.keys().copied().collect::<Vec<_>>();
            let mask = shared_argb_effect_mask(l, tx, &ids).map_err(|_| FrameIssue::Unverified)?;
            if !zones.values().all(|r| r.shared_argb && r.mask == mask) {
                return Err(FrameIssue::Unverified);
            }
        } else {
            for (&id, region) in zones {
                if effect_control(l, tx, id).map_err(|_| FrameIssue::Unverified)? != region.color()
                {
                    return Err(FrameIssue::Unverified);
                }
            }
        }
        return Ok(Coverage::Full);
    }
    if zones.values().any(|r| r.shared_argb) || zones.is_empty() || raw.len() != zones.len() * 5 {
        return Err(FrameIssue::OtherRegions);
    }
    let mut seen = std::collections::BTreeSet::new();
    for r in raw.chunks_exact(5) {
        let id = r[0];
        if !seen.insert(id) || !zones.contains_key(&id) {
            return Err(FrameIssue::OtherRegions);
        }
        if r[2] != 3 {
            return Err(FrameIssue::NotRgb);
        }
        if zones.len() == 1 {
            // The 029F capture reports the keyboard as rows then columns.
            // Compare against the selected edition's DeviceMaxRow/Col,
            // never its visual bounds. For example, 0228 draws seven rows
            // but sends six. Neither reply order changes LED addresses.
            let keyboard = id == 5
                && (PRODUCTS[&l.pid].family == "Keyboard" || l.pid == 0x022b)
                && layout.rows > 1;
            let dimensions = [r[3], r[4]];
            // The wired DeathStalker V2 Pro TKL reported a full-size
            // region. Accept that record only. Its actual row packets
            // still end at column 16, as in the 0298 LED table.
            let captured = l.pid == 0x0298
                && r == [5, 0x19, 3, 6, 22]
                && (layout.rows, layout.cols) == (6, 17);
            // A real BlackWidow V4 Tenkeyless has room for 22 columns, like
            // the full-size models. Its LED table ends at column 18.
            let captured = captured
                || (direct_blackwidow_tkl(l)
                    && id == 5
                    && dimensions == [6, 22]
                    && (layout.rows, layout.cols) == (6, 18));
            // #69: BlackWidow V4 Pro advertises 9 x 24, but its regional
            // LED tables use only rows 0..7. Never enlarge the output map.
            let captured = captured
                || (l.pid == 0x028d
                    && dimensions == [9, 24]
                    && (layout.rows, layout.cols) == (8, 24));
            if (keyboard || !dimensions.contains(&0))
                && !captured
                && dimensions != [layout.cols, layout.rows]
                && !(keyboard && dimensions == [layout.rows, layout.cols])
            {
                return Err(FrameIssue::Dimensions(dimensions));
            }
            if keyboard {
                // A running stream reuses the original quick-effect mask.
                // Check its live custom-frame claim again on each refresh.
                let live = effect_control(l, tx, id).map_err(|_| FrameIssue::Unverified)?;
                if live != zones[&id].color() {
                    return Err(FrameIssue::Unverified);
                }
            }
        }
    }
    Ok(Coverage::Full)
}

// One confirmed selector-zero transition belongs to every active port.
// Track it atomically before validating their independent brightness.
pub(super) fn confirm_shared_argb_activation(
    l: &mut Link,
    zones: &mut BTreeMap<u8, Zone>,
    ack: Result<Vec<u8>>,
) -> Result<()> {
    let r = zones.values().next().context("No ARGB ports")?.region;
    ensure!(
        zones
            .values()
            .all(|z| z.region.shared_argb && z.region.mask == r.mask),
        "Shared ARGB ownership changed"
    );
    if read_shared_argb(l, r.tx, r.mask)? != CUSTOM {
        ack?;
        bail!("ARGB controller did not confirm custom mode");
    }
    for z in zones.values_mut() {
        z.last.color = CUSTOM;
    }
    for z in zones.values() {
        ensure!(
            z.region.read(l)? == z.last,
            "ARGB brightness changed during activation"
        );
    }
    Ok(())
}

pub(super) fn zone(cell: &Cell, ids: &[u8]) -> u8 {
    if ids.contains(&cell.region) {
        cell.region
    } else if ids.contains(&5) {
        5
    } else {
        ids.first().copied().unwrap_or(0)
    }
}

// Read every region before adopting any level. An effect change still
// rejects the complete observation, and no hardware brightness is written.
pub(super) fn follow_unowned_levels(l: &mut Link, zones: &mut BTreeMap<u8, Zone>) -> Result<()> {
    let mut observed = Vec::with_capacity(zones.len());
    for (&id, z) in zones.iter() {
        let current = z.region.read(l)?;
        ensure!(
            z.unowned_level_matches(current),
            "Zone {id} changed in another controller"
        );
        observed.push((id, current));
    }
    for (id, current) in observed {
        let z = zones.get_mut(&id).unwrap();
        if frame_debug(l.pid) && z.last.level != current.level {
            eprintln!(
                "[FRAME {:04X}] zone {id:02X} hardware brightness {:?} -> {:?} (custom mode unchanged)",
                l.pid, z.last.level, current.level
            );
        }
        z.follow_level(current);
    }
    Ok(())
}

// Shared USB ARGB has one effect register, but independent brightness
// registers. Verify all of them without reading the same mode per port.
pub(super) fn verify_shared_argb_current(l: &mut Link, zones: &BTreeMap<u8, Zone>) -> Result<()> {
    let first = zones.values().next().context("No ARGB ports")?;
    let r = first.region;
    ensure!(
        l.pid == strips::USB
            && r.shared_argb
            && zones.values().all(|z| {
                z.region.shared_argb
                    && z.region.tx == r.tx
                    && z.region.mask == r.mask
                    && z.last.color == CUSTOM
            }),
        "Shared ARGB ownership changed"
    );
    for z in zones.values() {
        let actual = z.region.level().read_at(l, 0)?;
        if frame_debug(l.pid) && actual != z.last.level {
            eprintln!(
                "[FRAME {:04X}] ARGB zone {:02X} brightness actual={actual:?} expected={:?}",
                l.pid, z.region.id, z.last.level
            );
        }
        ensure!(
            actual == z.last.level,
            "Zone {} changed in another controller",
            z.region.id
        );
    }
    // Check ownership immediately before returning to the frame sender.
    let actual = read_shared_argb(l, r.tx, r.mask)?;
    if frame_debug(l.pid) && actual != CUSTOM {
        eprintln!(
            "[FRAME {:04X}] ARGB shared effect actual={actual:?} expected={CUSTOM:?}",
            l.pid
        );
    }
    ensure!(actual == CUSTOM, "Shared ARGB effect changed");
    Ok(())
}

// Pure renderer shared by the independently clocked port sender. The
// checked layout defines every LED address; do not infer new ports.
#[cfg(windows)]
pub(super) fn render_argb(t: &Timeline, layout: &Layout, ids: &[u8], ms: u32) -> Result<Vec<u8>> {
    let mut image = vec![0; layout.rows as usize * layout.cols as usize * 3];
    for cell in &layout.cells {
        let rgb = t.pixel(ms, zone(cell, ids), layout, cell, 0.)?;
        for &address in &cell.leds {
            let at =
                ((address / 128) as usize * layout.cols as usize + (address % 128) as usize) * 3;
            image
                .get_mut(at..at + 3)
                .context("Invalid ARGB LED address")?
                .copy_from_slice(&rgb);
        }
    }
    Ok(image)
}

/// A BlackWidow V4 Tenkeyless on its cable or its own receiver. It kept the old
/// picture until custom mode was selected again after the rows. Behind a
/// shared mouse dock nobody has tested it.
fn direct_blackwidow_tkl(l: &Link) -> bool {
    matches!(l.pid, 0x02d5 | 0x02d7) && l.io.paired_receiver().is_none()
}

pub(super) struct Stream {
    tx: u8,
    coverage: Coverage,
    layout: std::sync::Arc<Layout>,
    ports: Option<(strips::Ports, port::OutputPort)>,
    id: u8,
    ids: Vec<u8>,
    pub(super) reactive: Option<reactive::Input>,
    pub(super) timing: Box<cadence::Meter>,
    last: Vec<u8>,
    refresh: Option<Instant>,
    fade_at: Option<Duration>,
    // A single matrix in this bank can still share a timeline with a
    // dedicated mouse or dock driven by the other lighting controller.
    pub(super) synced: bool,
    #[cfg(windows)]
    fast: Option<port::Animation>,
}
pub(super) struct Levels {
    pub(super) override_level: Option<u8>,
    pub(super) scale: u8,
}
impl Levels {
    fn for_port(&self, saved: Value) -> Result<Value> {
        let Value::Brightness(level) = saved else {
            bail!("Expected a brightness level")
        };
        Ok(Value::Brightness(adaptive::scale(
            self.override_level.unwrap_or(level),
            self.scale,
        )))
    }
}
impl Stream {
    // Only plain volatile rows already have their own per-transfer dwell.
    // A receiver, latch command, staged image or separate output port has
    // different transport costs and keeps the normal worker pause.
    pub(super) fn direct_quick(&self, l: &Link, timeline: &Timeline) -> bool {
        let [layer] = timeline.layers.as_slice() else {
            return false;
        };
        layer.enabled()
            && layer.screen().is_none()
            && (layer.preset_rate.is_some() || layer.quick.is_some())
            && self.ports.is_none()
            && !matches!(self.coverage, Coverage::Hdk(_))
            && PRODUCTS
                .get(&l.pid)
                .is_some_and(|p| p.variant == "Main" && !p.bluetooth)
            && l.io.paired_receiver().is_none()
            && !frame_effects_only(l.pid)
            && legacy_matrix::find(l.pid).is_none()
            && legacy_matrix::staged(l.pid).is_none()
            && !direct_blackwidow_tkl(l)
    }

    pub(super) fn last_refresh(&self) -> Option<Instant> {
        self.refresh
    }

    pub(super) fn sample_ms(
        &mut self,
        link: &Link,
        t: &Timeline,
        elapsed: Duration,
        solo: bool,
    ) -> u32 {
        // The once-a-second full profile and layout check can take several
        // frames. Spread small phase corrections across the next samples of
        // generated fades only. Audio, games and authored timelines use real time.
        let at = if solo
            && !self.synced
            && self.direct_quick(link, t)
            && matches!(t.layers[0].kind, Kind::Breathing | Kind::Spectrum)
            && t.frame_interval() < crate::live_effects::FRAME
        {
            let at = fade_time(self.fade_at, elapsed, t.frame_interval());
            self.fade_at = Some(at);
            at
        } else {
            self.fade_at = None;
            elapsed
        };
        (at.as_millis() % u128::from(t.length)) as u32
    }

    // Linked software quick effects use a single verified matrix. Keep
    // its output and input handles when only animation parameters change.
    pub(super) fn matches_frame_panel(&self, panel: &Panel) -> bool {
        self.ports.is_none()
            && panel.lighting_map() == Some((self.id, true))
            && panel
                .map
                .as_ref()
                .is_some_and(|m| m.frames == Ok(self.coverage))
            && panel.zones.keys().copied().eq(self.ids.iter().copied())
            && panel.zones.values().all(|r| r.tx == self.tx)
    }

    pub(super) fn create(panel: &Panel, program: &Program) -> Result<Option<Self>> {
        let Program::Layers(t) = program else {
            return Ok(None);
        };
        let Some(id) = panel.stream_layout(t)? else {
            return Ok(None);
        };
        let mut stream = Self::open(panel, id)?;
        if t.local_reactive() {
            stream.reactive = Some(reactive::Input::open(panel, t, &stream.layout)?);
        }
        Ok(Some(stream))
    }

    pub(super) fn open(panel: &Panel, id: u8) -> Result<Self> {
        ensure!(
            panel.pid != elite_lighting::PID,
            "No Chroma discovery endpoint"
        );
        let model = PRODUCTS[&panel.pid].model;
        let layout = match panel.port_map() {
            Some(layout) => std::sync::Arc::new(layout),
            None => layout::shared(model, id).context("Missing lighting layout")?,
        };
        let coverage = panel
            .map
            .as_ref()
            .filter(|map| layout.frames && map.id == id)
            .and_then(|map| map.frames.ok())
            .context("Check the lighting layout and live frame support")?;
        let tx = panel.zones.values().next().context("No lighting zones")?.tx;
        let ports = if strips::spec(panel.pid).is_some() {
            let ports = panel
                .map
                .as_ref()
                .and_then(|m| m.ports)
                .context("Read the LED counts first")?;
            Some((ports, port::OutputPort::open(panel.pid)?))
        } else {
            None
        };
        ensure!(
            matches!(coverage, Coverage::Hdk(_)) == (panel.pid == strips::HDK),
            "Lighting layout changed"
        );
        Ok(Self {
            ports,
            coverage,
            reactive: None,
            timing: Box::default(),
            layout,
            tx,
            id,
            ids: panel.zones.keys().copied().collect(),
            last: Vec::new(),
            refresh: None,
            fade_at: None,
            synced: false,
            #[cfg(windows)]
            fast: None,
        })
    }
    pub(super) fn render(
        &mut self,
        t: &Timeline,
        ms: u32,
        peak: impl Into<crate::meter::Signal> + Copy,
    ) -> Result<Vec<u8>> {
        if let Some(input) = &mut self.reactive {
            input.sample()?;
        }
        let elapsed = self.reactive.as_ref().map(|input| input.elapsed(t.length));
        self.image(|_, cell| {
            let press = self
                .reactive
                .as_ref()
                .and_then(|input| input.press(cell.key));
            let keys = crate::studio::KeyFrame {
                press,
                elapsed: elapsed.as_ref().map(|times| times.as_slice()),
            };
            let id = if matches!(self.coverage, Coverage::Hdk(_)) && !self.ids.contains(&5) {
                26 + (cell.leds[0] / 32) as u8
            } else {
                zone(cell, &self.ids)
            };
            t.pixel_with_keys(ms, id, &self.layout, cell, peak, keys)
        })
    }
    pub(super) fn game_image(&self, frame: &crate::chroma::Frame) -> Result<Vec<u8>> {
        self.image(|i, cell| Ok(frame.cell(&self.layout, cell, i)))
    }
    fn image(&self, mut sample: impl FnMut(usize, &Cell) -> Result<[u8; 3]>) -> Result<Vec<u8>> {
        let mut image = vec![0; self.layout.rows as usize * self.layout.cols as usize * 3];
        for (i, cell) in self.layout.cells.iter().enumerate() {
            let c = sample(i, cell)?;
            let stride = if self.ports.is_some() { 128 } else { 32 };
            for &address in &cell.leds {
                let at = ((address / stride) as usize * self.layout.cols as usize
                    + (address % stride) as usize)
                    * 3;
                image[at..at + 3].copy_from_slice(&c);
            }
        }
        Ok(image)
    }
    fn activate(
        &self,
        l: &mut Link,
        key: &Profile,
        zones: &mut BTreeMap<u8, Zone>,
        staged: Option<&[u8]>,
    ) -> Result<()> {
        if staged.is_none() && zones.values().all(|z| z.last.color == CUSTOM) {
            return Ok(());
        }
        for zone in zones.values() {
            ensure!(
                zone.region.read(l)? == zone.last,
                "Lighting changed before entering Studio"
            );
        }
        key.check(l, true)?;
        // Effect 8 selects streaming on all regions. Account for a lost
        // acknowledgement or a partial transition one region at a time.
        if let Some(image) = staged {
            legacy_matrix::stage(l, self.tx, image)?;
        }
        let length = if legacy_matrix::find(l.pid).is_some() {
            12
        } else {
            6
        };
        let (ack, _, possible) =
            crate::link::track_edit(l.pid, || l.request(self.tx, 15, 2, length, &[0, 0, 8]));
        // If our SET was refused, a Custom echo belongs to another controller.
        if !possible {
            return ack.map(drop);
        }
        if zones.values().any(|z| z.region.shared_argb) {
            return confirm_shared_argb_activation(l, zones, ack);
        }
        let mut all = true;
        for z in zones.values_mut() {
            if z.region.read(l).is_ok_and(|actual| {
                actual
                    == Frame {
                        color: CUSTOM,
                        ..z.last
                    }
            }) {
                z.last.color = CUSTOM;
            } else {
                all = false
            }
        }
        if !all {
            ack?;
            bail!("This device did not confirm Studio mode on every zone.");
        }
        // The custom mode echo alone cannot acknowledge a new staged image.
        if staged.is_some() {
            ack?;
        }
        key.check(l, true)
    }
    /// Stop and join before a local control write, game takeover or rollback.
    /// A failed sender does not prevent guarded restoration of the old mode.
    pub(super) fn stop_fast(&mut self) {
        #[cfg(windows)]
        if let Some(fast) = self.fast.take() {
            drop(fast);
            // The background sender owns the last image, not this cache.
            self.last.clear();
            self.refresh = None;
        }
    }

    #[cfg(windows)]
    pub(super) fn fast_active(&self) -> bool {
        self.fast.is_some()
    }

    #[cfg(windows)]
    pub(super) fn fast_frame(
        &mut self,
        l: &mut Link,
        key: &Profile,
        zones: &mut BTreeMap<u8, Zone>,
        timing: (&Timeline, Instant, u8),
        level: Levels,
        full: bool,
    ) -> Result<()> {
        let (t, start, fps) = timing;
        ensure!(
            l.pid == strips::USB && self.reactive.is_none(),
            "Invalid ARGB frame stream"
        );
        let changed = zones
            .values()
            .try_fold(false, |changed, z| -> Result<bool> {
                Ok(changed || level.for_port(z.saved.level)? != z.last.level)
            })?;
        if let Some(fast) = &mut self.fast {
            fast.check().context("Independent ARGB sender stopped")?;
        }
        if changed {
            self.stop_fast();
        }
        if self.fast.is_none() {
            // This is the existing verified, synchronous activation path.
            // Do not start a second sender until custom mode is confirmed.
            let elapsed = (start.elapsed().as_millis() % u128::from(t.length.max(1))) as u32;
            let image = self.render(t, elapsed, 0.)?;
            let _ = self.update(l, key, zones, image, Some(level), full)?;
            let (ports, output) = self
                .ports
                .as_ref()
                .context("Missing ARGB frame interface")?;
            self.fast = port::Animation::launch(
                output,
                *ports,
                t.clone(),
                self.layout.clone(),
                self.ids.clone(),
                start,
                fps,
            )?;
            return Ok(());
        }
        if full
            || self
                .refresh
                .is_none_or(|at| at.elapsed() >= Duration::from_secs(1))
        {
            let check_started = Instant::now();
            // The independent interface-1 sender keeps its bounded lease
            // while interface-0 reads complete. Renew only after checking
            // every previously required ownership/layout/brightness field.
            let result = (|| {
                let regions = zones.iter().map(|(&id, z)| (id, z.region)).collect();
                ensure!(
                    probe(l, &regions)
                        == Some(Map {
                            id: self.id,
                            frames: Ok(self.coverage),
                            ports: self.ports.as_ref().map(|(p, _)| *p),
                        }),
                    "Lighting layout changed"
                );
                verify_shared_argb_current(l, zones)?;
                self.fast
                    .as_mut()
                    .context("ARGB frame worker unavailable")?
                    .renew()
                    .context("Independent ARGB sender lease renewal failed")?;
                self.refresh = Some(Instant::now());
                Ok(())
            })();
            if check_started.elapsed() >= Duration::from_millis(100) && frame_stats(l.pid) {
                eprintln!(
                    "[ARGB 0F1F checks] {:.1} ms",
                    check_started.elapsed().as_secs_f64() * 1000.
                );
            }
            if let Err(e) = &result {
                if frame_debug(l.pid) {
                    eprintln!(
                        "[FRAME {:04X}] ARGB independent verification FAILED: {e:#}",
                        l.pid
                    );
                }
                self.stop_fast();
            }
            return result;
        }
        Ok(())
    }

    pub(super) fn verify_layout(&self, l: &mut Link, zones: &BTreeMap<u8, Zone>) -> Result<()> {
        let regions = zones.iter().map(|(&id, z)| (id, z.region)).collect();
        let observed = probe(l, &regions);
        let expected = Some(Map {
            id: self.id,
            frames: Ok(self.coverage),
            ports: self.ports.as_ref().map(|(p, _)| *p),
        });
        if frame_debug(l.pid) && observed != expected {
            eprintln!(
                "[FRAME {:04X}] layout check FAILED observed={observed:?} expected={expected:?}",
                l.pid
            );
        }
        ensure!(observed == expected, "Lighting layout changed");
        Ok(())
    }

    pub(super) fn update(
        &mut self,
        l: &mut Link,
        key: &Profile,
        zones: &mut BTreeMap<u8, Zone>,
        mut image: Vec<u8>,
        level: Option<Levels>,
        full: bool,
    ) -> Result<Option<cadence::Rows>> {
        self.stop_fast();
        // Apply the observed edition after all rendering and adjustments.
        // Games and whole-board effects can color even hidden media cells.
        for &column in blackwidow::omitted(self.coverage) {
            image
                .get_mut(column * 3..column * 3 + 3)
                .context("Lighting layout changed")?
                .fill(0);
        }
        let mut sent = cadence::Rows::default();
        let staged = legacy_matrix::staged(l.pid).map(|_| image.as_slice());
        let refresh = full
            || (staged.is_some() && self.last != image)
            || self
                .refresh
                .is_none_or(|t| t.elapsed() >= Duration::from_secs(1));
        if refresh {
            let start = Instant::now();
            self.verify_layout(l, zones)?;
            sent.layout = Some(start.elapsed());
        }
        if frame_effects_only(l.pid) {
            // The brightness register on these devices belongs to
            // profile one. Apply scene and idle dimming in RGB only.
            if let Some(level) = level {
                let value = level.override_level.unwrap_or(255);
                for c in &mut image {
                    let dimmed = (u16::from(*c) * u16::from(value) + 127) / 255;
                    *c = adaptive::scale(dimmed as u8, level.scale);
                }
            }
            if refresh || self.last != image {
                if wired::supported(l.pid) {
                    wired::present(l, zones, &image)?;
                } else {
                    kitsune::present(l, zones, &image)?;
                }
                self.last = image;
                if refresh {
                    self.refresh = Some(Instant::now());
                }
            }
            return Ok(None);
        }
        // Staged keyboards check every register before staging their next
        // picture. Only an already confirmed custom mode may follow dimming.
        let follow_levels = !crate::studio::quick::handles(l.pid)
            && level
                .as_ref()
                .is_some_and(|level| level.override_level.is_none() && level.scale == 100)
            && !zones.is_empty()
            && zones.values().all(Zone::unowned_level);
        if refresh && follow_levels {
            let start = Instant::now();
            follow_unowned_levels(l, zones)?;
            sent.ownership = Some(start.elapsed());
        }
        // The Tenkeyless needs one additional mode command for each changed
        // picture. A periodic ownership check alone is not a new picture.
        let latch = direct_blackwidow_tkl(l);
        let entering = latch && zones.values().any(|z| z.last.color != CUSTOM);
        if staged.is_none() || refresh {
            self.activate(l, key, zones, staged)?;
        }
        let shared_refresh =
            refresh && l.pid == strips::USB && zones.values().any(|z| z.region.shared_argb);
        if shared_refresh {
            verify_shared_argb_current(l, zones)?;
        }
        for z in zones.values_mut() {
            let level = match &level {
                Some(level) => level.for_port(z.saved.level)?,
                None => z.last.level,
            };
            if (refresh && !shared_refresh && !follow_levels) || z.last.level != level {
                let verify =
                    (refresh && z.last.level == level && z.last.color == CUSTOM).then(Instant::now);
                let result = z.put(
                    l,
                    key,
                    Frame {
                        level,
                        color: CUSTOM,
                    },
                );
                if frame_debug(l.pid)
                    && let Err(e) = &result
                {
                    eprintln!(
                        "[FRAME {:04X}] zone {:02X} periodic level/effect check FAILED: {e:#}",
                        l.pid, z.region.id
                    );
                }
                result?;
                if let Some(start) = verify {
                    *sent.ownership.get_or_insert(Duration::ZERO) += start.elapsed();
                }
            }
        }
        if staged.is_some() {
            if refresh {
                self.last = image;
                self.refresh = Some(Instant::now());
            }
            return Ok(None);
        }
        if let Some((p, device)) = &self.ports {
            if refresh || self.last != image {
                device.send(p, &image)?;
                self.last = image;
                self.refresh = Some(Instant::now())
            }
            return Ok(None);
        }
        let stride = self.layout.cols as usize * 3;
        let mut guard = Instant::now();
        let resend = if latch { entering } else { refresh };
        for (i, row) in image.chunks_exact(stride).enumerate() {
            let start = i * stride;
            let row = match self.coverage {
                Coverage::Full | Coverage::EliteSingleMedia(_) | Coverage::V3WithoutMedia(_) => row,
                Coverage::Hdk(lengths) => &row[..3 * usize::from(lengths[i])],
            };
            if row.is_empty() || (!resend && self.last.get(start..start + row.len()) == Some(row)) {
                continue;
            }
            if guard.elapsed() >= Duration::from_millis(60) {
                key.check(l, false)?;
                guard = Instant::now();
            }
            if sent.count == 0 {
                // Rows bypass the acknowledged command path. Check at the
                // frame boundary before sending even a partial update.
                crate::catalog::mode_slider::require_windows(l)?;
            }
            let result = l.lighting_row(self.tx, i as u8, row);
            if frame_debug(l.pid)
                && let Err(e) = &result
            {
                eprintln!("[FRAME {:04X}] 0F/03 row={i} FAILED: {e:#}", l.pid);
            }
            result?;
            sent.count += 1;
        }
        if sent.count > 0 && latch {
            // Repeating the mode could take the lighting back from another
            // controller, so look right before every repeat.
            for (id, z) in zones.iter() {
                ensure!(
                    z.region.color().read_at(l, 0)? == CUSTOM,
                    "Zone {id} changed in another controller"
                );
            }
            key.check(l, false)?;
            l.show_lighting_rows(self.tx)?;
        }
        self.last = image;
        if refresh {
            self.refresh = Some(Instant::now())
        }
        Ok(Some(sent))
    }
}

fn fade_time(previous: Option<Duration>, elapsed: Duration, interval: Duration) -> Duration {
    let Some(previous) = previous else {
        return elapsed;
    };
    let late = elapsed.saturating_sub(previous + interval);
    // Follow the original clock, never accumulate more than two frames of
    // lag, and resync immediately on a restart or a long stall.
    if late > Duration::from_millis(250) {
        elapsed
    } else {
        elapsed - (late * 3 / 4).min(interval * 2)
    }
}

#[cfg(test)]
mod legacy;
#[cfg(test)]
mod tests {
    use super::*;
    fn direct_player(
        pid: u16,
        rows: u8,
        cols: u8,
    ) -> Result<(Player, Rc<RefCell<super::super::mode_tests::State>>)> {
        let (mut link, state) = super::super::mode_tests::device(pid, &[3]);
        state.borrow_mut().regions = vec![5, 1, 3, rows, cols];
        let routes = radio::Routes::new();
        let panel = Panel::capture(&mut link, &routes)?.0;
        let program = Program::Preset(Light {
            effect: 6,
            playback: crate::studio::Playback {
                fps: 30,
                ..Default::default()
            },
            ..Default::default()
        });
        let target = Output::Product(PRODUCTS[&pid].model);
        let group = Group {
            pid: 0,
            slot: 0,
            token: 1,
            targets: [(target, program.clone())].into(),
            panels: [(pid, panel.clone())].into(),
            replacing: Default::default(),
            start: Instant::now(),
        };
        let mut player = Player::prepare(link, &routes, &panel, &group, program, None)?;
        assert!(
            player
                .early_check(Instant::now() + Duration::from_millis(950), false)
                .is_none()
        );
        player.frame()?;
        Ok((player, state))
    }

    #[test]
    fn early_checks_stagger_identity_but_keep_layout_and_owner_deadlines() -> Result<()> {
        for (pid, rows, cols) in [(0x028d, 9, 24), (0x026c, 6, 22)] {
            let (mut player, _) = direct_player(pid, rows, cols)?;
            let now = Instant::now();
            let ms = Duration::from_millis;
            player.verified = now - ms(600);
            player.stream.as_mut().unwrap().refresh = Some(now - ms(570));
            assert!(player.early_check(now, false).is_some());
            player.scale = 0;
            assert!(player.early_check(now, false).is_none());
            player.scale = 100;
            player.frame()?;
            let counts = |p: &Player| p.stream.as_ref().unwrap().timing.counts().unwrap();
            let first = counts(&player);
            assert_eq!((first.profiles, first.layouts), (1, 1));
            assert!(player.early_check(Instant::now(), false).is_none());
            player.verified = now - ms(480);
            player.stream.as_mut().unwrap().refresh = Some(now - ms(1010));
            player.frame()?;
            let refreshed = counts(&player);
            assert_eq!((refreshed.profiles, refreshed.layouts), (1, 2));
            assert_eq!(refreshed.ownership, first.ownership + 1);
            player.verified = Instant::now() - ms(960);
            assert!(player.early_check(Instant::now(), false).is_some());
            // A forced or late check must still validate everything.
            player.verified -= ms(100);
            player.frame()?;
            let forced = counts(&player);
            assert_eq!((forced.profiles, forced.layouts), (2, 3));
            assert_eq!(forced.ownership, refreshed.ownership + 1);
            player.restore()?;
        }
        Ok(())
    }

    #[test]
    fn mixed_direct_streams_share_one_early_read_without_delaying_required_checks() -> Result<()> {
        let mut bank = Bank::default();
        let pro = Output::Product(0x028d);
        let other = Output::Product(0x026c);
        bank.players.insert(pro, direct_player(0x028d, 9, 24)?.0);
        bank.players.insert(other, direct_player(0x026c, 6, 22)?.0);
        let now = Instant::now();
        for (target, player) in &mut bank.players {
            player.verified = now - Duration::from_millis(if *target == pro { 600 } else { 560 });
            player.stream.as_mut().unwrap().refresh = Some(player.verified);
        }
        assert_eq!(bank.next_check(now), Some((pro, cadence::Check::Profile)));
        bank.tick()?;
        let profiles = |t| {
            bank.players[&t]
                .stream
                .as_ref()
                .unwrap()
                .timing
                .counts()
                .unwrap()
                .profiles
        };
        assert_eq!((profiles(pro), profiles(other)), (1, 0));
        assert_eq!(
            bank.next_check(Instant::now()),
            Some((other, cadence::Check::Profile))
        );
        bank.tick()?;
        let now = Instant::now();
        for (target, player) in &mut bank.players {
            player.stream.as_mut().unwrap().refresh =
                Some(now - Duration::from_millis(if *target == pro { 930 } else { 960 }));
        }
        assert_eq!(bank.next_check(now), Some((other, cadence::Check::Layout)));
        for player in bank.players.values_mut() {
            player.verified = now - Duration::from_secs(1);
        }
        assert!(bank.next_check(now).is_none());
        bank.tick()?;
        for player in bank.players.values() {
            let counts = player.stream.as_ref().unwrap().timing.counts().unwrap();
            assert_eq!((counts.profiles, counts.layouts), (2, 2));
        }
        Ok(())
    }

    #[test]
    fn stale_identity_layout_mode_or_effect_stops_a_staggered_stream_before_rows() -> Result<()> {
        for change in 0..4 {
            let (mut player, state) = direct_player(0x028d, 9, 24)?;
            let age = Duration::from_millis(580);
            player.verified = Instant::now() - age;
            player.stream.as_mut().unwrap().refresh = Some(player.verified);
            if change == 0 {
                state.borrow_mut().identity += 1;
            } else {
                player.frame()?;
                player.stream.as_mut().unwrap().refresh =
                    Some(Instant::now() - Duration::from_secs(1));
                let mut state = state.borrow_mut();
                match change {
                    1 => state.regions = vec![5, 1, 3, 6, 22],
                    2 => state.mode = vec![0, 1],
                    _ => state.custom_echo = Some(vec![0, 5, 1, 0, 0, 1, 10, 11, 12]),
                }
            }
            let verified = state.borrow().writes.len();
            assert!(player.frame().is_err(), "{change}");
            assert_eq!(verified, state.borrow().writes.len(), "{change}");
        }
        Ok(())
    }

    #[test]
    fn generated_fades_ease_a_slow_check_and_return_to_the_same_clock() {
        let ms = Duration::from_millis;
        let frame = ms(34);
        assert_eq!(fade_time(None, ms(100), frame), ms(100));
        let mut at = fade_time(Some(ms(100)), ms(134), frame);
        assert_eq!(at, ms(134));
        at = fade_time(Some(at), ms(236), frame);
        assert_eq!(at, ms(185));
        for i in 1..=24 {
            let elapsed = ms(236 + i * 34);
            let next = fade_time(Some(at), elapsed, frame);
            assert!((at + frame..=elapsed).contains(&next));
            assert!(elapsed - next <= frame * 2);
            at = next;
        }
        assert!(ms(1052) - at < ms(1));
        assert_eq!(fade_time(Some(at), ms(1), frame), ms(1));
        assert_eq!(fade_time(Some(at), ms(5500), frame), ms(5500));
    }

    #[test]
    fn blackwidow_v4_tkl_shows_each_changed_frame_and_yields_to_another_controller() -> Result<()> {
        const CUSTOM_MODE: [u8; 8] = [15, 2, 0, 0, 8, 0, 0, 0];
        let (mut player, state) = super::super::mode_tests::keyboard_player(0x02d7, 6, 22, 0x62)?;
        player.frame()?;
        {
            let writes = &state.borrow().writes;
            assert_eq!(writes[0], CUSTOM_MODE);
            assert_eq!(writes.last().unwrap(), &CUSTOM_MODE);
            assert_eq!(writes.iter().filter(|w| **w == CUSTOM_MODE).count(), 2);
            // The reported grid is wider than the rows this model takes.
            let rows: Vec<_> = writes.iter().filter(|w| w[1] == 3).collect();
            assert_eq!(rows.len(), 6);
            assert!(rows.iter().all(|w| w[6] == 17 && w.len() == 7 + 18 * 3));
        }
        // An unchanged picture sends nothing, a changed row is shown.
        let before = state.borrow().writes.len();
        player.frame()?;
        assert_eq!(state.borrow().writes.len(), before);
        let edit = |player: &mut Player, rgb| {
            let Program::Layers(t) = &mut player.program else {
                unreachable!()
            };
            t.layers[0].stops.insert(0, rgb);
        };
        edit(&mut player, [1, 2, 3]);
        player.frame()?;
        {
            let writes = &state.borrow().writes[before..];
            assert_eq!(writes.len(), 2);
            assert_eq!((writes[0][1], writes[0][4]), (3, 3));
            assert_eq!(writes[1], CUSTOM_MODE);
        }
        // Another controller changed the zone since the last full check.
        state.borrow_mut().custom_echo = Some(vec![0, 5, 1, 0, 0, 1, 10, 11, 12]);
        let before = state.borrow().writes.len();
        edit(&mut player, [4, 5, 6]);
        assert!(player.frame().is_err());
        let counts = player.stream.as_ref().unwrap().timing.counts().unwrap();
        // Never count a partial image or a row rejected at the latch.
        assert_eq!((counts.submitted, counts.skipped, counts.rows), (2, 1, 7));
        let writes = &state.borrow().writes[before..];
        assert_eq!(writes.len(), 1);
        assert_eq!((writes[0][1], writes[0][4]), (3, 3));
        Ok(())
    }
    #[test]
    fn blackwidow_v4_tkl_rechecks_idle_frames_without_reselecting_the_mode() -> Result<()> {
        for pid in [0x02d5, 0x02d7] {
            let (mut player, state) = super::super::mode_tests::keyboard_player(pid, 6, 22, 0x62)?;
            player.frame()?;
            let before = state.borrow().writes.len();
            // Simulate both periodic layout checks, without a wall-clock sleep.
            let elapsed = Instant::now() - Duration::from_secs(2);
            player.verified = elapsed;
            player.stream.as_mut().unwrap().refresh = Some(elapsed);
            player.frame()?;
            assert_eq!(state.borrow().writes.len(), before, "idle {pid:04X}");

            // Ownership must still be checked before any future changes.
            state.borrow_mut().custom_echo = Some(vec![0, 5, 1, 0, 0, 1, 10, 11, 12]);
            player.verified = elapsed;
            assert!(player.frame().is_err());
            assert_eq!(state.borrow().writes.len(), before);
        }
        Ok(())
    }

    #[test]
    fn blackwidow_v4_tkl_restores_its_effect_after_repeated_frames() -> Result<()> {
        let (mut player, state) = super::super::mode_tests::keyboard_player(0x02d7, 6, 22, 0x62)?;
        player.frame()?;
        player.restore()?;
        let writes = &state.borrow().writes;
        assert_eq!(
            writes[writes.len() - 2],
            [15, 2, 0, 5, 1, 0, 0, 1, 0, 255, 0]
        );
        assert_eq!(writes.last().unwrap(), &[15, 4, 0, 5, 127]);
        Ok(())
    }
    use crate::{
        link::Transport,
        studio::{Layer, layout::Selection},
    };
    use std::{cell::RefCell, rc::Rc};
    #[derive(Default)]
    struct State {
        hdk: Option<[u8; 4]>,
        mismatch: bool,
        custom_only: bool,
        partial: bool,
        external: bool,
        second: bool,
        levels: BTreeMap<u8, u8>,
        effects: BTreeMap<u8, Vec<u8>>,
        writes: Vec<Vec<u8>>,
    }
    struct Simulator {
        request: [u8; 90],
        state: Rc<RefCell<State>>,
    }
    impl Transport for Simulator {
        fn send(&mut self, b: &[u8; 90]) -> Result<()> {
            assert_eq!(b[1], 31);
            self.request = *b;
            if b[7] >= 128 {
                return Ok(());
            }
            assert_eq!(b[6], 15);
            assert_eq!(b[8], 0, "live frame output must never select a flash slot");
            let mut s = self.state.borrow_mut();
            let value = &b[8..8 + b[5] as usize];
            s.writes.push(b[6..8 + b[5] as usize].into());
            match (b[7], value) {
                (2, [0, 0, 8, 0, 0, 0]) => {
                    s.effects.insert(5, vec![0, 5, 8, 0, 0, 0]);
                    if s.second && !s.partial {
                        s.effects.insert(10, vec![0, 10, 8, 0, 0, 0]);
                    }
                }
                (2, [0, id, 1 | 3, ..]) => {
                    s.effects.insert(*id, value.into());
                }
                (4, [0, id, n]) => {
                    s.levels.insert(*id, *n);
                }
                (3, [0, 0, row, 0, end, ..]) if s.hdk.is_some() => {
                    assert!(*row < 4);
                    assert_eq!(s.hdk.unwrap()[*row as usize], end + 1);
                    assert_eq!(b[5], 5 + 3 * (end + 1));
                }
                (3, [0, 0, 0, 0, 18, ..]) => assert_eq!(b[5], 62),
                _ => panic!("unexpected command {value:?}"),
            }
            Ok(())
        }
        fn recv(&mut self) -> Result<[u8; 90]> {
            let mut b = self.request;
            let s = self.state.borrow();
            let z = b[9];
            let value = match (b[6], b[7]) {
                (0, 0xb5) => {
                    assert_eq!((b[5], b[8]), (5, 1));
                    let mut values = vec![1];
                    values.extend(s.hdk.unwrap());
                    values
                }
                (15, 0x80) if s.hdk.is_some() => vec![5, 10, 3, 4, 16],
                (15, 0x80) => {
                    let mut v = vec![5, 10, 3, if s.mismatch { 18 } else { 19 }, 1];
                    if s.second {
                        v.extend_from_slice(&[10, 10, 3, 1, 1]);
                    }
                    v
                }
                (15, 0x81) if s.custom_only => vec![b[8], 3, 8],
                (15, 0x81) => vec![b[8], 0, 1, 3, 8],
                (15, 0x82) if s.external => vec![0, z, 3, 0, 0, 0],
                (15, 0x82) => s
                    .effects
                    .get(&z)
                    .cloned()
                    .unwrap_or_else(|| vec![0, z, 1, 0, 0, 1, 255, 0, 0]),
                (15, 0x84) => vec![0, z, s.levels.get(&z).copied().unwrap_or(131)],
                (15, 2 | 4) => vec![],
                _ => panic!("unexpected read {:?}", &b[5..12]),
            };
            b[0] = 2;
            b[5] = value.len() as u8;
            b[8..8 + value.len()].copy_from_slice(&value);
            b[88] = b[2..88].iter().fold(0, |v, x| v ^ x);
            Ok(b)
        }
    }
    fn simulated_link(state: &Rc<RefCell<State>>) -> Link {
        Link {
            pid: if state.borrow().hdk.is_some() {
                strips::HDK
            } else {
                0xc04
            },
            io: Box::new(Simulator {
                request: [0; 90],
                state: state.clone(),
            }),
        }
    }
    fn start(state: &Rc<RefCell<State>>) -> Result<Player> {
        let mut l = simulated_link(state);
        let routes = radio::Routes::new();
        let panel = Panel::capture(&mut l, &routes)?.0;
        let mut over = Layer::new(Kind::Static, 4000);
        over.target = Some(Output::Product(l.pid));
        let layout = layout::find(l.pid, 0).unwrap();
        let id = layout.visible().next().unwrap().id;
        over.pixels = Some(Selection {
            layout: 0,
            cells: [id].into(),
        });
        over.stops.insert(0, [0, 255, 0]);
        let mut base = Layer::new(Kind::Static, 4000);
        base.stops.insert(0, [0, 0, 255]);
        let program = Program::Layers(Timeline {
            level: 10,
            layers: vec![over, base],
            ..Default::default()
        });
        let group = Group {
            pid: 0,
            slot: 0,
            token: 1,
            targets: Default::default(),
            panels: Default::default(),
            start: Instant::now(),
            replacing: Default::default(),
        };
        Player::prepare(l, &routes, &panel, &group, program, None)
    }
    #[test]
    fn independent_effects_keep_all_original_levels_including_off() -> Result<()> {
        let levels = Levels {
            override_level: None,
            scale: 100,
        };
        let values = [0, 1, 25, 127, 254, 255].map(Value::Brightness);
        for v in values {
            assert_eq!(levels.for_port(v)?, v);
        }
        let dim = Levels {
            override_level: None,
            scale: 50,
        };
        assert_eq!(dim.for_port(Value::Brightness(152))?, Value::Brightness(76));
        assert_eq!(dim.for_port(Value::Brightness(0))?, Value::Brightness(0));
        Ok(())
    }
    #[test]
    fn chroma_can_use_verified_stream_without_static_support_and_leaves_off_devices_alone()
    -> Result<()> {
        for level in [0, 131] {
            let state = Rc::new(RefCell::new(State {
                custom_only: true,
                levels: [(5, level)].into(),
                effects: [(5, vec![0, 5, 3, 0, 0, 0])].into(),
                ..Default::default()
            }));
            let mut link = simulated_link(&state);
            let routes = radio::Routes::new();
            let panel = Panel::capture(&mut link, &routes)?.0;
            let (program, group) = super::super::game::initial(link.pid);
            assert!(!panel.supports(&program));
            let mut player = Player::prepare(link, &routes, &panel, &group, program, None)?;
            let paint = crate::chroma::fixture(
                crate::chroma::Kind::Mousepad,
                serde_json::json!({"effect":"CHROMA_STATIC","param":{"color":0x123456}}),
            );
            let attached = player.attach_game(&panel, &paint);
            if level == 0 {
                assert!(attached.is_err() && state.borrow().writes.is_empty());
            } else {
                attached?;
                player.frame()?;
                assert_eq!(state.borrow().effects[&5][2], 8);
                player.restore()?;
                assert_eq!(state.borrow().effects[&5][2], 3);
                assert_eq!(state.borrow().levels[&5], level);
            }
        }
        Ok(())
    }
    fn start_game(state: &Rc<RefCell<State>>) -> Result<(Player, Panel)> {
        let routes = radio::Routes::new();
        let mut link = simulated_link(state);
        let pid = link.pid;
        let panel = Panel::capture(&mut link, &routes)?.0;
        let (program, group) = super::super::game::initial(pid);
        let mut player = Player::prepare(link, &routes, &panel, &group, program, None)?;
        let paint = crate::chroma::fixture(
            crate::chroma::Kind::Mousepad,
            serde_json::json!({"effect":"CHROMA_STATIC","param":{"color":1234}}),
        );
        player.attach_game(&panel, &paint)?;
        player.frame()?;
        assert_eq!(state.borrow().effects[&5][2], 8);
        Ok((player, panel))
    }
    #[test]
    fn chroma_studio_probe_checks_the_live_game_without_writes() -> Result<()> {
        let state = Rc::new(RefCell::new(State::default()));
        let routes = radio::Routes::new();
        let (mut player, panel) = start_game(&state)?;
        let pid = player.link.pid;
        let writes = state.borrow().writes.len();
        // Custom mode is still rejected without an owner.
        assert!(Panel::capture(&mut player.link, &routes).is_err());
        let mut bank = Bank::default();
        bank.players.insert(Output::Product(pid), player);
        assert_eq!(bank.probe(pid, &routes)?, panel);
        assert!(bank.probe(pid, &[(pid, 0xf1)].into()).is_err());
        state.borrow_mut().levels.insert(5, 120);
        assert!(bank.probe(pid, &routes).is_err());
        state.borrow_mut().levels.remove(&5);
        state.borrow_mut().external = true;
        assert!(bank.probe(pid, &routes).is_err());
        assert_eq!(state.borrow().writes.len(), writes);
        assert!(bank.tokens().next().is_none());
        state.borrow_mut().external = false;
        bank.end_games(&Default::default())?;
        assert_eq!(state.borrow().effects[&5], [0, 5, 1, 0, 0, 1, 255, 0, 0]);
        Ok(())
    }
    #[test]
    fn chroma_tracks_hardware_dimming_and_restores_only_the_original_effect() -> Result<()> {
        let state = Rc::new(RefCell::new(State {
            levels: [(5, 19)].into(),
            ..Default::default()
        }));
        let (mut player, _) = start_game(&state)?;
        state.borrow_mut().levels.insert(5, 38);
        player.verified = Instant::now() - Duration::from_secs(2);
        player.frame()?;
        assert_eq!(player.zones[&5].saved.level, Value::Brightness(38));
        assert_eq!(player.zones[&5].last.level, Value::Brightness(38));
        let mut bank = Bank::default();
        bank.players
            .insert(Output::Product(player.link.pid), player);
        // Stop while dimmed to zero, before the next refresh.
        state.borrow_mut().levels.insert(5, 0);
        bank.end_games(&Default::default())?;
        let s = state.borrow();
        assert_eq!(s.levels[&5], 0);
        assert_eq!(s.effects[&5], [0, 5, 1, 0, 0, 1, 255, 0, 0]);
        assert!(s.writes.iter().all(|w| w[1] != 4));
        Ok(())
    }
    #[test]
    fn chroma_dimming_never_excuses_a_changed_layout_or_foreign_effect() -> Result<()> {
        for mismatch in [false, true] {
            let state = Rc::new(RefCell::new(State::default()));
            let (player, _) = start_game(&state)?;
            let writes = state.borrow().writes.len();
            state.borrow_mut().levels.insert(5, 38);
            state.borrow_mut().mismatch = mismatch;
            state.borrow_mut().external = !mismatch;
            assert!(player.restore().is_err());
            assert_eq!(state.borrow().writes.len(), writes);
        }
        Ok(())
    }
    #[test]
    fn chroma_inherits_only_unscaled_quick_frame_brightness_ownership() -> Result<()> {
        for (quick, scale) in [(true, 100), (true, 50), (false, 100)] {
            // 26 is the timeline's explicit 10% level. Matching it by
            // coincidence does not make that brightness register unowned.
            let state = Rc::new(RefCell::new(State {
                levels: [(5, 26)].into(),
                ..Default::default()
            }));
            let mut player = start(&state)?;
            if quick && let Program::Layers(t) = &mut player.program {
                t.layers[0].quick = Some(crate::studio::quick::Live::default());
            }
            player.scale = scale;
            player.frame()?;
            let pid = player.link.pid;
            let output = Output::Product(pid);
            let mut bank = Bank::default();
            bank.players.insert(output, player);
            let paint = crate::chroma::fixture(
                crate::chroma::Kind::Mousepad,
                serde_json::json!({"effect":"CHROMA_STATIC","param":{"color":1234}}),
            );
            bank.game(pid, &paint, true, &radio::Routes::new())?;
            bank.tick()?;
            let writes = state.borrow().writes.len();
            state.borrow_mut().levels.insert(5, 38);
            bank.players.get_mut(&output).unwrap().verified =
                Instant::now() - Duration::from_secs(2);
            if quick && scale == 100 {
                bank.tick()?;
                bank.end_games(&Default::default())?;
                assert_eq!(bank.tokens().collect::<Vec<_>>(), vec![(output, 1)]);
                bank.stop(None, None, None)?;
                assert_eq!(state.borrow().effects[&5][2], 1);
                assert!(state.borrow().writes.iter().all(|w| w[1] != 4));
            } else {
                assert!(bank.tick().is_err());
                assert_eq!(state.borrow().writes.len(), writes);
            }
            assert_eq!(state.borrow().levels[&5], 38);
        }
        Ok(())
    }
    #[test]
    fn chroma_frame_failure_releases_the_game_without_overwriting_a_foreign_effect() -> Result<()> {
        let state = Rc::new(RefCell::new(State::default()));
        let mut player = start(&state)?;
        let pid = player.link.pid;
        let out = Output::Product(pid);
        player.frame()?;
        let mut bank = Bank::default();
        bank.players.insert(out, player);
        let paint = crate::chroma::fixture(
            crate::chroma::Kind::Mousepad,
            serde_json::json!({"effect":"CHROMA_STATIC","param":{"color":1234}}),
        );
        bank.game(pid, &paint, true, &radio::Routes::new())?;
        bank.tick()?;
        assert_eq!(bank.game_owner(out), Some(paint.owner));
        let writes = state.borrow().writes.len();
        state.borrow_mut().external = true;
        bank.players.get_mut(&out).unwrap().verified = Instant::now() - Duration::from_secs(2);
        assert!(bank.tick().is_err());
        assert!(bank.game_owner(out).is_none());
        assert_eq!(state.borrow().writes.len(), writes);
        Ok(())
    }
    #[test]
    fn game_pauses_studio_preserves_raw_brightness_and_resumes_without_input_sampling() -> Result<()>
    {
        let state = Rc::new(RefCell::new(State::default()));
        let mut p = start(&state)?;
        p.frame()?;
        let original = state.borrow().writes.last().unwrap().clone();
        let level = state.borrow().levels.clone();
        let output = Output::Product(p.link.pid);
        let mut bank = Bank::default();
        bank.players.insert(output, p);
        let paint = crate::chroma::fixture(
            crate::chroma::Kind::Mousepad,
            serde_json::json!({"effect":"CHROMA_STATIC","param":{"color":0x123456}}),
        );
        bank.game(0xc04, &paint, true, &radio::Routes::new())?;
        assert!(bank.sample_keys().is_none());
        bank.tick()?;
        assert_eq!(bank.tokens().collect::<Vec<_>>(), vec![(output, 1)]);
        assert_eq!(state.borrow().levels, level);
        let frame = state.borrow().writes.last().unwrap().clone();
        assert!(frame[7..].chunks_exact(3).all(|p| p == [0x56, 0x34, 0x12]));
        let writes = state.borrow().writes.len();
        bank.tick()?;
        assert_eq!(state.borrow().writes.len(), writes);
        bank.end_games(&Default::default())?;
        assert_eq!(state.borrow().writes.last(), Some(&original));
        assert_eq!(state.borrow().levels, level);
        bank.stop(None, None, None)?;
        assert_eq!(state.borrow().levels[&5], 131);
        assert_eq!(state.borrow().effects[&5], [0, 5, 1, 0, 0, 1, 255, 0, 0]);
        Ok(())
    }
    // Reproduce the live brightness readback reported on the Basilisk:
    // 19 -> 38 while the device remains in effect 8. The simulator exercises
    // the shared matrix implementation without touching physical hardware.
    #[test]
    fn unscaled_quick_frame_follows_hardware_brightness_and_restores_only_effect() -> Result<()> {
        let state = Rc::new(RefCell::new(State {
            levels: [(5, 19)].into(),
            ..Default::default()
        }));
        let mut player = start(&state)?;
        let Program::Layers(t) = &mut player.program else {
            unreachable!()
        };
        t.layers[0].quick = Some(crate::studio::quick::Live::default());
        player.frame()?;
        assert!(player.follows_frame_levels());
        state.borrow_mut().levels.insert(5, 38);
        player.verified = Instant::now() - Duration::from_secs(2);
        player.frame()?;
        assert_eq!(player.zones[&5].saved.level, Value::Brightness(38));
        assert_eq!(player.zones[&5].last.level, Value::Brightness(38));
        // A refresh before the next periodic frame must also accept the
        // new readback, but only for this already-owned custom mode.
        state.borrow_mut().levels.insert(5, 19);
        let (panel, key, frames) = Panel::capture_playing(
            &mut player.link,
            &radio::Routes::new(),
            Some(&player.zones),
            true,
            false,
        )?;
        player.check_previous(&panel, &key, &frames)?;
        assert!(Panel::capture(&mut player.link, &radio::Routes::new()).is_err());
        // Stop before another periodic tick: preserve current 38 and
        // restore only the native static effect.
        state.borrow_mut().levels.insert(5, 38);
        player.restore()?;
        let s = state.borrow();
        assert_eq!(s.levels[&5], 38);
        assert_eq!(s.effects[&5], [0, 5, 1, 0, 0, 1, 255, 0, 0]);
        assert!(s.writes.iter().all(|w| w[1] != 4));
        Ok(())
    }

    #[test]
    fn refused_native_recovery_never_reports_a_matching_external_color_as_ours() -> Result<()> {
        for reset in [true, false] {
            let state = Rc::new(RefCell::new(State::default()));
            let mut player = start(&state)?;
            let Program::Layers(t) = &mut player.program else {
                unreachable!()
            };
            t.layers[0].quick = Some(crate::studio::quick::Live::default());
            player.frame()?;
            let before = state.borrow().writes.len();
            player.link = super::super::matching_refusal(player.link, [15, 2]);
            let result = if reset {
                super::super::reset_static_on(&mut player.link, &radio::Routes::new())
            } else {
                player.restore()
            };
            assert!(result.unwrap_err().is::<crate::link::DeviceStatus>());
            assert_eq!(state.borrow().writes.len(), before + 1);
        }
        Ok(())
    }

    #[test]
    fn explicit_reset_recovers_custom_without_writing_brightness_or_flash() -> Result<()> {
        for supported in [false, true] {
            let state = Rc::new(RefCell::new(State {
                custom_only: !supported,
                levels: [(5, 38)].into(),
                effects: [(5, vec![0, 5, 8, 0, 0, 0])].into(),
                ..Default::default()
            }));
            let mut link = simulated_link(&state);
            let routes = radio::Routes::new();
            assert!(Panel::capture(&mut link, &routes).is_err());
            let result = super::super::reset_static_on(&mut link, &routes);
            assert_eq!(result.is_ok(), supported);
            let s = state.borrow();
            assert_eq!(s.levels[&5], 38);
            assert_eq!(s.writes.len(), supported as usize);
            assert_eq!(s.effects[&5][2], if supported { 1 } else { 8 });
        }
        Ok(())
    }

    #[test]
    fn quick_frame_still_rejects_foreign_effect_and_scaled_brightness_changes() -> Result<()> {
        for scaled in [false, true] {
            let state = Rc::new(RefCell::new(State {
                levels: [(5, 38)].into(),
                ..Default::default()
            }));
            let mut player = start(&state)?;
            let Program::Layers(t) = &mut player.program else {
                unreachable!()
            };
            t.layers[0].quick = Some(crate::studio::quick::Live::default());
            if scaled {
                player.scale = 50;
            }
            player.frame()?;
            let count = state.borrow().writes.len();
            if scaled {
                assert_eq!(state.borrow().levels[&5], 19);
                state.borrow_mut().levels.insert(5, 38);
            } else {
                state.borrow_mut().external = true;
            }
            player.verified = Instant::now() - Duration::from_secs(2);
            assert!(player.frame().is_err());
            assert!(player.restore().is_err());
            assert_eq!(state.borrow().writes.len(), count);
        }
        Ok(())
    }

    #[test]
    fn hdk_writes_only_present_leds_and_stops_before_changed_strip_counts() -> Result<()> {
        let state = Rc::new(RefCell::new(State {
            hdk: Some([16, 0, 16, 4]),
            ..Default::default()
        }));
        let mut player = start(&state)?;
        assert!(state.borrow().writes.is_empty());
        player.frame()?;
        let sent = state.borrow().writes.clone();
        let rows = sent.iter().filter(|r| r[1] == 3).collect::<Vec<_>>();
        assert_eq!(
            rows.iter().map(|r| (r[4], r[6])).collect::<Vec<_>>(),
            [(0, 15), (2, 15), (3, 3)]
        );
        // First cell in the editor maps to the end of the third strip.
        assert_eq!(&rows[1][7 + 15 * 3..], &[0, 255, 0]);
        state.borrow_mut().hdk = Some([16, 0, 16, 16]);
        player.stream.as_mut().unwrap().refresh = None;
        assert!(player.frame().is_err());
        assert_eq!(state.borrow().writes, sent);
        Ok(())
    }

    #[test]
    fn hdk_restores_original_effect_and_rejects_unknown_counts() -> Result<()> {
        let state = Rc::new(RefCell::new(State {
            hdk: Some([0, 0, 0, 0]),
            ..Default::default()
        }));
        let routes = radio::Routes::new();
        for lengths in [[0; 4], [0, 16, 17, 0]] {
            state.borrow_mut().hdk = Some(lengths);
            let panel = Panel::capture(&mut simulated_link(&state), &routes)?.0;
            assert!(panel.frame_check().is_err());
            assert!(state.borrow().writes.is_empty());
        }
        state.borrow_mut().hdk = Some([16; 4]);
        let mut player = start(&state)?;
        player.frame()?;
        player.restore()?;
        assert_eq!(state.borrow().effects[&5], [0, 5, 1, 0, 0, 1, 255, 0, 0]);
        assert_eq!(state.borrow().levels[&5], 131);
        Ok(())
    }

    #[test]
    fn custom_frame_routes_pixels_and_restores_color_and_raw_brightness() -> Result<()> {
        let state = Rc::new(RefCell::new(State::default()));
        let mut player = start(&state)?;
        player.frame()?;
        let sent = state.borrow().writes.len();
        assert_eq!(sent, 3);
        let frame = state.borrow().writes[2].clone();
        let address = layout::find(0xc04, 0)
            .unwrap()
            .visible()
            .next()
            .unwrap()
            .leds[0];
        for (column, color) in frame[7..].chunks_exact(3).enumerate() {
            assert_eq!(
                color,
                if column == address as usize {
                    [0, 255, 0]
                } else {
                    [0, 0, 255]
                }
            );
        }
        player.frame()?;
        assert_eq!(state.borrow().writes.len(), sent);
        player.restore()?;
        let s = state.borrow();
        assert_eq!(s.levels[&5], 131);
        assert_eq!(s.effects[&5], [0, 5, 1, 0, 0, 1, 255, 0, 0]);
        Ok(())
    }
    #[test]
    fn changed_geometry_foreign_effect_and_partial_start_never_receive_a_frame() -> Result<()> {
        let state = Rc::new(RefCell::new(State {
            mismatch: true,
            ..Default::default()
        }));
        assert!(start(&state).is_err());
        assert!(state.borrow().writes.is_empty());
        *state.borrow_mut() = State {
            second: true,
            partial: true,
            ..Default::default()
        };
        let mut player = start(&state)?;
        assert!(player.frame().is_err());
        player.restore()?;
        assert_eq!(state.borrow().writes.len(), 2);
        assert_eq!(state.borrow().effects[&5][2], 1);
        assert!(!state.borrow().effects.contains_key(&10));
        *state.borrow_mut() = State::default();
        let mut player = start(&state)?;
        state.borrow_mut().external = true;
        assert!(player.frame().is_err());
        player.restore()?;
        assert!(state.borrow().writes.is_empty());
        Ok(())
    }
}
