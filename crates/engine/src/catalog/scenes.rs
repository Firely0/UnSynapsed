//! Volatile lighting on catalog devices. Generic devices must advertise
//! every region and effect needed for playback and restoration. Frame-only
//! devices with a known layout and release sequence have dedicated players.
pub mod adaptive;
pub mod ambient;
mod cadence;
pub mod classic;
#[cfg(target_os = "linux")]
pub use crate::screencast::consent::{remember_display, set_remember_display};
pub use ambient::Batch as AmbientBatch;
pub use ambient::{
    Display as AmbientDisplay, Monitor, Options as AmbientOptions, available as ambient_available,
    configured_plan as ambient_layers, monitors, plan as ambient_plan, select_display,
};
pub use cadence::{FrameCounts, FrameTiming};
mod cooler;
mod device_management;
pub mod dock;
mod elite;
mod game;
mod kitsune;
mod kraken;
pub(super) use device_management::frame_context;
pub use device_management::{
    DeviceLighting, device_lighting_allowed, device_lighting_pending, device_lighting_routes,
    device_pid_allowed, finish_device_lighting, install_device_lighting, with_device_lighting,
    with_device_target,
};
pub(crate) use device_management::{lighting_arrival, same_arrival, target as device_target};
mod management;
pub use management::{
    MANAGEMENT_DISABLED, require_management, with_management, with_recovery_deadline,
};
pub(super) use management::{frame_lease, recovery_deadline};
pub(crate) use management::{require_device_management, require_transport_management};
mod matrix;
pub use matrix::FrameIssue;
pub(crate) use matrix::supports_edition;
pub(super) mod nommo;
mod port;
mod profile;
pub use profile::ProfileLighting;
pub(crate) mod reactive;
#[cfg(windows)]
pub use reactive::refresh_lock_indicators;
mod room;
pub(super) mod wired;
use super::ble::headset_lighting;
use super::elite_lighting;
use super::hanbo;
use super::quick_lighting::matrix::still::fire;
use super::strips;
use super::units::{Scope, Unit};
use super::{Control, Link, PRODUCTS, Readings, Session, Value, effect_control, onboard, regions};
use crate::{
    live_effects::FrameDeadline,
    meter,
    model::{Light, Slot},
    pairing::radio,
    studio::{Group, Kind, Output, Program},
};
use anyhow::{Context, Result, bail, ensure};
use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};

mod diagnostics;
pub use diagnostics::frame_debug;
use diagnostics::frame_stats;

// A matching read can settle a lost SET acknowledgement. It cannot grant
// ownership of another controller's change after an explicit refusal.
// Only run the verification (including any partial setup bookkeeping)
// when the device could have accepted this command.
pub(super) fn verified_set(
    link: &mut Link,
    tx: u8,
    command: (u8, u8),
    data: &[u8],
    verify: impl FnOnce(&mut Link) -> Result<()>,
) -> Result<()> {
    let mut possible = false;
    let ack = link.set_tracked(tx, command, data, || possible = true);
    if !possible {
        return ack;
    }
    let result = verify(link);
    if result.is_err() {
        ack?;
    }
    result
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Region {
    tx: u8,
    id: u8,
    mask: u16,
    // USB ARGB firmware can expose one restorable effect for all ports.
    // Port brightness and pixel addresses stay independent.
    shared_argb: bool,
    // Some older controllers reuse the same zone ID for different shapes.
    // This belongs to the checked session, never to a saved lighting profile.
    legacy_size: Option<(u8, u8)>,
    // Scoped to the same checked backlight and physical arrival as the
    // panel. No system SKU or serial number enters the lighting snapshot.
    edition_orange: bool,
}
impl Region {
    fn new(tx: u8, id: u8, mask: u16) -> Self {
        Self {
            tx,
            id,
            mask,
            shared_argb: false,
            legacy_size: None,
            edition_orange: false,
        }
    }
    fn verify_legacy(self, link: &mut Link) -> Result<()> {
        if let Some(size) = self.legacy_size {
            let Some(spec) = super::legacy_matrix::find(link.pid) else {
                bail!("Unknown lighting zone");
            };
            ensure!(
                spec.region(link, self.tx)? == (self.level(), size)
                    && effect_control(link, self.tx, self.id)? == self.color(),
                "Lighting capabilities changed. Check the device again."
            );
        }
        Ok(())
    }
    fn level(self) -> Control {
        Control::Zone {
            tx: self.tx,
            zone: self.id,
        }
    }
    fn color(self) -> Control {
        Control::Effect {
            tx: self.tx,
            zone: if self.shared_argb { 0 } else { self.id },
            mask: self.mask,
        }
    }
    fn read(self, l: &mut Link) -> Result<Frame> {
        let level = self.level().read_at(l, 0)?;
        let color = if self.shared_argb {
            read_shared_argb(l, self.tx, self.mask)?
        } else {
            self.color().read_at(l, 0)?
        };
        ensure!(
            color == matrix::CUSTOM
                || if self.shared_argb {
                    shared_argb_restorable(self.mask, color)
                } else {
                    super::presets::supported(self.mask, color)
                        || (super::quick_lighting::global_wave_readback(
                            l, self.tx, self.id, self.mask,
                        ) && super::presets::supported(1 << 4, color))
                },
            "Zone {} needs a restorable quick effect",
            self.id
        );
        Ok(Frame { level, color })
    }
}

// Capture: USB 0F1F reports [00,19,03,06,50] and
// 0F/82 [00,00,04,01,28,00] (Wave). Individual effect GETs
// return status 5. Never substitute this for a port effect or a stored slot.
fn read_shared_argb(l: &mut Link, tx: u8, mask: u16) -> Result<Value> {
    ensure!(
        l.pid == strips::USB && tx == 0x3f && l.io.paired_receiver().is_none(),
        "Unexpected shared ARGB route"
    );
    let raw = l.request(tx, 15, 0x82, 80, &[0, 0])?;
    decode_shared_argb(&raw, mask)
}

// Firmware can return a valid current Wave even when 0F/81 omits it.
// Decode only the exact captured wire format for restoration; never add
// Wave to the advertised capability mask or enable arbitrary preset writes.
fn decode_shared_argb(raw: &[u8], mask: u16) -> Result<Value> {
    let decode_mask = if matches!(raw, [0, 0, 4, _, _, 0]) {
        mask | (1 << 4)
    } else {
        mask
    };
    let value = super::presets::decode(raw, decode_mask, 0, 0)?;
    if value == matrix::CUSTOM {
        ensure!(
            raw == [0, 0, 8, 0, 0, 0],
            "Unknown ARGB custom effect options"
        );
    } else {
        ensure!(
            super::presets::data(0, 0, value)?.as_slice() == raw,
            "Unknown shared ARGB effect options"
        );
    }
    Ok(value)
}

fn shared_argb_restorable(mask: u16, value: Value) -> bool {
    super::presets::supported(mask, value)
        || (matches!(value, Value::Preset(super::presets::Preset::Wave { .. }))
            && super::presets::data(0, 0, value).is_ok())
}

fn shared_argb_mask(l: &mut Link, tx: u8, ids: &[u8]) -> Result<u16> {
    ensure!(
        l.pid == strips::USB && tx == 0x3f && l.io.paired_receiver().is_none(),
        "Unexpected shared ARGB route"
    );
    let data = l.request(tx, 15, 0x80, 80, &[])?;
    ensure!(
        super::aggregate_argb(l.pid, tx, super::region_records(&data)?),
        "Unexpected shared ARGB layout"
    );
    let ports = strips::Ports::read(l)?;
    ports.limits(l.pid)?;
    let active = (0..6)
        .filter(|&i| ports.length(i) > 0)
        .map(|i| 26 + i as u8)
        .collect::<Vec<_>>();
    ensure!(
        !active.is_empty() && ids == active.as_slice(),
        "ARGB ports changed"
    );
    shared_argb_effect_mask(l, tx, ids)
}

// Call only after validating the aggregate region and exact active ports.
// Matrix refresh already has those readings; do not query them twice.
fn shared_argb_effect_mask(l: &mut Link, tx: u8, ids: &[u8]) -> Result<u16> {
    ensure!(
        l.pid == strips::USB && tx == 0x3f && l.io.paired_receiver().is_none() && !ids.is_empty(),
        "Unexpected shared ARGB route"
    );
    // Only select shared ownership when every individual effect query
    // is explicitly unsupported. A timeout or a mixed firmware is not proof.
    for &id in ids {
        let error = l
            .request(tx, 15, 0x82, 80, &[0, id])
            .err()
            .context("ARGB port has its own effect state")?;
        ensure!(
            error
                .downcast_ref::<crate::link::DeviceStatus>()
                .and_then(|status| status.code_for(l.pid))
                == Some(5),
            "ARGB port effect state is uncertain"
        );
    }
    let effects = l.request(tx, 15, 0x81, 80, &[0])?;
    let mask = super::effect_mask(&effects, 0)?;
    ensure!(
        mask & (1 << 8) != 0,
        "ARGB custom frames are not advertised"
    );
    read_shared_argb(l, tx, mask)?;
    Ok(mask)
}

// Explicit linked native edit on a reviewed USB controller. Obtain the
// restorable current effect after the worker releases any owned player.
// Never take over external custom mode or write an individual port effect.
pub(super) fn set_argb_native(
    l: &mut Link,
    ports: strips::Ports,
    mask: u16,
    next: Value,
    progress: &mut crate::link::EditWrite,
    guard: impl FnOnce(&mut Link) -> Result<()>,
) -> Result<()> {
    ensure!(
        l.pid == strips::USB && l.io.paired_receiver().is_none(),
        "Unexpected shared ARGB route"
    );
    ports.limits(l.pid)?;
    let ids = (0..6)
        .filter(|&i| ports.length(i) > 0)
        .map(|i| 26 + i as u8)
        .collect::<Vec<_>>();
    let live = strips::Ports::read(l)?;
    live.limits(l.pid)?;
    ensure!(
        live.playback_inventory() == ports.playback_inventory()
            && shared_argb_mask(l, 0x3f, &ids)? == mask,
        "ARGB wiring changed"
    );
    ensure!(
        super::presets::supported_on(l.pid, mask, next, None),
        "Unsupported ARGB native effect"
    );
    let old = read_shared_argb(l, 0x3f, mask)?;
    ensure!(
        old != matrix::CUSTOM && shared_argb_restorable(mask, old),
        "Stop the other lighting controller before using Studio"
    );
    if old == next {
        return Ok(());
    }
    guard(l)?;
    ensure!(
        strips::Ports::read(l)?.playback_inventory() == ports.playback_inventory()
            && read_shared_argb(l, 0x3f, mask)? == old,
        "ARGB lighting changed"
    );
    let data = super::presets::data(0, 0, next)?;
    let (ack, sent, possible) =
        crate::link::track_edit(l.pid, || l.request(0x3f, 15, 2, data.len() as u8, &data));
    *progress = sent;
    // Only a potentially accepted SET can use readback after a lost
    // acknowledgement. A rejected edit cannot claim a matching color.
    if !possible || read_shared_argb(l, 0x3f, mask)? != next {
        ack?;
        bail!("ARGB controller did not confirm the native effect");
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Panel {
    pub pid: u16,
    receiver: Option<u16>,
    // Keep the verified slot with the capability snapshot. Player::prepare
    // compares the entire panel again before allowing a live effect.
    slot: Option<Slot>,
    zones: BTreeMap<u8, Region>,
    map: Option<matrix::Map>,
    wiring: Option<Box<strips::Wiring>>,
}
fn addresses(pid: u16) -> impl Iterator<Item = u8> {
    PRODUCTS
        .get(&pid)
        .into_iter()
        .filter(|p| !p.dedicated() && p.variant != "Shared")
        .flat_map(|p| p.controls.iter())
        .filter_map(|c| {
            if let Control::Chroma(tx) = c {
                Some(*tx)
            } else {
                None
            }
        })
}
/// A whole-backlight profile can be reversible even when the firmware
/// identifies no matching address table. Never fall back from a rejected
/// edition or from a failed live layout check on a mapped model.
pub(crate) fn single_backlight(pid: u16) -> Option<u8> {
    let (tx, _) = super::keyboard_backlight(pid)?;
    let product = PRODUCTS.get(&pid)?;
    crate::studio::layout::variants(product.model)
        .next()
        .is_none()
        .then_some(tx)
}

/// A profile with software color effects and independent device brightness.
/// Inspect its frame endpoint even without generic zone controls.
pub fn frame_effects_only(pid: u16) -> bool {
    pid == kitsune::PID || wired::supported(pid)
}

/// Some software frames use one reversible preset per selected light.
/// Omitting a cell leaves its original effect active.
pub(crate) fn independent_effects(output: Output) -> bool {
    output == Output::Product(elite_lighting::PID)
}

pub fn candidate(pid: u16) -> bool {
    pid == hanbo::PID
        || pid == elite_lighting::PID
        || pid == kraken::HUB
        || frame_effects_only(pid)
        || nommo::supported(pid)
        || addresses(pid).next().is_some()
}
/// A readback alone cannot distinguish an interrupted Custom Frame stream
/// from a different controller. Only the user can initiate native recovery.
pub const UNOWNED_CUSTOM: &str = "Stop the other lighting controller before using Studio";

/// Explicit recovery is available only for catalog devices with a discoverable
/// native effect list. The live list must also advertise Static before writing.
pub fn reset_candidate(pid: u16) -> bool {
    addresses(pid).next().is_some()
        && pid != hanbo::PID
        && pid != kraken::HUB
        && !nommo::supported(pid)
}

/// Recover a live Custom Frame mode (or select Static explicitly). Never
/// modify slot storage, brightness, wiring or unrelated settings. The caller
/// has verified the exact physical arrival and stopped its local players.
pub fn reset_static(pid: u16, routes: &radio::Routes) -> Result<()> {
    ensure!(reset_candidate(pid), "No verified native lighting reset");
    let mut link = open(pid, routes)?;
    ensure!(
        link.io.paired_receiver().map(|r| r.0) == routes.get(&pid).copied(),
        "Lighting connection changed"
    );
    reset_static_on(&mut link, routes)
}

fn reset_static_on(l: &mut Link, routes: &radio::Routes) -> Result<()> {
    let (panel, key, original) = Panel::capture_playing(l, routes, None, false, true)?;
    let static_color = Value::Effect(1, [255; 3]);
    ensure!(
        panel
            .zones
            .values()
            .all(|r| super::presets::supported(r.mask, static_color)),
        "Static lighting is not supported on every region"
    );
    let check = |l: &mut Link| -> Result<()> {
        key.check(l, true)?;
        for (&id, r) in &panel.zones {
            r.verify_legacy(l)?;
            ensure!(
                r.read(l)?.color == original[&id].color,
                "Lighting changed during recovery"
            );
        }
        Ok(())
    };
    check(l)?;
    if panel.zones.values().any(|r| r.shared_argb) {
        let r = *panel.zones.values().next().context("No ARGB ports")?;
        let ids = panel.zones.keys().copied().collect::<Vec<_>>();
        let wiring = panel
            .map
            .as_ref()
            .and_then(|m| m.ports)
            .context("Read ARGB ports first")?;
        let ports = wiring.playback_inventory();
        ensure!(
            strips::Ports::read(l)?.playback_inventory() == ports,
            "ARGB wiring changed"
        );
        ensure!(
            shared_argb_mask(l, r.tx, &ids)? == r.mask,
            "ARGB wiring changed"
        );
        check(l)?;
        ensure!(
            strips::Ports::read(l)?.playback_inventory() == ports,
            "ARGB wiring changed"
        );
        let data = super::presets::data(0, 0, static_color)?;
        verified_set(l, r.tx, (15, 2), &data, |l| {
            ensure!(
                read_shared_argb(l, r.tx, r.mask)? == static_color,
                "ARGB controller did not confirm recovery"
            );
            Ok(())
        })?;
    } else {
        for (&id, r) in &panel.zones {
            r.verify_legacy(l)?;
            let old = r.read(l)?.color;
            ensure!(
                old == original[&id].color,
                "Lighting changed during recovery"
            );
            if matches!(old, Value::Effect(1, _)) {
                continue;
            }
            key.check(l, true)?;
            let (ack, _, possible) =
                crate::link::track_edit(l.pid, || r.color().write_at(l, 0, old, static_color));
            if !possible || r.read(l)?.color != static_color {
                ack?;
                bail!("Device did not confirm native lighting recovery");
            }
        }
    }
    key.check(l, true)?;
    for r in panel.zones.values() {
        ensure!(
            matches!(r.read(l)?.color, Value::Effect(1, _)),
            "Device did not confirm Static lighting"
        );
    }
    Ok(())
}

/// Open the Studio editor only for devices with a possible live route.
/// The probed panel, output geometry and explicit Start are still required.
pub fn ambient_candidate(pid: u16) -> bool {
    candidate(pid)
        && pid != hanbo::PID
        && !nommo::supported(pid)
        && PRODUCTS.get(&pid).is_some_and(|p| {
            !p.dedicated()
                && p.variant != "Shared"
                && (pid == kraken::HUB
                    || strips::spec(pid).is_some()
                    || single_backlight(pid).is_some()
                    || crate::studio::layout::variants(p.model).next().is_some())
        })
}

/// Catalog game players still need live zone validation. Dedicated devices
/// use the worker's current link instead of opening a catalog endpoint.
pub fn game_candidate(pid: u16) -> bool {
    candidate(pid)
        || classic::candidate(pid)
        || super::nxp::known(pid)
        || super::kraken::game_candidate(pid)
}
fn open(pid: u16, routes: &radio::Routes) -> Result<Link> {
    ensure!(candidate(pid), "No Chroma discovery endpoint");
    ensure!(
        (pid != elite_lighting::PID && !frame_effects_only(pid)) || !routes.contains_key(&pid),
        "Lighting connection changed"
    );
    radio::controls(pid, routes)
}

impl Panel {
    #[cfg(feature = "test-support")]
    pub fn static_sample(pid: u16, id: u8) -> Self {
        let region = Region::new(addresses(pid).next().unwrap(), id, 2);
        Self {
            pid,
            receiver: None,
            slot: None,
            zones: [(id, region)].into(),
            map: None,
            wiring: None,
        }
    }
    #[cfg(feature = "test-support")]
    pub fn argb_sample(ports: strips::Ports) -> Self {
        let pid = strips::USB;
        let mut panel = Self::static_sample(pid, 26);
        panel.zones.clear();
        for i in 0..6 {
            if ports.length(i) != 0 {
                let id = 26 + i as u8;
                let mut region = Region::new(0x3f, id, 0x10b);
                region.shared_argb = true;
                panel.zones.insert(id, region);
            }
        }
        panel.map = Some(matrix::Map {
            id: 0,
            frames: Ok(matrix::Coverage::Full),
            ports: Some(ports),
        });
        panel
    }
    #[cfg(feature = "test-support")]
    pub fn with_sample_slot(mut self, slot: Slot) -> Self {
        self.slot = Some(slot);
        self
    }
    /// The active hardware profile, when this connection has several slots.
    pub fn slot(&self) -> Option<&Slot> {
        self.slot.as_ref()
    }
    #[cfg(feature = "test-support")]
    pub fn ambient_sample(pid: u16, zone: u8, layout: u8, frames: bool) -> Self {
        let mut panel = Self::static_sample(pid, zone);
        panel.map = Some(matrix::Map {
            id: layout,
            frames: frames
                .then_some(matrix::Coverage::Full)
                .ok_or(FrameIssue::ZonesOnly),
            ports: None,
        });
        if frames {
            panel.zones.get_mut(&zone).unwrap().mask = 0x10b;
        }
        panel
    }
    pub fn probe(pid: u16, routes: &radio::Routes) -> Result<Self> {
        if pid == hanbo::PID {
            hanbo::Lights::open(None)?;
            return Ok(cooler::panel());
        }
        let mut l = open(pid, routes)?;
        if pid == elite_lighting::PID {
            return Ok(elite::prepare(&mut l, routes, None)?.0);
        }
        if pid == kraken::HUB {
            return kraken::probe(&mut l, routes);
        }
        if nommo::supported(pid) {
            return nommo::probe(&mut l, routes);
        }
        Ok(Self::capture(&mut l, routes)?.0)
    }
    fn capture(
        l: &mut Link,
        routes: &radio::Routes,
    ) -> Result<(Self, Profile, BTreeMap<u8, Frame>)> {
        Self::capture_playing(l, routes, None, false, false)
    }
    fn capture_playing(
        l: &mut Link,
        routes: &radio::Routes,
        prior: Option<&BTreeMap<u8, Zone>>,
        follow_levels: bool,
        recovery: bool,
    ) -> Result<(Self, Profile, BTreeMap<u8, Frame>)> {
        let pid = l.pid;
        if wired::supported(pid) {
            return wired::capture(l, routes, prior);
        }
        if pid == kitsune::PID {
            return kitsune::capture(l, routes, prior);
        }
        let key = Profile::current(l)?;
        let mut zones = BTreeMap::new();
        let mut original = BTreeMap::new();
        for tx in addresses(pid) {
            let (found, legacy_size) = if let Some(spec) = super::legacy_matrix::find(pid) {
                let (control, size) = spec.region(l, tx)?;
                (vec![control], Some(size))
            } else {
                (regions(l, tx)?, None)
            };
            let ids = found
                .iter()
                .filter_map(|region| match region {
                    Control::Zone { zone, .. } => Some(*zone),
                    _ => None,
                })
                .collect::<Vec<_>>();
            let (shared, shared_error) = if pid == strips::USB {
                match shared_argb_mask(l, tx, &ids) {
                    Ok(mask) => (Some(mask), None),
                    Err(error) => (None, Some(error)),
                }
            } else {
                (None, None)
            };
            for region in found {
                let Control::Zone { zone, .. } = region else {
                    bail!("Invalid region")
                };
                let mask = if let Some(mask) = shared {
                    mask
                } else {
                    let control = match shared_error.as_ref() {
                        Some(error) => effect_control(l, tx, zone)
                            .with_context(|| format!("Shared ARGB discovery failed: {error:#}"))?,
                        None => effect_control(l, tx, zone)?,
                    };
                    let Control::Effect { mask, .. } = control else {
                        bail!("Invalid effect list")
                    };
                    mask
                };
                let r = Region {
                    tx,
                    id: zone,
                    mask,
                    shared_argb: shared.is_some(),
                    legacy_size,
                    edition_orange: super::system::static_frame::edition_backlight(l, tx, zone),
                };
                ensure!(zones.insert(zone, r).is_none(), "Ambiguous lighting zone");
                let frame = r.read(l)?;
                if r.shared_argb {
                    ensure!(
                        original
                            .values()
                            .all(|old: &Frame| old.color == frame.color),
                        "Shared ARGB effect changed during inspection"
                    );
                }
                ensure!(
                    frame.color != matrix::CUSTOM
                        || recovery
                        || prior
                            .and_then(|zones| zones.get(&zone))
                            .is_some_and(|z| z.region == r
                                && (z.last == frame
                                    || (follow_levels && z.unowned_level_matches(frame)))),
                    UNOWNED_CUSTOM
                );
                original.insert(zone, frame);
            }
        }
        ensure!(!zones.is_empty(), "No restorable zone");
        if original.iter().any(|(&id, frame)| {
            let r = zones[&id];
            !super::presets::supported(r.mask, frame.color)
                && super::presets::supported(1 << 4, frame.color)
                && super::quick_lighting::global_wave_readback(l, r.tx, id, r.mask)
        }) {
            let first = original.values().next().unwrap().color;
            ensure!(
                zones.len() == 3 && original.values().all(|f| f.color == first),
                "Previous global Wave is not uniform"
            );
        }
        let map = matrix::probe(l, &zones);
        key.check(l, true)?;
        Ok((
            Self {
                pid,
                receiver: routes.get(&pid).copied(),
                slot: key.slot().cloned(),
                map,
                wiring: None,
                zones,
            },
            key,
            original,
        ))
    }
    pub fn with_cables(mut self, values: Option<&crate::product::Preferences>) -> Self {
        if strips::spec(self.pid).is_some()
            && let Some(values) = values
        {
            self.wiring = Some(Box::new(strips::Wiring::get(values)));
        }
        self
    }
    pub(super) fn edition_orange(&self) -> bool {
        self.map.as_ref().is_some_and(|m| m.id == 1)
            && self.zones.get(&5).is_some_and(|r| r.edition_orange)
    }
    pub fn port_map(&self) -> Option<crate::studio::layout::Layout> {
        let p = self.map.as_ref()?.ports.as_ref()?;
        self.wiring
            .as_deref()
            .unwrap_or(&strips::Wiring::default())
            .layout(self.pid, Some(p))
            .ok()
    }
    pub fn lighting_map(&self) -> Option<(u8, bool)> {
        self.map.as_ref().map(|m| (m.id, m.frames.is_ok()))
    }
    pub fn frame_check(&self) -> Result<(), FrameIssue> {
        self.map
            .as_ref()
            .ok_or(FrameIssue::UnknownLayout)?
            .frames
            .map(|_| ())
    }
    pub fn labels(&self) -> impl Iterator<Item = (u8, &'static str)> + '_ {
        self.zones.values().map(|r| {
            (
                r.id,
                if self.pid == hanbo::PID {
                    cooler::label(r.id)
                } else if self.pid == wired::MAKO_X {
                    "Speaker"
                } else if self.pid == kraken::HUB || wired::supported(self.pid) {
                    "Headset"
                } else if nommo::supported(self.pid) {
                    nommo::label(r.id)
                } else if r.shared_argb || (self.pid == strips::HDK && (26..=29).contains(&r.id)) {
                    match r.id {
                        26 => "Port 1",
                        27 => "Port 2",
                        28 => "Port 3",
                        29 => "Port 4",
                        30 => "Port 5",
                        31 => "Port 6",
                        _ => "Zone",
                    }
                } else {
                    r.color().label().trim_end_matches(" effect")
                },
            )
        })
    }
    pub fn argb_native_mask(&self) -> Option<u16> {
        let first = self.zones.values().next()?;
        let ports = self.map.as_ref()?.ports?;
        (self.pid == strips::USB
            && self.receiver.is_none()
            && ports.limits(self.pid).is_ok()
            && self.zones.keys().copied().eq((0..6)
                .filter(|&i| ports.length(i) > 0)
                .map(|i| 26 + i as u8))
            && self
                .zones
                .values()
                .all(|r| r.shared_argb && r.tx == 0x3f && r.mask == first.mask))
        .then_some(first.mask)
    }

    pub fn argb_native_plan(&self, effect: Value) -> Option<super::quick_lighting::Plan> {
        let mask = self.argb_native_mask()?;
        super::presets::supported_on(self.pid, mask, effect, None).then(|| {
            super::quick_lighting::Plan::argb_native(
                self.map.as_ref().unwrap().ports.unwrap(),
                mask,
                effect,
            )
        })
    }

    /// Only a validated Custom Frame map may turn a hardware-only quick
    /// editor into a software player. Missing per-zone native support is
    /// computed from the real mask; never extend the mask for software.
    pub fn quick_frame<'a>(
        &self,
        get: impl Fn(&str) -> Option<&'a crate::product::Preference>,
    ) -> Option<Program> {
        if self.pid == elite_lighting::PID
            || crate::studio::quick::handles(self.pid)
            || self.frame_check().is_err()
            || (frame_effects_only(self.pid)
                && get("Enabled") == Some(&crate::product::Preference::Toggle(false)))
        {
            return None;
        }
        let native = super::presets::from_preferences(&get).ok().flatten();
        if native.is_some_and(|v| {
            self.zones
                .values()
                .all(|r| super::presets::supported_on(self.pid, r.mask, v, None))
                || (super::quick_lighting::global_wave_route(self.pid, self.receiver)
                    && super::presets::supported(1 << 4, v)
                    && self.zones.len() == 3
                    && self
                        .zones
                        .values()
                        .all(|r| r.tx == 0x1f && matches!(r.id, 1 | 4 | 10) && r.mask == 0x12f))
        }) {
            return None;
        }
        let (id, true) = self.lighting_map()? else {
            return None;
        };
        let model = PRODUCTS.get(&self.pid)?.model;
        let map = crate::studio::layout::find(model, id)?;
        let program = crate::studio::quick::make_frame(self.pid, id, map, get).ok()?;
        self.supports(&program).then_some(program)
    }

    pub fn supports(&self, program: &Program) -> bool {
        self.resolve(program).is_some()
    }

    fn supports_render(&self, program: &Program) -> bool {
        if self.pid == elite_lighting::PID && !elite::supported(program) {
            return false;
        }
        if (frame_effects_only(self.pid) || self.zones.values().any(|r| r.shared_argb))
            && !matches!(program, Program::Layers(t) if self.stream_layout(t).is_ok_and(|m| m.is_some()))
        {
            return false;
        }
        match program {
            Program::Catalog(profile) => profile.supported(self),
            Program::Zones(_) => false,
            Program::Preset(l) => {
                l.effect <= 3
                    && l.playback.is_default()
                    && l.valid_scene()
                    && !(l.effect == 2 && l.random)
                    && self.zones.values().all(|r| r.mask & (1 << l.effect) != 0)
            }
            Program::Layers(t) => {
                if t.validate().is_err()
                    || (program.audio() && !meter::AVAILABLE)
                    || (program.screen() && (!ambient::available() || !self.supports_ambient(t)))
                {
                    return false;
                }
                let Ok(layout) = self.stream_layout(t) else {
                    return false;
                };
                !t.layers
                    .iter()
                    .any(|l| l.enabled() && l.kind == Kind::Battery)
                    && self.zones.keys().any(|id| t.uses(*id))
                    && if let Some(id) = layout {
                        self.lighting_map() == Some((id, true))
                            && (strips::spec(self.pid).is_none()
                                || self.port_map().is_some_and(|m| {
                                    let present = m.all();
                                    t.layers
                                        .iter()
                                        .filter_map(|l| l.pixels.as_ref())
                                        .all(|s| s.cells.is_subset(&present))
                                }))
                    } else if t.local_reactive() {
                        // stream_layout already checked the hardware preset on
                        // every selected region. Static is not required.
                        true
                    } else {
                        self.zones
                            .values()
                            .filter(|r| t.uses(r.id))
                            .all(|r| r.mask & 2 != 0)
                    }
            }
        }
    }
}

#[derive(PartialEq, Eq, Debug)]
struct Profile(Option<(Slot, onboard::LightingMode)>);
impl Profile {
    fn current(l: &mut Link) -> Result<Self> {
        Ok(Self(
            onboard::baseline(l)?
                .map(|id| onboard::lighting_key(l, id))
                .transpose()?,
        ))
    }
    fn slot(&self) -> Option<&Slot> {
        self.0.as_ref().map(|k| &k.0)
    }
    fn id(&self) -> Option<u8> {
        self.slot().map(|slot| slot.id)
    }
    fn check(&self, l: &mut Link, full: bool) -> Result<()> {
        if full {
            ensure!(*self == Self::current(l)?, "Lighting profile changed");
        } else {
            onboard::guard(l, self.id())?;
            if let Some((_, mode)) = &self.0 {
                mode.check(l)?;
            }
        }
        Ok(())
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Frame {
    level: Value,
    color: Value,
}
impl Frame {
    fn from_light(light: Light) -> Self {
        let rgb = if matches!(light.effect, 1 | 2) {
            light.rgb
        } else {
            [0; 3]
        };
        Self {
            color: if light.effect == 5 {
                Value::Preset(super::presets::Preset::Reactive {
                    duration: light.speed,
                    color: light.rgb,
                })
            } else {
                Value::Effect(light.effect, rgb)
            },
            level: Value::Brightness(((u16::from(light.brightness()) * 255 + 50) / 100) as u8),
        }
    }
}
struct Zone {
    region: Region,
    saved: Frame,
    last: Frame,
}
impl Zone {
    // Unscaled Quick Effects and game-only streams own the custom mode.
    // In particular, firmware Smart Dimming can change every live region
    // without changing the streaming mode. Never infer a new effect owner
    // from brightness alone when we have not overridden that register.
    fn unowned_level(&self) -> bool {
        !self.region.shared_argb
            && self.last.color == matrix::CUSTOM
            && self.last.level == self.saved.level
            && matches!(self.last.level, Value::Brightness(_))
    }

    fn unowned_level_matches(&self, current: Frame) -> bool {
        self.unowned_level()
            && current.color == self.last.color
            && matches!(current.level, Value::Brightness(_))
    }

    fn follow_level(&mut self, current: Frame) {
        self.saved.level = current.level;
        self.last.level = current.level;
    }

    // Only restores the owned effect. No brightness write, including when
    // the firmware changes its level between the preflight and readback.
    fn restore_color(&mut self, l: &mut Link, key: &Profile) -> Result<()> {
        let r = self.region;
        r.verify_legacy(l)?;
        let current = r.read(l)?;
        ensure!(
            self.unowned_level_matches(current),
            "Zone {} changed in another controller",
            r.id
        );
        self.follow_level(current);
        key.check(l, true)?;
        let (ack, _, possible) = crate::link::track_edit(l.pid, || {
            r.color().write_at(l, 0, current.color, self.saved.color)
        });
        if !possible {
            return ack;
        }
        let actual = r.read(l)?;
        if actual.color != self.saved.color {
            ack?;
            bail!("Zone {} did not confirm the live effect", r.id);
        }
        self.follow_level(actual);
        self.last.color = actual.color;
        key.check(l, true)
    }

    fn put(&mut self, l: &mut Link, key: &Profile, target: Frame) -> Result<()> {
        let r = self.region;
        ensure!(
            !r.shared_argb || target.color == self.last.color,
            "Shared ARGB effect needs controller-wide ownership"
        );
        let current = r.read(l)?;
        if frame_debug(l.pid) && current != self.last {
            eprintln!(
                "[FRAME {:04X}] zone {:02X} current={current:?} expected={:?}",
                l.pid, r.id, self.last
            );
        }
        ensure!(
            current == self.last,
            "Zone {} changed in another controller",
            r.id
        );
        // A new profile may still show Custom in the same slot. Renew
        // the full receipt for a level transition or native recovery,
        // while ordinary animation keeps its lightweight guard.
        let transition = target.level != self.last.level || target == self.saved;
        for (control, next) in [(r.color(), target.color), (r.level(), target.level)] {
            let mut expected = self.last;
            let part = if control == r.color() {
                &mut expected.color
            } else {
                &mut expected.level
            };
            if *part == next {
                continue;
            }
            let before = std::mem::replace(part, next);
            r.verify_legacy(l)?;
            key.check(l, transition)?;
            let (ack, _, possible) =
                crate::link::track_edit(l.pid, || control.write_at(l, 0, before, next));
            if !possible {
                return ack;
            }
            // A lost acknowledgement can still be a confirmed write.
            // Only a complete echo authorizes a later restore.
            match r.read(l) {
                Ok(current) if current == expected => self.last = expected,
                reply => {
                    ack?;
                    reply?;
                    bail!("Zone {} did not confirm the live effect", r.id)
                }
            }
        }
        if transition && current != self.last {
            key.check(l, true)?;
        }
        Ok(())
    }
}
fn preset_rgb(l: Light, now: Duration) -> Result<[u8; 3]> {
    let time = now.as_secs_f32();
    Ok(match l.effect {
        0 => [0; 3],
        1 => l.rgb,
        2 if !l.random => l
            .rgb
            .map(|v| (v as f32 * (0.5 + 0.5 * (time * std::f32::consts::PI).cos())).round() as u8),
        3 => crate::studio::rainbow(time / 9.),
        _ => bail!("Choose a supported Studio effect"),
    })
}

// Frame-only accessories render the preset in software and dim the RGB
// values directly. Keep their persistent brightness entirely independent.
fn pixel(
    program: &Program,
    now: Duration,
    peak: impl Into<meter::Signal>,
    map: &crate::studio::layout::Layout,
    cell: &crate::studio::layout::Cell,
) -> Result<[u8; 3]> {
    let (color, level) = match program {
        Program::Catalog(_) | Program::Zones(_) => bail!("Use a supported pixel effect"),
        Program::Preset(l) => (preset_rgb(*l, now)?, l.brightness()),
        Program::Layers(t) => (
            t.pixel(
                (now.as_millis() % u128::from(t.length)) as u32,
                cell.region,
                map,
                cell,
                peak,
            )?,
            t.level,
        ),
    };
    Ok(color.map(|x| adaptive::scale(x, level)))
}
struct Player {
    link: Link,
    arrival: Option<Unit>,
    key: Profile,
    zones: BTreeMap<u8, Zone>,
    token: u64,
    program: Program,
    start: Instant,
    verified: Instant,
    scale: u8,
    meter: Option<meter::Meter>,
    ambient: ambient::Ambient,
    stream: Option<matrix::Stream>,
    shared_argb_ports: Option<strips::Ports>,
    nommo: Option<nommo::Stream>,
    kraken: Option<kraken::Stream>,
    elite: Option<Box<elite_lighting::Playback>>,
    game: Option<game::Layer>,
}
// The verified long-frame USB ARGB path can request a shorter interval
// for its own animated Quick Effects. Keep scene/game/capture rates and
// the worker's existing post-transfer quiet period policy unchanged.
const ARGB_QUICK_FRAME: Duration = Duration::from_millis(40);

fn argb_quick_interval(pid: u16, shared_stream: bool, program: &Program) -> Duration {
    if pid == strips::USB
        && shared_stream
        && let Program::Layers(t) = program
    {
        let mut active = t.layers.iter().filter(|l| l.enabled());
        let animated = |kind| {
            matches!(
                kind,
                Kind::Wave
                    | Kind::Tidal
                    | Kind::Wheel
                    | Kind::Starlight
                    | Kind::Spectrum
                    | Kind::Breathing
            )
        };
        if active.clone().any(|l| animated(l.kind))
            && active.all(|l| {
                l.quick.is_some_and(|q| q.screen.is_none())
                    && (animated(l.kind) || l.kind == Kind::Static)
            })
        {
            return ARGB_QUICK_FRAME;
        }
    }
    program.frame_interval()
}

// Only generated linked Quick Effects may reuse a generic frame player.
// Named Studio scenes, game layers and ARGB port playback keep their
// existing replacement, capture and ownership paths.
fn linked_frame_quick(pid: u16, target: Output, program: &Program) -> bool {
    !crate::studio::quick::handles(pid)
        && PRODUCTS
            .get(&pid)
            .is_some_and(|p| target == Output::Product(p.model))
        && matches!(program, Program::Layers(t) if t.layers.len() == 1
            && t.layers.iter().all(|l| l.target == Some(target)
                && l.quick.is_some_and(|q| q.screen.is_none())
                && l.pixels.is_some()))
        && !program.screen()
}

impl Player {
    fn direct_quick(&self) -> bool {
        self.game.is_none()
            && matches!((&self.stream, &self.program),
            (Some(s), Program::Layers(t)) if s.direct_quick(&self.link, t))
    }

    fn check_arrival(&self) -> Result<()> {
        ensure!(
            same_arrival(self.link.pid, self.arrival),
            "Lighting connection changed"
        );
        Ok(())
    }

    // A game can temporarily supply a matrix over a zone-only program.
    // Keep its edition receipt until the game or the player is released.
    fn media_stream(&self) -> Option<&matrix::Stream> {
        if !matrix::media_editions(self.link.pid) {
            return None;
        }
        self.stream
            .as_ref()
            .or_else(|| self.game.as_ref()?.stream.as_ref())
    }

    fn verify_frame_map(&mut self) -> Result<()> {
        self.stream
            .as_ref()
            .or_else(|| self.game.as_ref()?.stream.as_ref())
            .context("Missing game lighting stream")?
            .verify_layout(&mut self.link, &self.zones)
    }

    fn follows_frame_levels(&self) -> bool {
        // A Studio probe or replacement during a game still needs the
        // exact receipt. Only the running game can adopt a changed level.
        self.game.is_none() && self.unowned_frame_levels()
    }

    fn unowned_frame_levels(&self) -> bool {
        if frame_effects_only(self.link.pid)
            || self.scale != 100
            || crate::studio::quick::handles(self.link.pid)
            || self.zones.is_empty()
            || !self.zones.values().all(Zone::unowned_level)
        {
            return false;
        }
        if self.token == 0 {
            return self.game.as_ref().is_some_and(|g| g.stream.is_some());
        }
        // Suspending a Studio timeline does not give up its brightness
        // override, even if that value happened to equal the saved one.
        self.stream.is_some()
            && matches!(&self.program, Program::Layers(t) if t.layers.iter().any(|l| l.quick.is_some()))
    }

    fn can_retune_frame_quick(&self, target: Output, program: &Program) -> bool {
        self.token != 0
            && !frame_effects_only(self.link.pid)
            && self.game.is_none()
            && self.stream.is_some()
            && self.nommo.is_none()
            && self.kraken.is_none()
            && self.shared_argb_ports.is_none()
            && linked_frame_quick(self.link.pid, target, &self.program)
            && linked_frame_quick(self.link.pid, target, program)
            && matches!((&self.program, program), (Program::Layers(old), Program::Layers(new))
                if old.reactive() == new.reactive()
                    && old.layers[0].pixels == new.layers[0].pixels
                    && old.layers[0].mask == new.layers[0].mask)
    }

    fn retune_frame_quick(
        &mut self,
        target: Output,
        panel: &Panel,
        group: &Group,
        program: Program,
        routes: &radio::Routes,
    ) -> Result<()> {
        require_management()?;
        ensure!(
            group.replacing.get(&target) == Some(&self.token)
                && group.token != self.token
                && self.can_retune_frame_quick(target, &program),
            "The lighting target changed."
        );
        ensure!(
            self.arrival.is_some()
                && self.arrival == super::units::selected()
                && panel.pid == self.link.pid
                && panel.receiver == routes.get(&panel.pid).copied()
                && panel.receiver == self.link.io.paired_receiver().map(|r| r.0)
                && panel.slot() == self.key.slot()
                && panel.zones.len() == self.zones.len()
                && self
                    .zones
                    .iter()
                    .all(|(id, z)| panel.zones.get(id) == Some(&z.region))
                && self
                    .stream
                    .as_ref()
                    .is_some_and(|s| s.matches_frame_panel(panel))
                && panel.supports(&program),
            "Lighting capabilities changed. Check the device again."
        );
        // No new HID handle, no native mode activation and no re-capture of
        // the original effect. The next frame performs the existing full
        // profile/layout/current-zone checks on this *same* verified link
        // before writing any pixels. A rejected edit leaves this player intact.
        let meter = if program.audio() && self.meter.is_none() {
            Some(meter::open()?)
        } else {
            None
        };
        require_management()?;
        if !program.audio() {
            self.meter = None;
        } else if meter.is_some() {
            self.meter = meter;
        }
        // An explicit Restart sends the same program. Changing parameters
        // keeps the animation clock; choosing a different effect starts it.
        if self.program == program
            || matches!((&self.program, &program), (Program::Layers(old), Program::Layers(new))
                if old.layers[0].kind != new.layers[0].kind)
        {
            self.start = group.start;
        }
        if frame_debug(self.link.pid) {
            eprintln!(
                "[FRAME {:04X}] live retune token={} -> {}",
                self.link.pid, self.token, group.token
            );
        }
        self.program = program;
        if let Some(stream) = &mut self.stream {
            stream.synced = group.targets.len() > 1;
        }
        self.token = group.token;
        self.verified = Instant::now() - Duration::from_secs(1);
        Ok(())
    }

    fn check_previous(
        &self,
        panel: &Panel,
        key: &Profile,
        frames: &BTreeMap<u8, Frame>,
    ) -> Result<()> {
        ensure!(
            self.link.pid == panel.pid
                && &self.key == key
                && self
                    .media_stream()
                    .is_none_or(|s| s.matches_frame_panel(panel))
                && (!self.follows_frame_levels()
                    || (panel.zones.len() == self.zones.len()
                        && self
                            .stream
                            .as_ref()
                            .is_some_and(|s| s.matches_frame_panel(panel))))
                && self.shared_argb_ports.is_none_or(|ports| {
                    panel.map.as_ref().and_then(|m| m.ports) == Some(ports)
                })
                && self.zones.iter().all(|(id, z)| {
                    panel.zones.get(id) == Some(&z.region)
                        && frames.get(id).is_some_and(|&f| {
                            f == z.last
                                || (self.follows_frame_levels() && z.unowned_level_matches(f))
                        })
                }),
            "The previous scene changed. Stop it before replacing it."
        );
        Ok(())
    }

    fn prepare(
        mut link: Link,
        routes: &radio::Routes,
        panel: &Panel,
        group: &Group,
        program: Program,
        prior: Option<&Self>,
    ) -> Result<Self> {
        let arrival = super::units::selected();
        ensure!(
            same_arrival(link.pid, arrival)
                && (!wired::supported(link.pid) || arrival.is_some())
                && prior.is_none_or(|p| p.arrival == arrival),
            "Lighting connection changed"
        );
        let mut elite = None;
        let (mut fresh, key, original, nommo, kraken) = if link.pid == elite_lighting::PID {
            let old = prior
                .map(|p| p.elite.as_deref().context("The lighting target changed."))
                .transpose()?;
            let (panel, playback) = elite::prepare(&mut link, routes, old)?;
            elite = Some(playback);
            (panel, Profile(None), BTreeMap::new(), None, None)
        } else if link.pid == kraken::HUB {
            let (panel, stream) = kraken::prepare(&mut link, routes, prior)?;
            (panel, Profile(None), BTreeMap::new(), None, Some(stream))
        } else if nommo::supported(link.pid) {
            let (panel, stream) = nommo::prepare(&mut link, routes, prior)?;
            (panel, Profile(None), BTreeMap::new(), Some(stream), None)
        } else {
            let (panel, key, original) = Panel::capture_playing(
                &mut link,
                routes,
                prior.map(|p| &p.zones),
                prior.is_some_and(Self::follows_frame_levels),
                false,
            )?;
            (panel, key, original, None, None)
        };
        if let Some(w) = &panel.wiring {
            w.validate(fresh.pid)?;
            fresh.wiring = Some(w.clone());
        }
        // Game frames may use a confirmed custom stream even on devices
        // without the static preset. Token zero cannot come from Studio.
        let custom_game = group.token == 0 && matches!(fresh.lighting_map(), Some((_, true)));
        ensure!(
            panel == &fresh,
            "Lighting capabilities changed. Check the device again."
        );
        // Rebuild the same live program the picker checked, this time from
        // the fresh endpoint. Game streams have their own validated frames.
        let program = if custom_game {
            program
        } else {
            match fresh
                .resolve(&program)
                .context("Lighting capabilities changed. Check the device again.")?
            {
                std::borrow::Cow::Owned(render) => render,
                std::borrow::Cow::Borrowed(_) => program,
            }
        };
        if let Some(old) = prior {
            old.check_previous(&fresh, &key, &original)?;
        }
        // Dedicated players own their own controls and restore points.
        // Never let the generic zone player own those regions.
        let mut stream = if nommo.is_some() || kraken.is_some() || elite.is_some() {
            fresh.zones.clear();
            None
        } else {
            matrix::Stream::create(&fresh, &program)?
        };
        if let Some(stream) = &mut stream {
            stream.synced = group.targets.len() > 1;
        }
        if fresh.zones.iter().any(|(&id, r)| {
            original.get(&id).is_some_and(|f| {
                !super::presets::supported(r.mask, f.color)
                    && super::presets::supported(1 << 4, f.color)
            }) && super::quick_lighting::global_wave_readback(&link, r.tx, id, r.mask)
        }) {
            ensure!(
                stream.is_some(),
                "Global Wave needs a whole-device frame stream for restoration"
            );
        }
        let shared_argb_ports = if fresh.zones.values().any(|r| r.shared_argb) {
            Some(
                fresh
                    .map
                    .as_ref()
                    .and_then(|m| m.ports)
                    .context("Read ARGB ports first")?,
            )
        } else {
            None
        };
        let mut zones = BTreeMap::new();
        for (id, region) in fresh.zones {
            if matches!(&program, Program::Catalog(profile) if !profile.uses(id)) {
                continue;
            }
            if stream.is_none() && matches!(&program,Program::Layers(t) if !t.uses(id)) {
                continue;
            }
            let last = original[&id];
            let mut saved = prior
                .and_then(|p| p.zones.get(&id))
                .map_or(last, |z| z.saved);
            if prior.is_some_and(Self::follows_frame_levels) {
                saved.level = last.level;
            }
            zones.insert(
                id,
                Zone {
                    region,
                    saved,
                    last,
                },
            );
        }
        let meter = program.audio().then(meter::open).transpose()?;
        Ok(Self {
            link,
            arrival,
            key,
            zones,
            token: group.token,
            program,
            start: group.start,
            meter,
            ambient: Default::default(),
            stream,
            shared_argb_ports,
            nommo,
            kraken,
            elite,
            game: None,
            verified: Instant::now(),
            scale: 100,
        })
    }
    fn frame(&mut self) -> Result<()> {
        self.frame_in(&mut ambient::Batch::default())
    }
    fn frame_in(&mut self, batch: &mut ambient::Batch) -> Result<()> {
        let early = self
            .early_check(Instant::now(), false)
            .map(|(_, check)| check);
        self.frame_at(batch, false, early)
    }
    fn frame_at(
        &mut self,
        batch: &mut ambient::Batch,
        solo: bool,
        early: Option<cadence::Check>,
    ) -> Result<()> {
        with_device_target(self.link.pid, || self.frame_managed(batch, solo, early))
    }
    fn frame_managed(
        &mut self,
        batch: &mut ambient::Batch,
        solo: bool,
        early: Option<cadence::Check>,
    ) -> Result<()> {
        require_management()?;
        self.check_arrival()?;
        let at = Instant::now();
        let full = at.duration_since(self.verified) >= Duration::from_secs(1);
        let profile_due = full || early == Some(cadence::Check::Profile);
        let debug = frame_debug(self.link.pid) && self.stream.is_some();
        let result = self.key.check(&mut self.link, profile_due);
        let profile = at.elapsed();
        if debug && let Err(e) = &result {
            eprintln!(
                "[FRAME {:04X}] profile check full={profile_due} FAILED: {e:#}",
                self.link.pid
            );
        }
        result?;
        if profile_due {
            self.verified = Instant::now();
        }
        if self.game.is_some() {
            if let Some(stream) = self.stream.as_mut() {
                stream.timing.clear();
            }
            self.ambient.interrupt();
            return self.game_frame(full);
        }
        let peak = self
            .meter
            .as_mut()
            .map(meter::Meter::frame)
            .transpose()?
            .unwrap_or_default();
        if self.scale == 0 {
            self.ambient.interrupt();
        }
        if !self.ambient.refresh(&mut self.program, self.token, batch)? {
            return Ok(());
        }
        require_management()?;
        if let Some(mouse) = &mut self.elite {
            return elite::show(
                mouse,
                &mut self.link,
                &self.program,
                self.start.elapsed(),
                peak,
            );
        }
        if let Some(s) = &mut self.kraken {
            return s.show(
                &mut self.link,
                &self.program,
                self.start.elapsed(),
                peak,
                self.scale,
                full,
            );
        }
        if let Some(s) = &mut self.nommo {
            let rgb = nommo::render(
                self.link.pid,
                &self.program,
                self.start.elapsed(),
                peak,
                self.scale,
            )?;
            return s.show(&mut self.link, &rgb, full);
        }
        let elapsed = self.start.elapsed();
        if let (Some(stream), Program::Layers(t)) = (&mut self.stream, &self.program) {
            #[cfg(windows)]
            if self.link.pid == strips::USB
                && self.shared_argb_ports.is_some()
                && let Some(fps) = crate::studio::quick::argb_animation_fps(t)
            {
                let level = matrix::Levels {
                    override_level: None,
                    scale: self.scale,
                };
                return stream.fast_frame(
                    &mut self.link,
                    &self.key,
                    &mut self.zones,
                    (t, self.start, fps),
                    level,
                    full,
                );
            }
            let ms = stream.sample_ms(&self.link, t, elapsed, solo);
            let mut data = stream.render(t, ms, peak)?;
            ambient::adjust(t, &mut data);
            let raw = ((u16::from(t.level) * 255 + 50) / 100) as u8;
            let level = matrix::Levels {
                override_level: (!t.layers.iter().any(|l| l.quick.is_some())).then_some(raw),
                scale: self.scale,
            };
            let completed = stream.update(
                &mut self.link,
                &self.key,
                &mut self.zones,
                data,
                Some(level),
                full || early == Some(cadence::Check::Layout),
            )?;
            if let Some(rows) = completed
                && self.scale != 0
                && !self.program.screen()
            {
                stream.timing.record(
                    self.link.pid,
                    self.token,
                    cadence::Cycle {
                        at,
                        interval: t.frame_interval(),
                        profile,
                        full: profile_due,
                        rows,
                    },
                );
            } else {
                stream.timing.clear();
            }
            return Ok(());
        }
        let elapsed = elapsed.as_millis();
        let count = self.zones.len();
        for (i, (&id, zone)) in self.zones.iter_mut().enumerate() {
            let mut frame = match &self.program {
                Program::Catalog(profile) => profile.frame(id, zone.saved)?,
                Program::Zones(_) => bail!("Choose a matching lighting profile"),
                Program::Preset(light) => Frame::from_light(*light),
                Program::Layers(t) if t.local_reactive() => Frame::from_light(
                    t.native_reactive()
                        .context("Reactive needs a compatible keyboard layout")?,
                ),
                Program::Layers(t) => {
                    let mut rgb = t.sample(
                        (elapsed % u128::from(t.length)) as u32,
                        id,
                        i,
                        None,
                        peak.zone(i, count),
                    )?;
                    ambient::adjust(t, &mut rgb);
                    Frame::from_light(Light {
                        effect: 1,
                        level: t.level,
                        rgb,
                        ..Default::default()
                    })
                }
            };
            if matches!(&self.program,Program::Layers(t) if t.layers.iter().any(|l|l.quick.is_some()))
            {
                frame.level = zone.saved.level;
            }
            if let Value::Brightness(level) = frame.level {
                frame.level = Value::Brightness(adaptive::scale(level, self.scale));
            }
            if full || zone.last != frame {
                zone.put(&mut self.link, &self.key, frame)?;
            }
        }
        Ok(())
    }
    fn restore(self) -> Result<()> {
        if !device_pid_allowed(self.link.pid) {
            return Ok(());
        }
        with_device_target(self.link.pid, || self.restore_managed())
    }
    fn restore_managed(mut self) -> Result<()> {
        if let Some(stream) = &mut self.stream {
            stream.stop_fast();
        }
        #[cfg(target_os = "linux")]
        self.ambient.interrupt();
        if management::revoked() {
            return Ok(());
        }
        self.check_arrival()?;
        self.key.check(&mut self.link, true)?;
        if let Some(rgb) = self.game.as_mut().and_then(|g| g.classic.take()) {
            return rgb.stop(&mut self.link);
        }
        if let Some(s) = self.elite.take() {
            return s.stop(&mut self.link);
        }
        if let Some(s) = self.kraken.take() {
            return s.stop(&mut self.link);
        }
        if let Some(s) = self.nommo.take() {
            return s.stop(&mut self.link);
        }
        if wired::supported(self.link.pid) {
            return wired::stop(&mut self.link, self.zones);
        }
        if self.link.pid == kitsune::PID {
            return kitsune::stop(&mut self.link, self.zones);
        }
        // Normally playback can only start with a restorable native receipt.
        // If that receipt is unusable, only an unchanged, owned custom mode
        // may be recovered to an advertised Static preset. Never fall back on
        // a missing profile, an uncertain write or another owner's change.
        for zone in self.zones.values_mut() {
            let r = zone.region;
            let native = if r.shared_argb {
                shared_argb_restorable(r.mask, zone.saved.color)
            } else {
                super::presets::supported(r.mask, zone.saved.color)
                    || (super::quick_lighting::global_wave_readback(&self.link, r.tx, r.id, r.mask)
                        && super::presets::supported(1 << 4, zone.saved.color))
            };
            if !native {
                let fallback = Value::Effect(1, [255; 3]);
                ensure!(
                    zone.last.color == matrix::CUSTOM
                        && super::presets::supported(r.mask, fallback),
                    "No verified native lighting restoration"
                );
                let current = r.read(&mut self.link)?;
                ensure!(
                    current == zone.last || zone.unowned_level_matches(current),
                    "Lighting changed during recovery"
                );
                zone.saved.color = fallback;
            }
        }
        if self.zones.values().any(|z| z.region.shared_argb) {
            return self.restore_shared_argb();
        }
        let follow_levels = self.unowned_frame_levels();
        // Stop can precede the next full check. Recheck the original map
        // before restoring either the custom effect or its brightness.
        let releasing_stream = self.stream.is_some()
            && (self.scale == 0 || recovery_deadline().is_some())
            && self.zones.values().any(|z| z.last.color == matrix::CUSTOM);
        if (follow_levels && self.game.is_some())
            || self.media_stream().is_some()
            || releasing_stream
        {
            self.verify_frame_map()?;
        }
        if follow_levels {
            matrix::follow_unowned_levels(&mut self.link, &mut self.zones)?;
        }
        // Global Wave is a whole-device mode, not an individual-zone
        // preset. Restore it once, after checking every current region.
        if let Some(original) = self.zones.values().next().map(|z| z.saved.color)
            && super::presets::supported(1 << 4, original)
            && self.zones.len() == 3
            && self.zones.values().all(|z| {
                z.saved.color == original
                    && super::quick_lighting::global_wave_readback(
                        &self.link,
                        z.region.tx,
                        z.region.id,
                        z.region.mask,
                    )
            })
        {
            for z in self.zones.values() {
                let actual = z.region.read(&mut self.link)?;
                ensure!(
                    actual == z.last || (follow_levels && z.unowned_level_matches(actual)),
                    "Lighting changed during playback"
                );
            }
            for z in self.zones.values_mut() {
                if z.saved.level != z.last.level {
                    z.put(
                        &mut self.link,
                        &self.key,
                        Frame {
                            level: z.saved.level,
                            color: z.last.color,
                        },
                    )?;
                }
            }
            self.key.check(&mut self.link, true)?;
            if self.zones.values().any(|z| z.last.color != original) {
                let expected: Vec<_> = self
                    .zones
                    .values()
                    .map(|z| (z.region.color(), z.last.color))
                    .collect();
                let key = &self.key;
                super::quick_lighting::global_wave_set(&mut self.link, original, &expected, |l| {
                    key.check(l, true)
                })?;
            }
            for z in self.zones.values() {
                let actual = z.region.read(&mut self.link)?;
                ensure!(
                    actual == z.saved || (follow_levels && actual.color == z.saved.color),
                    "Global Wave restoration not confirmed"
                );
            }
            return Ok(());
        }
        let mut error = None;
        for zone in self.zones.values_mut() {
            if zone.saved != zone.last {
                let result = if follow_levels {
                    zone.restore_color(&mut self.link, &self.key)
                } else {
                    zone.put(&mut self.link, &self.key, zone.saved)
                };
                if let Err(e) = result {
                    error = Some(e);
                }
            }
        }
        error.map_or(Ok(()), Err)
    }
    fn restore_shared_argb(&mut self) -> Result<()> {
        let ids = self.zones.keys().copied().collect::<Vec<_>>();
        let region = self.zones.values().next().context("No ARGB ports")?.region;
        let ports = self
            .shared_argb_ports
            .context("Missing ARGB restore layout")?;
        ensure!(
            strips::Ports::read(&mut self.link)?.playback_inventory() == ports,
            "ARGB wiring changed"
        );
        let mask = shared_argb_mask(&mut self.link, region.tx, &ids)?;
        let original = self.zones.values().next().unwrap().saved.color;
        let last = self.zones.values().next().unwrap().last.color;
        ensure!(
            shared_argb_restorable(mask, original)
                && self.zones.values().all(|z| {
                    z.region.shared_argb
                        && z.region.mask == mask
                        && z.saved.color == original
                        && z.last.color == last
                }),
            "Shared ARGB effect changed"
        );
        // The aggregate effect applies to every port. Do not restore it
        // over an external change or a newly connected port.
        for z in self.zones.values() {
            ensure!(
                z.region.read(&mut self.link)? == z.last,
                "ARGB lighting changed"
            );
        }
        for z in self.zones.values_mut() {
            if z.saved.level != z.last.level {
                z.put(
                    &mut self.link,
                    &self.key,
                    Frame {
                        level: z.saved.level,
                        color: last,
                    },
                )?;
            }
        }
        if original != last {
            self.key.check(&mut self.link, true)?;
            ensure!(
                shared_argb_mask(&mut self.link, region.tx, &ids)? == mask
                    && strips::Ports::read(&mut self.link)?.playback_inventory() == ports,
                "ARGB lighting capabilities changed"
            );
            for z in self.zones.values() {
                ensure!(
                    z.region.read(&mut self.link)? == z.last,
                    "ARGB lighting changed"
                );
            }
            let data = super::presets::data(0, 0, original)?;
            verified_set(&mut self.link, region.tx, (15, 2), &data, |l| {
                ensure!(
                    read_shared_argb(l, region.tx, mask)? == original,
                    "ARGB controller did not confirm restoration"
                );
                Ok(())
            })?;
        }
        for z in self.zones.values() {
            ensure!(
                z.region.read(&mut self.link)? == z.saved,
                "ARGB restoration not confirmed"
            );
        }
        Ok(())
    }
    fn original(&self, c: Control, value: &mut Value) {
        if let Some(game) = &self.elite {
            game.original(c, value);
        }
        for zone in self.zones.values() {
            if c == zone.region.level() && *value == zone.last.level {
                *value = zone.saved.level;
            }
            if c == zone.region.color() && *value == zone.last.color {
                *value = zone.saved.color;
            }
        }
    }
}
#[derive(Default)]
pub struct Bank {
    players: BTreeMap<Output, Player>,
    fire: BTreeMap<u16, fire::Player>,
    cooler: Option<Box<cooler::Cooler>>,
    dock_readings: BTreeMap<u16, dock::Reading>,
    headset: Option<Box<headset_lighting::Player>>,
}
impl Bank {
    // No effect readback. Only an explicit, device-scoped review can
    // claim these outputs. Never add them to Panel, Group or game routes.
    pub fn start_fire(
        &mut self,
        request: fire::Review,
        token: u64,
        evidence: &mut Option<super::WriteEvidence>,
    ) -> Result<()> {
        *evidence = Some(super::WriteEvidence::NotSent);
        let pid = request.unit().pid;
        ensure!(
            !self.active_pids().any(|p| p == pid),
            "Another lighting session is active"
        );
        let player = fire::Player::start(request, token, evidence)?;
        self.fire.insert(pid, player);
        Ok(())
    }
    pub fn fire_power(&mut self, blocked: bool, generation: u64) {
        self.fire
            .retain(|_, p| !blocked && p.generation == generation);
    }

    // Manual only. Keep the paired editor receipt out of Panel and Group
    // so no profile, startup rule, game or imported scene can start GATT.
    fn check_headset(&self, pid: u16) -> Result<()> {
        ensure!(
            self.headset.is_none() && !self.players.contains_key(&Output::Product(pid)),
            "Another lighting session is active"
        );
        Ok(())
    }
    pub fn test_headset_colors(
        &mut self,
        editor: &mut Session,
        review: headset_lighting::Review,
    ) -> Result<headset_lighting::Sample> {
        let pid = review.unit().pid;
        self.check_headset(pid)?;
        let (player, sample) = headset_lighting::Player::sample(editor, review)?;
        self.headset = Some(Box::new(player));
        Ok(sample)
    }
    pub fn start_headset(
        &mut self,
        editor: &mut Session,
        sample: headset_lighting::Sample,
        token: u64,
        scene: crate::studio::Timeline,
    ) -> Result<()> {
        let pid = sample.unit().pid;
        self.check_headset(pid)?;
        let player = headset_lighting::Player::start(editor, sample, token, scene)?;
        self.headset = Some(Box::new(player));
        Ok(())
    }
    pub fn headset_playing(&self, unit: Unit) -> bool {
        self.headset.as_ref().is_some_and(|p| p.unit() == unit)
    }
    pub fn has_headset(&self) -> bool {
        self.headset.is_some()
    }
    pub fn stop_headset(&mut self) -> Result<()> {
        self.headset.take().map_or(Ok(()), |player| player.stop())
    }
    fn check_headset_timer(&mut self) -> Result<()> {
        if let Some(player) = self.headset.take_if(|player| player.release_due()) {
            player.finish_timer()?;
        }
        Ok(())
    }
    /// Do not stream during suspend or resume an old manual opt-in. The
    /// original subscription must still verify before any wake-time restore.
    pub fn headset_power(&mut self, blocked: bool, generation: u64) -> Result<()> {
        if let Some(player) = self
            .headset
            .take_if(|p| p.ends_on_wake(blocked, generation))
        {
            return player.stop();
        }
        // The timer must also advance when other requests keep the
        // worker busy instead of entering its regular frame loop.
        self.check_headset_timer()
    }
    #[cfg(any(test, feature = "test-support"))]
    pub(in crate::catalog) fn test_headset(&mut self, p: headset_lighting::Player) {
        self.headset = Some(Box::new(p));
    }

    // Only verified USB ARGB quick animations with unscaled hardware levels
    // can accept an in-place edit. Other scenes retain normal handoff rules.
    pub fn argb_live_levels(&self, edits: &[super::Change]) -> bool {
        !edits.is_empty() && self.players.values().any(|p| {
            p.link.pid == strips::USB && p.shared_argb_ports.is_some()
                && p.stream.is_some() && p.game.is_none() && p.scale == 100
                && matches!(&p.program, Program::Layers(t) if crate::studio::quick::argb_animation_fps(t).is_some())
                && edits.iter().all(|e| e.pid == strips::USB
                    && matches!((e.previous, e.next), (Value::Brightness(_), Value::Brightness(_)))
                    && p.zones.values().any(|z| z.region.level() == e.control))
        })
    }

    pub fn change_argb_live_levels(
        &mut self,
        edits: &[super::Change],
        attempted: &mut bool,
    ) -> Result<()> {
        require_management()?;
        ensure!(
            self.argb_live_levels(edits),
            "No matching live ARGB session"
        );
        let p = self
            .players
            .values_mut()
            .find(|p| p.link.pid == strips::USB && p.shared_argb_ports.is_some())
            .context("Missing ARGB session")?;
        p.key.check(&mut p.link, true)?;
        ensure!(
            Some(strips::Ports::read(&mut p.link)?.playback_inventory()) == p.shared_argb_ports,
            "ARGB wiring changed"
        );
        matrix::verify_shared_argb_current(&mut p.link, &p.zones)?;
        for e in edits {
            let z = p
                .zones
                .values()
                .find(|z| z.region.level() == e.control)
                .context("Missing ARGB zone")?;
            ensure!(
                z.saved.level == e.previous && z.last.level == e.previous,
                "ARGB brightness changed since the last read"
            );
        }
        // Keep the timeline and its original effect. The newly confirmed
        // hardware level becomes the restore baseline, not a temporary scale.
        for e in edits {
            let z = p
                .zones
                .values_mut()
                .find(|z| z.region.level() == e.control)
                .context("Missing ARGB zone")?;
            *attempted = true;
            z.put(
                &mut p.link,
                &p.key,
                Frame {
                    level: e.next,
                    color: z.last.color,
                },
            )?;
            z.saved.level = z.last.level;
        }
        Ok(())
    }
    pub fn probe(&mut self, pid: u16, routes: &radio::Routes) -> Result<Panel> {
        let result = self.probe_current(pid, routes);
        if frame_debug(pid)
            && let Err(e) = &result
        {
            eprintln!("[FRAME {pid:04X}] lighting inspection FAILED: {e:#}");
        }
        result
    }

    fn probe_current(&mut self, pid: u16, routes: &radio::Routes) -> Result<Panel> {
        if pid == hanbo::PID
            && let Some(cooler) = &self.cooler
        {
            return cooler.probe();
        }
        let Some(player) = self.players.values_mut().find(|p| p.link.pid == pid) else {
            return Panel::probe(pid, routes);
        };
        // The user can open Studio after a game entered custom mode. Check
        // our exact handle, profile and last values without interrupting it.
        ensure!(
            player.link.io.paired_receiver().map(|r| r.0) == routes.get(&pid).copied(),
            "Lighting connection changed"
        );
        if player.nommo.is_some() {
            return nommo::probe(&mut player.link, routes);
        }
        if player.kraken.is_some() {
            return kraken::probe(&mut player.link, routes);
        }
        if let Some(mouse) = player.elite.as_deref() {
            return Ok(elite::prepare(&mut player.link, routes, Some(mouse))?.0);
        }
        let follow_levels = player.follows_frame_levels();
        let (panel, key, frames) = Panel::capture_playing(
            &mut player.link,
            routes,
            Some(&player.zones),
            follow_levels,
            false,
        )?;
        player.check_previous(&panel, &key, &frames)?;
        if follow_levels {
            for (&id, z) in &mut player.zones {
                z.follow_level(frames[&id]);
            }
        }
        Ok(panel)
    }

    pub fn relinquish(&mut self) {
        for p in self
            .players
            .values()
            .filter(|p| frame_debug(p.link.pid) && p.stream.is_some())
        {
            eprintln!(
                "[FRAME {:04X}] token={} relinquished (lighting management disabled)",
                p.link.pid, p.token
            );
        }
        self.players.clear();
        self.fire.clear();
        self.headset = None;
        if let Some(mut cooler) = self.cooler.take() {
            cooler.relinquish();
        }
    }
    /// Stop sampling before a game or dimmer is released. Either cleanup
    /// can fail before the player is removed, or render another frame.
    pub fn interrupt_ambient(&mut self, token: u64, only: Option<Output>) {
        for (&target, p) in &mut self.players {
            if p.token == token && only.is_none_or(|t| t == target) {
                p.ambient.interrupt();
            }
        }
    }
    pub fn interrupt_all_ambient(&mut self) {
        for player in self.players.values_mut() {
            player.ambient.interrupt();
        }
    }
    pub fn active_pids(&self) -> impl Iterator<Item = u16> + '_ {
        self.players
            .values()
            .map(|p| p.link.pid)
            .chain(self.cooler.iter().map(|_| hanbo::PID))
            .chain(self.fire.keys().copied())
            .chain(self.headset.iter().map(|p| p.unit().pid))
    }
    pub fn tokens(&self) -> impl Iterator<Item = (Output, u64)> + '_ {
        self.players
            .iter()
            .map(|(t, p)| (*t, p.token))
            .chain(
                self.fire
                    .iter()
                    .map(|(&pid, p)| (Output::Product(pid), p.token)),
            )
            .chain(self.cooler.iter().map(|c| (cooler::TARGET, c.token)))
            .chain(
                self.headset
                    .iter()
                    .map(|p| (Output::Product(p.unit().pid), p.token)),
            )
            .filter(|(_, token)| *token != 0)
    }
    /// Shortest interval any active controller program needs between frames.
    /// Ambient asks for its selected rate; a game, stream or profile program
    /// keeps the default interval.
    pub fn frame_interval(&self) -> Duration {
        let cooler = self.cooler.as_ref().map(|c| {
            if c.game.is_some() {
                crate::live_effects::FRAME
            } else {
                c.program.frame_interval()
            }
        });
        let players = self.players.values().filter_map(|p| {
            // A matrix stream can itself be the Ambient player.
            // Only a game override replaces its timeline.
            if p.game.is_some() {
                Some(crate::live_effects::FRAME)
            } else if p.nommo.is_some()
                || p.kraken.is_some()
                || p.stream.is_some()
                || matches!(&p.program, Program::Layers(t) if !t.local_reactive())
            {
                #[cfg(windows)]
                if p.stream.as_ref().is_some_and(matrix::Stream::fast_active) {
                    return None;
                }
                Some(argb_quick_interval(
                    p.link.pid,
                    p.shared_argb_ports.is_some() && p.stream.is_some(),
                    &p.program,
                ))
            } else {
                None
            }
        });
        let paired = (self.headset.is_some()).then_some(headset_lighting::INTERVAL);
        FrameDeadline::interval(
            cooler
                .into_iter()
                .chain(players)
                .chain(paired)
                .chain((!self.fire.is_empty()).then_some(crate::live_effects::FRAME)),
        )
    }

    /// Only a bank of direct, rate-controlled Quick Effects can count USB
    /// time towards its frame budget. Keep a fifth of a frame free even on
    /// overrun, without adding another nearly full frame to every transfer.
    /// This does not change row spacing or any profile or ownership checks.
    pub fn fast_matrix(&self) -> bool {
        self.cooler.is_none()
            && self.headset.is_none()
            && self.fire.is_empty()
            && !self.players.is_empty()
            && self.players.values().all(|p| {
                p.direct_quick() && p.program.frame_interval() < crate::live_effects::FRAME
            })
    }

    /// A native read starts after verification. Waking a full interval
    /// after the previous tick's *start* can be just too early and lose a
    /// whole frame. Never shorten USB quiet time or delay another effect.
    pub(crate) fn frame_deadline(&self, earliest: Instant) -> FrameDeadline {
        if self.cooler.is_some() || !self.fire.is_empty() {
            return FrameDeadline::ordinary(earliest);
        }
        FrameDeadline::native(
            earliest,
            self.players.values().map(|player| {
                if player.game.is_some() || player.nommo.is_some() || player.kraken.is_some() {
                    return None;
                }
                Some((
                    player.token,
                    player.ambient.native_deadline(&player.program)?,
                ))
            }),
        )
    }
    pub fn animated(&self) -> bool {
        !self.fire.is_empty()
            || self.cooler.is_some()
            || self.headset.is_some()
            || self.players.values().any(|p| {
                p.game.is_some()
                    || p.nommo.is_some()
                    || p.kraken.is_some()
                    || p.stream.is_some()
                    || matches!(&p.program, Program::Layers(t) if !t.local_reactive())
            })
    }
    pub fn retain(&mut self, ids: &[u16]) {
        self.fire.retain(|id, _| ids.contains(id));
        self.headset.take_if(|p| !ids.contains(&p.unit().pid));
        self.players.retain(|_, p| {
            let keep = ids.contains(&p.link.pid);
            if !keep && frame_debug(p.link.pid) && p.stream.is_some() {
                eprintln!(
                    "[FRAME {:04X}] token={} dropped by inventory/ownership retain; no restore",
                    p.link.pid, p.token
                );
            }
            keep
        });
        if !ids.contains(&hanbo::PID)
            && let Some(mut cooler) = self.cooler.take()
        {
            // The old handle no longer authorizes a custom-mode reset on drop.
            cooler.relinquish();
        }
    }
    pub fn overlay(&self, pid: u16, session: &mut Session, rows: &mut Readings) {
        let Some(p) = self
            .players
            .values()
            .find(|p| p.link.pid == pid && p.key.id() == session.2)
        else {
            return;
        };
        if let Some((l, allowed)) = &mut session.0
            && l.pid == pid
        {
            for (c, v) in allowed {
                p.original(*c, v);
            }
            for (c, v) in rows {
                if let Ok(v) = v {
                    p.original(*c, v);
                }
            }
        }
    }
    pub fn start(
        &mut self,
        group: &Group,
        routes: &radio::Routes,
        arrivals: &BTreeMap<u16, Unit>,
    ) -> Result<()> {
        self.start_in(group, routes, arrivals, &mut AmbientBatch::default())
    }
    /// One explicit Start can include both catalog and dedicated players.
    /// Share its samples and its single opportunity to open a portal.
    pub fn start_in(
        &mut self,
        group: &Group,
        routes: &radio::Routes,
        arrivals: &BTreeMap<u16, Unit>,
        batch: &mut AmbientBatch,
    ) -> Result<()> {
        ensure!(
            group.token != 0 && !group.targets.is_empty(),
            "No lighting destination"
        );
        for program in group.targets.values() {
            program.require_live_buttons()?;
        }
        // A single Quick Effects edit does not replace its owned frame
        // player. The group still carries the checked arrival and previous
        // token, and the normal frame tick retains its restore baseline.
        if group.targets.len() == 1
            && let Some((&target, program)) = group.targets.iter().next()
            && let Output::Product(model) = target
            && let Some(player) = self.players.get_mut(&target)
            && player.can_retune_frame_quick(target, program)
        {
            let panel = group.panels.get(&model).context("Inspect lighting first")?;
            let unit = *arrivals
                .get(&panel.pid)
                .context("Refresh the lighting device.")?;
            return Scope::Device(unit)
                .run(|| player.retune_frame_quick(target, panel, group, program.clone(), routes));
        }
        let mut next = BTreeMap::new();
        let mut lights = None;
        for (&target, program) in &group.targets {
            require_management()?;
            let Output::Product(model) = target else {
                continue;
            };
            let panel = group.panels.get(&model).context("Inspect lighting first")?;
            // A grouped preview may open several transports. Pin each one
            // to its own physical arrival, including any input stream.
            let unit = *arrivals
                .get(&panel.pid)
                .context("Refresh the lighting device.")?;
            let scope = Scope::Device(unit);
            if target == cooler::TARGET {
                lights = Some(Box::new(scope.run(|| {
                    cooler::Cooler::prepare(self.cooler.as_deref(), panel, group, program)
                })?));
                continue;
            }
            let prior = self.players.get(&target);
            ensure!(
                PRODUCTS.get(&panel.pid).is_some_and(|p| p.model == model)
                    && prior.map(|p| p.token) == group.replacing.get(&target).copied()
                    && prior.is_none_or(|p| p.token != group.token),
                "The lighting target changed."
            );
            let mut selected = program.clone();
            self.prepare_dock(panel.pid, &mut selected)?;
            let p = scope.run(|| {
                Player::prepare(
                    open(panel.pid, routes)?,
                    routes,
                    panel,
                    group,
                    selected,
                    prior,
                )
            })?;
            next.insert(target, p);
        }
        for (t, mut player) in next {
            require_management()?;
            let attempt = (|| {
                if let Some(mut old) = self.players.remove(&t) {
                    old.zones.retain(|id, _| !player.zones.contains_key(id));
                    if player.nommo.is_some() {
                        // prepare transferred the checked mode and release duty.
                        old.nommo = None;
                    }
                    if player.kraken.is_some() {
                        old.kraken = None;
                    }
                    if player.elite.is_some() {
                        old.elite = None;
                    }
                    old.restore()?;
                }
                player.frame_in(batch)
            })();
            if let Err(e) = attempt {
                // Revocation transfers ownership without restoring the
                // old colors. The worker relinquishes all remaining players.
                require_management()?;
                let own = player.restore();
                let others = self.stop(Some(group.token), None, None);
                if own.is_err() || others.is_err() {
                    return Err(e).context("Scene interrupted. Check device lighting");
                }
                return Err(e);
            }
            if frame_debug(player.link.pid) && player.stream.is_some() {
                eprintln!(
                    "[FRAME {:04X}] token={} started receiver={:?} slot={:?} zones={:?}",
                    player.link.pid,
                    player.token,
                    player.link.io.paired_receiver().map(|r| r.0),
                    player.key.id(),
                    player.zones.keys().collect::<Vec<_>>()
                );
            }
            self.players.insert(t, player);
        }
        if let Some(mut scene) = lights {
            require_management()?;
            if let Err(err) = scene.activate(self.cooler.as_deref_mut()) {
                let before = self.cooler.take().map(|mut v| v.stop()).transpose();
                let failed = scene.stop();
                let rest = self.stop(Some(group.token), None, None);
                if failed.is_err() || before.is_err() || rest.is_err() {
                    return Err(err).context("Scene interrupted. Check device lighting");
                }
                return Err(err);
            }
            self.cooler = Some(scene);
        }
        Ok(())
    }
    pub fn stop(
        &mut self,
        token: Option<u64>,
        target: Option<Output>,
        pid: Option<u16>,
    ) -> Result<()> {
        let mut error = None;
        self.fire.retain(|&id, player| {
            target.is_some_and(|t| t != Output::Product(id))
                || token.is_some_and(|t| t != player.token)
                || pid.is_some_and(|p| p != id)
        });
        if target.is_none_or(|t| t == cooler::TARGET)
            && pid.is_none_or(|n| n == hanbo::PID)
            && let Some(mut l) = self.cooler.take_if(|p| token.is_none_or(|t| p.token == t))
        {
            error = l.stop().err();
        }
        for (t, p) in self.players.extract_if(.., |t, p| {
            target.is_none_or(|o| o == *t)
                && token.is_none_or(|id| p.token == id)
                && pid.is_none_or(|id| p.link.pid == id)
        }) {
            if frame_debug(p.link.pid) && p.stream.is_some() {
                eprintln!(
                    "[FRAME {:04X}] token={} stop requested token={token:?} target={target:?} pid={pid:?}",
                    p.link.pid, p.token
                );
            }
            if let Err(e) = p.restore() {
                error = Some(e.context(format!("Stopped lighting for {}", t.name())));
            }
        }
        if let Some(p) = self.headset.take_if(|p| {
            let id = p.unit().pid;
            target.is_none_or(|o| o == Output::Product(id))
                && token.is_none_or(|t| p.token == t)
                && pid.is_none_or(|n| id == n)
        }) && let Err(e) = p.stop()
        {
            error = Some(e);
        }
        error.map_or(Ok(()), Err)
    }
    pub fn tick(&mut self) -> Result<()> {
        self.tick_in(&mut AmbientBatch::default())
    }
    pub fn tick_in(&mut self, batch: &mut AmbientBatch) -> Result<()> {
        let solo = self.cooler.is_none()
            && self.fire.is_empty()
            && self.headset.is_none()
            && self.players.len() == 1;
        let mut error = None;
        let mut restore_failure = None;
        if let Some(l) = self.cooler.as_mut()
            && let Err(e) = l.frame()
        {
            error = Some(e.context("Stopped cooler lighting"));
            restore_failure = l.stop().err();
            self.cooler = None;
        }
        let early = self.next_check(Instant::now());
        for (_, p) in self.players.extract_if(.., |t, p| {
            match p.frame_at(
                batch,
                solo,
                early
                    .filter(|(target, _)| target == t)
                    .map(|(_, check)| check),
            ) {
                Ok(()) => {
                    #[cfg(target_os = "linux")]
                    if error.is_none() {
                        error = p.ambient.take_warning();
                    }
                    false
                }
                Err(e) => {
                    if frame_debug(p.link.pid) && p.stream.is_some() {
                        eprintln!(
                            "[FRAME {:04X}] token={} elapsed_ms={} FIRST FAILURE: {e:#}",
                            p.link.pid,
                            p.token,
                            p.start.elapsed().as_millis()
                        );
                    }
                    error = Some(e.context(format!("Stopped lighting for {}", t.name())));
                    true
                }
            }
        }) {
            let pid = p.link.pid;
            let token = p.token;
            let debug = frame_debug(pid) && p.stream.is_some();
            match p.restore() {
                Ok(()) => {
                    if debug {
                        eprintln!("[FRAME {pid:04X}] token={token} RESTORE OK");
                    }
                }
                Err(e) => {
                    if debug {
                        eprintln!("[FRAME {pid:04X}] token={token} RESTORE FAILED: {e:#}");
                    }
                    restore_failure = Some(e.context("Check device lighting before playing again"));
                }
            }
        }
        self.fire.retain(|&pid, player| match player.frame() {
            Ok(()) => true,
            Err(e) => {
                error.get_or_insert_with(|| {
                    e.context(format!(
                        "Stopped lighting for {}",
                        Output::Product(pid).name()
                    ))
                });
                false
            }
        });
        if let Err(failure) = self.check_headset_timer() {
            restore_failure = Some(failure);
        }
        if let Some(player) = self.headset.as_mut()
            && let Err(e) = player.frame()
        {
            error = Some(e);
            if let Err(failure) = self.stop_headset() {
                restore_failure = Some(failure);
            }
        }
        restore_failure.or(error).map_or(Ok(()), Err)
    }
}

#[cfg(test)]
mod mode_tests;

// Another controller makes exactly the requested change while the device
// rejects our command. Keep the simulated hardware state, but replace our
// first matching SET acknowledgement with a definitive refusal.
#[cfg(test)]
pub(super) fn matching_refusal(link: Link, command: [u8; 2]) -> Link {
    use crate::link::Transport;
    struct Refuse(Box<dyn Transport>, Option<[u8; 2]>);
    impl Transport for Refuse {
        fn send(&mut self, data: &[u8; 90]) -> Result<()> {
            self.0.send(data)
        }
        fn recv(&mut self) -> Result<[u8; 90]> {
            let mut reply = self.0.recv()?;
            if self.1 == Some([reply[6], reply[7]]) {
                reply[0] = 3;
                self.1 = None;
            }
            Ok(reply)
        }
    }
    assert!(command[1] < 128 && link.io.paired_receiver().is_none());
    Link {
        pid: link.pid,
        io: Box::new(Refuse(link.io, Some(command))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{catalog::tests::fake, studio::Timeline};
    #[test]
    fn edition_orange_is_an_explicit_single_backlight_gesture() {
        use crate::catalog::{quick_lighting::Plan, system::static_frame};
        let pid = 0x029f;
        let mut backlight = Region::new(31, 5, 0x10f);
        backlight.edition_orange = true;
        let lid = Region::new(31, 4, 0x10f);
        let rows = [
            (backlight.level(), Value::Brightness(120)),
            (lid.level(), Value::Brightness(100)),
        ];
        let mut panel = Panel {
            pid,
            receiver: None,
            slot: None,
            wiring: None,
            zones: [(5, backlight), (4, lid)].into(),
            map: Some(matrix::Map {
                id: 1,
                frames: Err(matrix::FrameIssue::ZonesOnly),
                ports: None,
            }),
        };
        assert!(Plan::edition_orange(0x02b7, &rows, &panel).is_none());
        assert!(Plan::edition_orange(pid, &rows[1..], &panel).is_none());
        if static_frame::edition_candidate(pid) {
            let plan = Plan::edition_orange(pid, &rows, &panel).unwrap();
            assert!(plan.confirmation().contains("#FF2300"));
            assert!(plan.write_only());
            assert!(plan.observed_edits().is_empty());
            assert!(plan.live_edits().is_empty());
        }
        panel.map.as_mut().unwrap().id = 9;
        assert!(Plan::edition_orange(pid, &rows, &panel).is_none());
        panel.map.as_mut().unwrap().id = 1;
        panel.zones.get_mut(&5).unwrap().edition_orange = false;
        assert!(Plan::edition_orange(pid, &rows, &panel).is_none());
    }

    pub(super) fn fixture() -> Result<(Group, Panel, Player)> {
        let routes = radio::Routes::new();
        let mut l = fake(0xf2c);
        let (panel, _, _) = Panel::capture(&mut l, &routes)?;
        assert_eq!(
            panel.labels().map(|(id, _)| id).collect::<Vec<_>>(),
            [26, 28]
        );
        let mut t = Timeline {
            level: 10,
            ..Default::default()
        };
        t.layers[0].mask.insert(26);
        let program = Program::Layers(t);
        let group = Group {
            pid: 0,
            slot: 0,
            token: 7,
            targets: BTreeMap::from([(Output::Product(l.pid), program.clone())]),
            panels: BTreeMap::from([(l.pid, panel.clone())]),
            start: Instant::now(),
            replacing: BTreeMap::new(),
        };
        let player = Player::prepare(l, &routes, &panel, &group, program, None)?;
        Ok((group, panel, player))
    }
    #[test]
    fn timeline_output_uses_only_selected_advertised_zones_and_editors_keep_original_raw_values()
    -> Result<()> {
        let (_, panel, mut p) = fixture()?;
        assert_eq!(p.zones.len(), 1);
        let region = panel.zones[&26];
        let original = p.zones[&26].saved;
        let other = panel.zones[&28].read(&mut p.link)?;
        p.frame()?;
        let mut now = region.read(&mut p.link)?;
        assert_eq!(now.level, Value::Brightness(26));
        assert_eq!(other, panel.zones[&28].read(&mut p.link)?);
        assert_eq!(original.level, Value::Brightness(127));
        p.original(region.level(), &mut now.level);
        p.original(region.color(), &mut now.color);
        assert_eq!(original, now);
        let mut bank = Bank::default();
        let t = Output::Product(panel.pid);
        bank.players.insert(t, p);
        bank.stop(Some(1), None, None)?;
        bank.stop(Some(7), Some(Output::Mouse), None)?;
        assert_eq!(bank.tokens().collect::<Vec<_>>(), [(t, 7)]);
        bank.stop(Some(7), Some(t), None)?;
        assert!(bank.players.is_empty());
        Ok(())
    }
    #[test]
    fn unsupported_effects_do_not_play_and_external_levels_are_not_overwritten() -> Result<()> {
        let (_, panel, mut p) = fixture()?;
        let r = panel.zones[&26];
        assert!(!panel.supports(&Program::Preset(Light {
            effect: 2,
            ..Default::default()
        })));
        p.frame()?;
        r.level().write_at(
            &mut p.link,
            0,
            Value::Brightness(26),
            Value::Brightness(230),
        )?;
        let zone = p.zones.get_mut(&26).unwrap();
        assert!(zone.put(&mut p.link, &p.key, zone.saved).is_err());
        assert_eq!(r.read(&mut p.link)?.level, Value::Brightness(230));
        Ok(())
    }
    #[test]
    fn live_preset_restore_is_exact_and_rejects_unknown_options() -> Result<()> {
        let mut l = fake(0xa4);
        let (panel, profile, values) = Panel::capture(&mut l, &Default::default())?;
        let r = panel.zones[&10];
        let saved = values[&10];
        let mut z = Zone {
            region: r,
            last: saved,
            saved,
        };
        z.put(&mut l, &profile, Frame::from_light(Light::default()))?;
        assert_ne!(saved, r.read(&mut l)?);
        z.put(&mut l, &profile, saved)?;
        assert_eq!(saved, r.read(&mut l)?);
        l.request(r.tx, 15, 2, 6, &[0, 10, 3, 1, 0, 0])?;
        assert!(Panel::capture(&mut l, &Default::default()).is_err());
        Ok(())
    }
    #[test]
    fn argb_quick_cadence_is_faster_only_for_verified_animated_usb_streams() {
        use crate::live_effects::FRAME;
        use crate::studio::{Layer, Timeline, quick::Live};
        let make = |kind| {
            let mut layer = Layer::new(kind, 4000);
            layer.quick = Some(Live::default());
            Program::Layers(Timeline {
                layers: vec![layer],
                ..Default::default()
            })
        };
        for kind in [
            Kind::Wave,
            Kind::Tidal,
            Kind::Starlight,
            Kind::Spectrum,
            Kind::Breathing,
            Kind::Wheel,
        ] {
            let program = make(kind);
            assert_eq!(
                argb_quick_interval(strips::USB, true, &program),
                ARGB_QUICK_FRAME
            );
            assert_eq!(argb_quick_interval(strips::USB, false, &program), FRAME);
            assert_eq!(argb_quick_interval(strips::WIRELESS, true, &program), FRAME);
        }
        for kind in [Kind::Static, Kind::Audio] {
            assert_eq!(argb_quick_interval(strips::USB, true, &make(kind)), FRAME);
        }
        let mut mixed = make(Kind::Wave);
        let Program::Layers(t) = &mut mixed else {
            unreachable!()
        };
        let mut static_layer = Layer::new(Kind::Static, 4000);
        static_layer.quick = Some(Live::default());
        t.layers.push(static_layer);
        assert_eq!(
            argb_quick_interval(strips::USB, true, &mixed),
            ARGB_QUICK_FRAME
        );
        let Program::Layers(t) = &mut mixed else {
            unreachable!()
        };
        t.layers.last_mut().unwrap().kind = Kind::Audio;
        assert_eq!(argb_quick_interval(strips::USB, true, &mixed), FRAME);
        let Program::Layers(t) = &mut mixed else {
            unreachable!()
        };
        let ambient = t.layers.last_mut().unwrap();
        ambient.kind = Kind::Static;
        ambient.quick = Some(Live {
            screen: Some(crate::studio::quick::Area([0, 0, 100, 100])),
            ..Default::default()
        });
        assert_eq!(
            argb_quick_interval(strips::USB, true, &mixed),
            mixed.frame_interval()
        );
        assert_eq!(
            argb_quick_interval(strips::USB, true, &Program::Layers(Timeline::default())),
            FRAME
        );
        assert_eq!(
            FrameDeadline::interval([ARGB_QUICK_FRAME, FRAME].into_iter()),
            FRAME
        );
    }

    #[test]
    fn shared_argb_accepts_only_exact_unadvertised_wave() -> Result<()> {
        let mask = 0x103;
        let wave = decode_shared_argb(&[0, 0, 4, 1, 40, 0], mask)?;
        assert!(shared_argb_restorable(mask, wave));
        assert!(!super::super::presets::supported(mask, wave));
        for raw in [
            vec![0, 0, 4, 0, 40, 0],
            vec![0, 0, 4, 1, 99, 0],
            vec![0, 0, 4, 1, 40, 0, 0],
            vec![0, 26, 4, 1, 40, 0],
            vec![1, 0, 4, 1, 40, 0],
            vec![0, 0, 3, 0, 0, 0],
        ] {
            assert!(decode_shared_argb(&raw, mask).is_err(), "{raw:?}");
        }
        Ok(())
    }

    #[test]
    fn shared_argb_wave_is_captured_and_restored_once_for_all_ports() -> Result<()> {
        use crate::link::{EditWrite, Transport};
        use std::{cell::RefCell, rc::Rc};
        struct State {
            effect: Vec<u8>,
            status: Option<u8>,
            writes: Vec<Vec<u8>>,
            reads: Vec<(u8, u8, u8)>,
        }
        struct Mock {
            state: Rc<RefCell<State>>,
            reply: [u8; 90],
        }
        impl Transport for Mock {
            fn send(&mut self, b: &[u8; 90]) -> Result<()> {
                assert_eq!(b[1], 0x3f);
                let mut r = *b;
                r[0] = 2;
                let mut state = self.state.borrow_mut();
                if b[7] & 0x80 != 0 {
                    state.reads.push((b[6], b[7], b[9]));
                }
                let value = match (b[6], b[7]) {
                    (15, 0x80) => vec![0, 0x19, 3, 6, 80],
                    (0, 0xb5) => vec![3, 6, 0, 3, 0, 0, 0, 0, 0, 8, 0, 6, 0, 74],
                    (15, 0x88) => vec![6, 26, 6, 27, 12, 28, 12, 29, 8, 30, 6, 31, 24],
                    (15, 0x81) if b[8] == 0 => vec![0, 0, 1, 8],
                    (15, 0x82) if b[9] == 0 => state.effect.clone(),
                    (15, 0x82) => {
                        r[0] = 5;
                        vec![]
                    }
                    (15, 0x84) => vec![0, b[9], 240],
                    (15, 2) => {
                        let data = b[8..8 + usize::from(b[5])].to_vec();
                        assert_eq!(&data[..2], &[0, 0]);
                        state.writes.push(data.clone());
                        state.effect = data;
                        r[0] = state.status.take().unwrap_or(2);
                        vec![]
                    }
                    _ => panic!("unexpected ARGB packet {:?}", &b[5..11]),
                };
                r[5] = value.len() as u8;
                r[8..8 + value.len()].copy_from_slice(&value);
                r[88] = r[2..88].iter().fold(0, |a, b| a ^ b);
                self.reply = r;
                Ok(())
            }
            fn recv(&mut self) -> Result<[u8; 90]> {
                Ok(self.reply)
            }
        }
        let wave = vec![0, 0, 4, 1, 40, 0];
        let state = Rc::new(RefCell::new(State {
            effect: wave.clone(),
            status: None,
            writes: vec![],
            reads: vec![],
        }));
        let mut link = Link {
            pid: strips::USB,
            io: Box::new(Mock {
                state: state.clone(),
                reply: [0; 90],
            }),
        };
        let (panel, key, saved) = Panel::capture(&mut link, &Default::default())?;
        assert_eq!(
            panel.zones.keys().copied().collect::<Vec<_>>(),
            [26, 29, 30, 31]
        );
        assert!(panel.zones.values().all(|r| r.shared_argb
            && r.color()
                == (Control::Effect {
                    tx: 0x3f,
                    zone: 0,
                    mask: 0x103
                })));
        assert_eq!(panel.lighting_map(), Some((0, true)));
        assert_eq!(
            saved[&26].color,
            Value::Preset(super::super::presets::Preset::Wave {
                direction: 1,
                rate: 40
            })
        );
        assert!(state.borrow().writes.is_empty());
        assert!(!super::super::presets::supported(0x103, saved[&26].color));
        assert!(!panel.supports(&Program::Preset(Light::default())));
        let map = panel.port_map().unwrap();
        let prefs = crate::product::Preferences::from([
            (
                super::super::presets::port_key(None, "Quick Effect"),
                crate::product::Preference::Choice("Static".into()),
            ),
            (
                super::super::presets::port_key(None, "Color"),
                crate::product::Preference::Color([0, 255, 0]),
            ),
        ]);
        let program =
            crate::studio::quick::make(strips::USB, &[26, 29, 30, 31], Some(&map), |k| {
                prefs.get(k)
            })?;
        assert!(panel.supports(&program));
        #[cfg(windows)]
        {
            let Program::Layers(t) = &program else {
                unreachable!()
            };
            let image = matrix::render_argb(t, &map, &[26, 29, 30, 31], 0)?;
            let ports = panel.map.as_ref().unwrap().ports.unwrap();
            for i in 0..6 {
                let row = &image[i * 80 * 3..(i + 1) * 80 * 3];
                let length = usize::from(ports.length(i)) * 3;
                assert!(row[..length].chunks_exact(3).all(|rgb| rgb == [0, 255, 0]));
                assert!(row[length..].iter().all(|&v| v == 0));
            }
        }
        let mut zones = BTreeMap::new();
        for (&id, &region) in &panel.zones {
            let saved = saved[&id];
            zones.insert(
                id,
                Zone {
                    region,
                    saved,
                    last: saved,
                },
            );
        }
        let ack = link.request(0x3f, 15, 2, 6, &[0, 0, 8, 0, 0, 0]);
        matrix::confirm_shared_argb_activation(&mut link, &mut zones, ack)?;
        assert!(zones.values().all(|z| z.last.color == matrix::CUSTOM));
        let custom = vec![0, 0, 8, 0, 0, 0];
        assert_eq!(
            state.borrow().writes.as_slice(),
            std::slice::from_ref(&custom)
        );
        state.borrow_mut().reads.clear();
        let regions = zones.iter().map(|(&id, z)| (id, z.region)).collect();
        assert_eq!(matrix::probe(&mut link, &regions), panel.map);
        {
            let state = state.borrow();
            for (class, command) in [(15, 0x80), (0, 0xb5), (15, 0x88)] {
                assert_eq!(
                    state
                        .reads
                        .iter()
                        .filter(|&&(c, cmd, _)| (c, cmd) == (class, command))
                        .count(),
                    1
                );
            }
        }
        state.borrow_mut().reads.clear();
        matrix::verify_shared_argb_current(&mut link, &zones)?;
        assert_eq!(
            state.borrow().reads,
            [
                (15, 0x84, 26),
                (15, 0x84, 29),
                (15, 0x84, 30),
                (15, 0x84, 31),
                (15, 0x82, 0),
            ]
        );
        state.borrow_mut().effect = vec![0, 0, 0, 0, 0, 0];
        assert!(matrix::verify_shared_argb_current(&mut link, &zones).is_err());
        assert_eq!(
            state.borrow().writes.as_slice(),
            std::slice::from_ref(&custom)
        );
        state.borrow_mut().effect = custom.clone();
        let mut player = Player {
            link,
            arrival: None,
            key,
            zones,
            token: 1,
            program: Program::Preset(Light::default()),
            start: Instant::now(),
            verified: Instant::now(),
            scale: 100,
            meter: None,
            ambient: Default::default(),
            stream: None,
            shared_argb_ports: panel.map.as_ref().and_then(|m| m.ports),
            nommo: None,
            kraken: None,
            elite: None,
            game: None,
        };
        // An external mode must not be overwritten during Stop.
        state.borrow_mut().effect = vec![0, 0, 0, 0, 0, 0];
        assert!(player.restore_shared_argb().is_err());
        assert_eq!(
            state.borrow().writes.as_slice(),
            std::slice::from_ref(&custom)
        );
        state.borrow_mut().effect = custom.clone();
        player.restore_shared_argb()?;
        assert_eq!(state.borrow().writes, [custom.clone(), wave.clone()]);
        assert_eq!(state.borrow().effect, wave);
        assert_eq!(panel.argb_native_mask(), Some(0x103));
        let solid = Value::Effect(1, [0, 255, 0]);
        assert!(panel.argb_native_plan(solid).is_some());
        assert!(panel.argb_native_plan(saved[&26].color).is_none());
        let ports = panel.map.as_ref().unwrap().ports.unwrap();
        let mut progress = EditWrite::NotSent;
        assert!(
            set_argb_native(
                &mut player.link,
                ports,
                0x10b,
                solid,
                &mut progress,
                |_| Ok(())
            )
            .is_err()
        );
        assert!(progress == EditWrite::NotSent);
        set_argb_native(&mut player.link, ports, 0x103, solid, &mut progress, |_| {
            Ok(())
        })?;
        assert!(progress == EditWrite::Acknowledged);
        assert_eq!(
            state.borrow().effect,
            super::super::presets::data(0, 0, solid)?
        );
        // The simulated register reaches the same color even if a
        // second controller set it. Only a timeout can use that readback.
        for status in [3, 4, 5] {
            state.borrow_mut().effect = wave.clone();
            state.borrow_mut().status = Some(status);
            progress = EditWrite::NotSent;
            let result =
                set_argb_native(&mut player.link, ports, 0x103, solid, &mut progress, |_| {
                    Ok(())
                });
            assert!(progress == EditWrite::Attempted);
            assert_eq!(result.is_ok(), status == 4);
        }
        let count = state.borrow().writes.len();
        progress = EditWrite::NotSent;
        set_argb_native(&mut player.link, ports, 0x103, solid, &mut progress, |_| {
            Ok(())
        })?;
        assert!(progress == EditWrite::NotSent);
        assert_eq!(state.borrow().writes.len(), count);
        state.borrow_mut().effect = vec![0, 0, 8, 0, 0, 0];
        assert!(
            set_argb_native(
                &mut player.link,
                ports,
                0x103,
                solid,
                &mut progress,
                |_| Ok(())
            )
            .is_err()
        );
        assert!(progress == EditWrite::NotSent);
        assert_eq!(state.borrow().writes.len(), count);
        // Explicit recovery may exit orphaned Custom mode. Normal native
        // edits above must continue to reject that same mode.
        reset_static_on(&mut player.link, &Default::default())?;
        assert_eq!(state.borrow().writes.len(), count + 1);
        assert_eq!(
            state.borrow().effect,
            super::super::presets::data(0, 0, Value::Effect(1, [255; 3]))?
        );
        for status in [3, 4, 5] {
            for reset in [false, true] {
                let count = state.borrow().writes.len();
                state.borrow_mut().effect = custom.clone();
                state.borrow_mut().status = Some(status);
                let result = if reset {
                    reset_static_on(&mut player.link, &Default::default())
                } else {
                    player.restore_shared_argb()
                };
                assert_eq!(
                    result.is_ok(),
                    status == 4,
                    "reset={reset}, status={status}"
                );
                assert_eq!(state.borrow().writes.len(), count + 1);
            }
        }
        Ok(())
    }

    #[test]
    fn saved_links_have_stable_keys() {
        let example = BTreeMap::from([
            (Output::Mouse, "a"),
            (Output::Dock, "b"),
            (Output::Product(0xf2c), "c"),
        ]);
        let text = serde_json::to_string(&example).unwrap();
        assert_eq!(text, r#"{"Mouse":"a","Dock":"b","Product-0F2C":"c"}"#);
        assert_eq!(example, serde_json::from_str(&text).unwrap());
    }
}

#[cfg(test)]
mod frame_quick_tests {
    use super::*;
    use crate::product::{Preference, Preferences};

    #[test]
    fn frame_quick_requires_verified_layout_and_prefers_native_effects() {
        for pid in [0x00aa, 0x00ab, 0x00cc, 0x00cd] {
            let model = PRODUCTS[&pid].model;
            let mut panel = Panel {
                pid,
                receiver: None,
                slot: None,
                zones: [1, 4, 10]
                    .into_iter()
                    .map(|id| (id, Region::new(0x1f, id, 0x12f)))
                    .collect(),
                map: Some(matrix::Map {
                    id: 0,
                    frames: Ok(matrix::Coverage::Full),
                    ports: None,
                }),
                wiring: None,
            };
            let mut prefs = Preferences::from([
                ("Quick Effect".into(), Preference::Choice("Fire".into())),
                ("Animation frame rate".into(), Preference::Number(20)),
            ]);
            let program = panel.quick_frame(|k| prefs.get(k)).unwrap();
            assert_eq!(program.frame_interval(), Duration::from_millis(50));
            assert!(program.frame_quick_startup_safe(Output::Product(model)));
            assert!(panel.supports(&program));
            let fire = Program::Preset(Light {
                effect: 8,
                ..Default::default()
            });
            assert!(panel.supports(&fire), "Studio Fire on {pid:04X}");
            prefs.insert(
                "Quick Effect".into(),
                Preference::Choice("Spectrum Cycling".into()),
            );
            assert!(panel.quick_frame(|k| prefs.get(k)).is_none());
            prefs.insert("Quick Effect".into(), Preference::Choice("Wave".into()));
            assert!(panel.quick_frame(|k| prefs.get(k)).is_none());
            prefs.insert("Quick Effect".into(), Preference::Choice("Tidal".into()));
            assert!(panel.quick_frame(|k| prefs.get(k)).is_some());
            panel.map.as_mut().unwrap().frames = Err(FrameIssue::NoCustomFrame);
            assert!(panel.quick_frame(|k| prefs.get(k)).is_none());
            assert!(!panel.supports(&fire));
        }
    }

    // A parameter change must not perform any USB transactions, open a
    // new transport, capture CUSTOM as the restore value, or reset phase.
    #[test]
    fn frame_quick_retune_preserves_transport_clock_and_restore_baseline() -> Result<()> {
        struct NoIo;
        impl crate::link::Transport for NoIo {
            fn send(&mut self, _: &[u8; 90]) -> Result<()> {
                panic!("retune must not send a hardware packet")
            }
            fn recv(&mut self) -> Result<[u8; 90]> {
                panic!("retune must not read a hardware packet")
            }
        }
        let pid = 0x00cc;
        let target = Output::Product(pid);
        let unit = Unit::new(pid, b"quick-frame", 1);
        let panel = Panel {
            pid,
            receiver: None,
            slot: None,
            zones: [1, 4, 10]
                .into_iter()
                .map(|id| (id, Region::new(0x1f, id, 0x12f)))
                .collect(),
            map: Some(matrix::Map {
                id: 0,
                frames: Ok(matrix::Coverage::Full),
                ports: None,
            }),
            wiring: None,
        };
        let choice = Preference::Choice("Starlight".into());
        let make = |rgb| {
            let color = Preference::Color(rgb);
            panel
                .quick_frame(|k| match k {
                    "Quick Effect" => Some(&choice),
                    "Color" => Some(&color),
                    _ => None,
                })
                .unwrap()
        };
        let previous = make([32, 64, 128]);
        let edited = make([255, 20, 10]);
        assert_ne!(previous, edited);
        let saved = Frame {
            color: Value::Effect(3, [0; 3]),
            level: Value::Brightness(84),
        };
        let last = Frame {
            color: matrix::CUSTOM,
            ..saved
        };
        let zones = panel
            .zones
            .iter()
            .map(|(&id, &region)| {
                (
                    id,
                    Zone {
                        region,
                        saved,
                        last,
                    },
                )
            })
            .collect();
        let start = Instant::now() - Duration::from_secs(2);
        let stream = matrix::Stream::create(&panel, &previous)?.unwrap();
        let player = Player {
            link: Link {
                pid,
                io: Box::new(NoIo),
            },
            arrival: Some(unit),
            key: Profile(None),
            zones,
            token: 7,
            program: previous,
            start,
            verified: Instant::now(),
            scale: 100,
            meter: None,
            ambient: Default::default(),
            stream: Some(stream),
            shared_argb_ports: None,
            nommo: None,
            kraken: None,
            elite: None,
            game: None,
        };
        let mut bank = Bank::default();
        bank.players.insert(target, player);
        let group = Group {
            pid,
            slot: 0,
            token: 8,
            targets: [(target, edited.clone())].into(),
            replacing: [(target, 7)].into(),
            panels: [(pid, panel)].into(),
            start: Instant::now(),
        };
        let routes = radio::Routes::new();
        let arrivals = [(pid, unit)].into();
        let wrong_arrival = [(pid, Unit::new(pid, b"quick-frame", 2))].into();
        assert!(bank.start(&group, &routes, &wrong_arrival).is_err());
        assert_eq!(bank.players[&target].token, 7);
        bank.start(&group, &routes, &arrivals)?;
        let p = &bank.players[&target];
        assert_eq!(p.token, 8);
        assert_eq!(p.start, start);
        assert_eq!(p.program, edited);
        assert!(p.verified.elapsed() >= Duration::from_secs(1));
        assert!(p.zones.values().all(|z| z.saved == saved && z.last == last));
        assert!(bank.start(&group, &routes, &arrivals).is_err());
        let mut restart = group;
        restart.token = 9;
        restart.replacing.insert(target, 8);
        bank.start(&restart, &routes, &arrivals)?;
        assert_eq!(bank.players[&target].start, restart.start);
        assert!(
            bank.players[&target]
                .zones
                .values()
                .all(|z| z.saved == saved && z.last == last)
        );
        Ok(())
    }

    #[test]
    fn frame_quick_is_not_restricted_to_basilisk() {
        let pid = 0x0c04;
        let panel = Panel {
            pid,
            receiver: None,
            slot: None,
            zones: [(5, Region::new(0x3f, 5, 0x10b))].into(),
            map: Some(matrix::Map {
                id: 0,
                frames: Ok(matrix::Coverage::Full),
                ports: None,
            }),
            wiring: None,
        };
        let choice = Preference::Choice("Starlight".into());
        let color = Preference::Color([20, 80, 200]);
        let program = panel
            .quick_frame(|k| match k {
                "Quick Effect" => Some(&choice),
                "Color" => Some(&color),
                _ => None,
            })
            .unwrap();
        assert!(panel.supports(&program));
        assert!(program.frame_quick_startup_safe(Output::Product(pid)));
    }
}
