//! Volatile lighting on catalog devices. Generic devices must advertise
//! every region and effect needed for playback and restoration. Frame-only
//! devices with a known layout and release sequence have dedicated players.
pub mod adaptive;
pub mod ambient;
#[cfg(target_os = "linux")]
pub use crate::screencast::consent::{remember_display, set_remember_display};
pub use ambient::Batch as AmbientBatch;
pub use ambient::{
    Display as AmbientDisplay, Monitor, Options as AmbientOptions, available as ambient_available,
    configured_plan as ambient_layers, monitors, plan as ambient_plan, select_display,
};
mod cooler;
mod device_management;
pub mod dock;
mod game;
mod kraken;
pub(crate) use device_management::target as device_target;
pub use device_management::{
    DeviceLighting, device_lighting_allowed, device_lighting_pending, device_lighting_routes,
    device_pid_allowed, finish_device_lighting, install_device_lighting, with_device_lighting,
    with_device_target,
};
mod management;
pub use management::{MANAGEMENT_DISABLED, with_management};
pub(crate) use management::{
    require_device_management, require_management, require_transport_management,
};
mod matrix;
pub use matrix::FrameIssue;
pub(crate) use matrix::supports_edition;
pub(super) mod nommo;
mod port;
mod profile;
pub use profile::ProfileLighting;
mod reactive;
use super::hanbo;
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Region {
    tx: u8,
    id: u8,
    mask: u16,
    // Some older controllers reuse the same zone ID for different shapes.
    // This belongs to the checked session, never to a saved lighting profile.
    legacy_size: Option<(u8, u8)>,
}
impl Region {
    fn new(tx: u8, id: u8, mask: u16) -> Self {
        Self {
            tx,
            id,
            mask,
            legacy_size: None,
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
            zone: self.id,
            mask: self.mask,
        }
    }
    fn read(self, l: &mut Link) -> Result<Frame> {
        let level = self.level().read_at(l, 0)?;
        let color = self.color().read_at(l, 0)?;
        ensure!(
            color == matrix::CUSTOM || super::presets::supported(self.mask, color),
            "Zone {} needs a restorable quick effect",
            self.id
        );
        Ok(Frame { level, color })
    }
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

pub fn candidate(pid: u16) -> bool {
    pid == hanbo::PID
        || pid == kraken::HUB
        || nommo::supported(pid)
        || addresses(pid).next().is_some()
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
    (pid != kraken::HUB && candidate(pid)) || super::nxp::known(pid)
}
fn open(pid: u16, routes: &radio::Routes) -> Result<Link> {
    ensure!(candidate(pid), "No Chroma discovery endpoint");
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
            frames: frames.then_some(()).ok_or(FrameIssue::ZonesOnly),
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
        Self::capture_playing(l, routes, None)
    }
    fn capture_playing(
        l: &mut Link,
        routes: &radio::Routes,
        prior: Option<&BTreeMap<u8, Zone>>,
    ) -> Result<(Self, Profile, BTreeMap<u8, Frame>)> {
        let pid = l.pid;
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
            for region in found {
                let Control::Zone { zone, .. } = region else {
                    bail!("Invalid region")
                };
                let Control::Effect { mask, .. } = effect_control(l, tx, zone)? else {
                    bail!("Invalid effect list")
                };
                let r = Region {
                    tx,
                    id: zone,
                    mask,
                    legacy_size,
                };
                ensure!(zones.insert(zone, r).is_none(), "Ambiguous lighting zone");
                let frame = r.read(l)?;
                ensure!(
                    frame.color != matrix::CUSTOM
                        || prior
                            .and_then(|zones| zones.get(&zone))
                            .is_some_and(|z| z.last == frame),
                    "Stop the other lighting controller before using Studio"
                );
                original.insert(zone, frame);
            }
        }
        ensure!(!zones.is_empty(), "No restorable zone");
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
        self.map.as_ref().ok_or(FrameIssue::UnknownLayout)?.frames
    }
    pub fn labels(&self) -> impl Iterator<Item = (u8, &'static str)> + '_ {
        self.zones.values().map(|r| {
            (
                r.id,
                if self.pid == hanbo::PID {
                    cooler::label(r.id)
                } else if self.pid == kraken::HUB {
                    "Headset"
                } else if nommo::supported(self.pid) {
                    nommo::label(r.id)
                } else {
                    r.color().label().trim_end_matches(" effect")
                },
            )
        })
    }
    pub fn supports(&self, program: &Program) -> bool {
        match program {
            Program::Catalog(profile) => profile.supported(self),
            Program::Zones(_) => false,
            Program::Preset(l) => {
                l.effect <= 3
                    && !(l.effect == 2 && l.random)
                    && l.level <= 100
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
                    } else if t.reactive() {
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
    fn put(&mut self, l: &mut Link, key: &Profile, target: Frame) -> Result<()> {
        let r = self.region;
        ensure!(
            r.read(l)? == self.last,
            "Zone {} changed in another controller",
            r.id
        );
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
            key.check(l, false)?;
            r.verify_legacy(l)?;
            let ack = control.write_at(l, 0, before, next);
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
    peak: f32,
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
    nommo: Option<nommo::Stream>,
    kraken: Option<kraken::Stream>,
    game: Option<game::Layer>,
}
impl Player {
    fn check_previous(
        &self,
        panel: &Panel,
        key: &Profile,
        frames: &BTreeMap<u8, Frame>,
    ) -> Result<()> {
        ensure!(
            self.link.pid == panel.pid
                && &self.key == key
                && self.zones.iter().all(|(id, z)| {
                    panel.zones.get(id) == Some(&z.region) && frames.get(id) == Some(&z.last)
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
        let (mut fresh, key, original, nommo, kraken) = if link.pid == kraken::HUB {
            ensure!(group.token != 0, "Unexpected headset lighting target");
            let (panel, stream) = kraken::prepare(&mut link, routes, prior)?;
            (panel, Profile(None), BTreeMap::new(), None, Some(stream))
        } else if nommo::supported(link.pid) {
            let (panel, stream) = nommo::prepare(&mut link, routes, prior)?;
            (panel, Profile(None), BTreeMap::new(), Some(stream), None)
        } else {
            let (panel, key, original) =
                Panel::capture_playing(&mut link, routes, prior.map(|p| &p.zones))?;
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
            panel == &fresh && (custom_game || fresh.supports(&program)),
            "Lighting capabilities changed. Check the device again."
        );
        if let Some(old) = prior {
            old.check_previous(&fresh, &key, &original)?;
        }
        // The speaker and headset targets have dedicated frame protocols.
        // Never let the generic zone player own those regions.
        let stream = if nommo.is_some() || kraken.is_some() {
            fresh.zones.clear();
            None
        } else {
            matrix::Stream::create(&fresh, &program)?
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
            let saved = prior
                .and_then(|p| p.zones.get(&id))
                .map_or(last, |z| z.saved);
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
            key,
            zones,
            token: group.token,
            program,
            start: group.start,
            meter,
            ambient: Default::default(),
            stream,
            nommo,
            kraken,
            game: None,
            verified: Instant::now(),
            scale: 100,
        })
    }
    fn frame(&mut self) -> Result<()> {
        self.frame_in(&mut ambient::Batch::default())
    }
    fn frame_in(&mut self, batch: &mut ambient::Batch) -> Result<()> {
        with_device_target(self.link.pid, || self.frame_managed(batch))
    }
    fn frame_managed(&mut self, batch: &mut ambient::Batch) -> Result<()> {
        require_management()?;
        let full = self.verified.elapsed() >= Duration::from_secs(1);
        self.key.check(&mut self.link, full)?;
        if full {
            self.verified = Instant::now();
        }
        if self.game.is_some() {
            self.ambient.interrupt();
            return self.game_frame(full);
        }
        let peak = self
            .meter
            .as_mut()
            .map(meter::Meter::peak)
            .transpose()?
            .unwrap_or(0.);
        if self.scale == 0 {
            self.ambient.interrupt();
        }
        if !self.ambient.refresh(&mut self.program, self.token, batch)? {
            return Ok(());
        }
        require_management()?;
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
        let elapsed = self.start.elapsed().as_millis();
        if let (Some(stream), Program::Layers(t)) = (&mut self.stream, &self.program) {
            let mut data = stream.render(t, (elapsed % u128::from(t.length)) as u32, peak)?;
            ambient::adjust(t, &mut data);
            let raw = ((u16::from(t.level) * 255 + 50) / 100) as u8;
            let level = matrix::Levels {
                override_level: (!t.layers.iter().any(|l| l.quick.is_some())).then_some(raw),
                scale: self.scale,
            };
            return stream.update(
                &mut self.link,
                &self.key,
                &mut self.zones,
                data,
                Some(level),
                full,
            );
        }
        for (i, (&id, zone)) in self.zones.iter_mut().enumerate() {
            let mut frame = match &self.program {
                Program::Catalog(profile) => profile.frame(id, zone.saved)?,
                Program::Zones(_) => bail!("Choose a matching lighting profile"),
                Program::Preset(light) => Frame::from_light(*light),
                Program::Layers(t) if t.reactive() => Frame::from_light(
                    t.native_reactive()
                        .context("Reactive needs a compatible keyboard layout")?,
                ),
                Program::Layers(t) => {
                    let mut rgb =
                        t.sample((elapsed % u128::from(t.length)) as u32, id, i, None, peak)?;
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
        #[cfg(target_os = "linux")]
        self.ambient.interrupt();
        if management::revoked() {
            return Ok(());
        }
        self.key.check(&mut self.link, true)?;
        if let Some(s) = self.kraken.take() {
            return s.stop(&mut self.link);
        }
        if let Some(s) = self.nommo.take() {
            return s.stop(&mut self.link);
        }
        let mut error = None;
        for zone in self.zones.values_mut() {
            if zone.saved != zone.last
                && let Err(e) = zone.put(&mut self.link, &self.key, zone.saved)
            {
                error = Some(e);
            }
        }
        error.map_or(Ok(()), Err)
    }
    fn original(&self, c: Control, value: &mut Value) {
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
pub struct Bank(
    BTreeMap<Output, Player>,
    Option<Box<cooler::Cooler>>,
    BTreeMap<u16, dock::Reading>,
);
impl Bank {
    pub fn probe(&mut self, pid: u16, routes: &radio::Routes) -> Result<Panel> {
        if pid == hanbo::PID
            && let Some(cooler) = &self.1
        {
            return cooler.probe();
        }
        let Some(player) = self.0.values_mut().find(|p| p.link.pid == pid) else {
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
        let (panel, key, frames) =
            Panel::capture_playing(&mut player.link, routes, Some(&player.zones))?;
        player.check_previous(&panel, &key, &frames)?;
        Ok(panel)
    }

    pub fn relinquish(&mut self) {
        self.0.clear();
        if let Some(mut cooler) = self.1.take() {
            cooler.relinquish();
        }
    }
    /// Stop sampling before a game or dimmer is released. Either cleanup
    /// can fail before the player is removed, or render another frame.
    pub fn interrupt_ambient(&mut self, token: u64, only: Option<Output>) {
        for (&target, p) in &mut self.0 {
            if p.token == token && only.is_none_or(|t| t == target) {
                p.ambient.interrupt();
            }
        }
    }
    pub fn interrupt_all_ambient(&mut self) {
        for player in self.0.values_mut() {
            player.ambient.interrupt();
        }
    }
    pub fn tokens(&self) -> impl Iterator<Item = (Output, u64)> + '_ {
        self.0
            .iter()
            .map(|(t, p)| (*t, p.token))
            .chain(self.1.iter().map(|c| (cooler::TARGET, c.token)))
            .filter(|(_, token)| *token != 0)
    }
    /// Shortest interval any active controller program needs between frames.
    /// Ambient asks for its selected rate; a game, stream or profile program
    /// keeps the default interval.
    pub fn frame_interval(&self) -> Duration {
        let cooler = self.1.as_ref().map(|c| {
            if c.game.is_some() {
                crate::live_effects::FRAME
            } else {
                c.program.frame_interval()
            }
        });
        let players = self.0.values().filter_map(|p| {
            // A matrix stream can itself be the Ambient player.
            // Only a game override replaces its timeline.
            if p.game.is_some() {
                Some(crate::live_effects::FRAME)
            } else if p.nommo.is_some()
                || p.kraken.is_some()
                || p.stream.is_some()
                || matches!(&p.program, Program::Layers(t) if !t.reactive())
            {
                Some(p.program.frame_interval())
            } else {
                None
            }
        });
        FrameDeadline::interval(cooler.into_iter().chain(players))
    }

    /// A native read starts after verification. Waking a full interval
    /// after the previous tick's *start* can be just too early and lose a
    /// whole frame. Never shorten USB quiet time or delay another effect.
    pub(crate) fn frame_deadline(&self, earliest: Instant) -> FrameDeadline {
        if self.1.is_some() {
            return FrameDeadline::ordinary(earliest);
        }
        FrameDeadline::native(
            earliest,
            self.0.values().map(|player| {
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
        self.1.is_some()
            || self.0.values().any(|p| {
                p.game.is_some()
                    || p.nommo.is_some()
                    || p.kraken.is_some()
                    || p.stream.is_some()
                    || matches!(&p.program, Program::Layers(t) if !t.reactive())
            })
    }
    pub fn retain(&mut self, ids: &[u16]) {
        self.0.retain(|_, p| ids.contains(&p.link.pid));
        if !ids.contains(&hanbo::PID)
            && let Some(mut cooler) = self.1.take()
        {
            // The old handle no longer authorizes a custom-mode reset on drop.
            cooler.relinquish();
        }
    }
    pub fn overlay(&self, pid: u16, session: &mut Session, rows: &mut Readings) {
        let Some(p) = self
            .0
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
                    cooler::Cooler::prepare(self.1.as_deref(), panel, group, program)
                })?));
                continue;
            }
            let prior = self.0.get(&target);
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
                if let Some(mut old) = self.0.remove(&t) {
                    old.zones.retain(|id, _| !player.zones.contains_key(id));
                    if player.nommo.is_some() {
                        // prepare transferred the checked mode and release duty.
                        old.nommo = None;
                    }
                    if player.kraken.is_some() {
                        old.kraken = None;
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
            self.0.insert(t, player);
        }
        if let Some(mut scene) = lights {
            require_management()?;
            if let Err(err) = scene.activate(self.1.as_deref_mut()) {
                let before = self.1.take().map(|mut v| v.stop()).transpose();
                let failed = scene.stop();
                let rest = self.stop(Some(group.token), None, None);
                if failed.is_err() || before.is_err() || rest.is_err() {
                    return Err(err).context("Scene interrupted. Check device lighting");
                }
                return Err(err);
            }
            self.1 = Some(scene);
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
        if target.is_none_or(|t| t == cooler::TARGET)
            && pid.is_none_or(|n| n == hanbo::PID)
            && let Some(mut l) = self.1.take_if(|p| token.is_none_or(|t| p.token == t))
        {
            error = l.stop().err();
        }
        for (t, p) in self.0.extract_if(.., |t, p| {
            target.is_none_or(|o| o == *t)
                && token.is_none_or(|id| p.token == id)
                && pid.is_none_or(|id| p.link.pid == id)
        }) {
            if let Err(e) = p.restore() {
                error = Some(e.context(format!("Stopped lighting for {}", t.name())));
            }
        }
        error.map_or(Ok(()), Err)
    }
    pub fn tick(&mut self) -> Result<()> {
        self.tick_in(&mut AmbientBatch::default())
    }
    pub fn tick_in(&mut self, batch: &mut AmbientBatch) -> Result<()> {
        let mut error = None;
        let mut restore_failure = None;
        if let Some(l) = self.1.as_mut()
            && let Err(e) = l.frame()
        {
            error = Some(e.context("Stopped cooler lighting"));
            restore_failure = l.stop().err();
            self.1 = None;
        }
        for (_, p) in self.0.extract_if(.., |t, p| match p.frame_in(batch) {
            Ok(()) => {
                #[cfg(target_os = "linux")]
                if error.is_none() {
                    error = p.ambient.take_warning();
                }
                false
            }
            Err(e) => {
                error = Some(e.context(format!("Stopped lighting for {}", t.name())));
                true
            }
        }) {
            if let Err(e) = p.restore() {
                restore_failure = Some(e.context("Check device lighting before playing again"));
            }
        }
        restore_failure.or(error).map_or(Ok(()), Err)
    }
}

#[cfg(test)]
mod mode_tests;
#[cfg(test)]
mod tests {
    use super::*;
    use crate::{catalog::tests::fake, studio::Timeline};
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
        bank.0.insert(t, p);
        bank.stop(Some(1), None, None)?;
        bank.stop(Some(7), Some(Output::Mouse), None)?;
        assert_eq!(bank.tokens().collect::<Vec<_>>(), [(t, 7)]);
        bank.stop(Some(7), Some(t), None)?;
        assert!(bank.0.is_empty());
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
