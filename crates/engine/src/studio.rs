//! Layered lighting. The editor, game links and live effects all sample the
//! same timeline. Live button input is isolated in `trigger::session`.
pub mod ambient;
mod audio;
mod layers;
mod motion;
mod orientation;
pub use orientation::{Instance, Orientation};
mod preset;
pub use preset::Playback;
mod reactive;
pub use reactive::{Press, REACTIVE_DURATIONS};
pub mod trigger;
pub use trigger::Trigger;
pub mod quick;
use motion::Motion;
pub mod exchange;
pub mod layout;
use crate::model::{Light, Target};
use anyhow::{Result, ensure};
pub use layers::Folder;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

pub type Rgb = [u8; 3];

/// One hour, matching the Chroma animation file limit. Playback evaluates
/// the current frame directly and never expands the timeline into samples.
pub const MAX_LENGTH: u32 = 3_600_000;
const LEGACY_LENGTH: u32 = 300_000;

/// Audio Meter gain in percent. A peak of 1/8 reaches full scale at 800%.
pub const MAX_AUDIO_GAIN: u16 = 800;
// Older builds reject all desktop settings if a saved layer or preset exceeds
// 200%. Leave that field readable and only store the excess on boosted scenes.
const LEGACY_AUDIO_GAIN: u16 = 200;

fn split_audio_gain(percent: u16) -> (u16, Option<u16>) {
    if percent > LEGACY_AUDIO_GAIN {
        (LEGACY_AUDIO_GAIN, Some(percent - LEGACY_AUDIO_GAIN))
    } else {
        (percent, None)
    }
}

fn valid_audio_gain(base: u16, extra: Option<u16>) -> bool {
    match extra {
        None => (1..=LEGACY_AUDIO_GAIN).contains(&base),
        Some(n) => {
            base == LEGACY_AUDIO_GAIN && (1..=MAX_AUDIO_GAIN - LEGACY_AUDIO_GAIN).contains(&n)
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Blend {
    #[default]
    Normal,
    Add,
    Multiply,
    Screen,
    Lighten,
    Darken,
}
impl Blend {
    pub const ALL: [Self; 6] = [
        Self::Normal,
        Self::Add,
        Self::Multiply,
        Self::Screen,
        Self::Lighten,
        Self::Darken,
    ];
    fn composite(self, a: Rgb, b: Rgb, opacity: u8) -> Rgb {
        let c = std::array::from_fn(|i| {
            let (x, y) = (a[i] as u16, b[i] as u16);
            (match self {
                Self::Normal => y,
                Self::Add => (x + y).min(255),
                Self::Multiply => (x * y + 127) / 255,
                Self::Screen => 255 - ((255 - x) * (255 - y) + 127) / 255,
                Self::Lighten => x.max(y),
                Self::Darken => x.min(y),
            }) as u8
        });
        lerp(a, c, opacity as f32 / 100.)
    }
}
fn lerp(a: Rgb, b: Rgb, t: f32) -> Rgb {
    std::array::from_fn(|i| {
        (a[i] as f32 + (b[i] as f32 - a[i] as f32) * t.clamp(0., 1.)).round() as u8
    })
}
/// Two unrelated angles for each light. Evenly stepped seeds make neighboring
/// keys twinkle together. Light 0, which the timeline strip shows, stays at 0.
fn scatter(index: usize) -> [f32; 2] {
    let mut h = (index as u32).wrapping_mul(0x9E37_79B9);
    h ^= h >> 16;
    h = h.wrapping_mul(0x85EB_CA6B);
    h ^= h >> 13;
    [h & 0xffff, h >> 16].map(|v| v as f32 / 65536. * std::f32::consts::TAU)
}
pub(crate) fn rainbow(phase: f32) -> Rgb {
    const HUES: [Rgb; 7] = [
        [255, 0, 0],
        [255, 255, 0],
        [0, 255, 0],
        [0, 255, 255],
        [0, 0, 255],
        [255, 0, 255],
        [255, 0, 0],
    ];
    let t = phase.rem_euclid(1.) * 6.;
    let i = (t as usize).min(5);
    lerp(HUES[i], HUES[i + 1], t.fract())
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Kind {
    #[default]
    Gradient,
    Static,
    Breathing,
    Spectrum,
    Wave,
    Wheel,
    Reactive,
    Ripple,
    Starlight,
    Fire,
    Tidal,
    Battery,
    Audio,
}
impl Kind {
    pub const ALL: [Self; 13] = [
        Self::Gradient,
        Self::Static,
        Self::Breathing,
        Self::Spectrum,
        Self::Wave,
        Self::Wheel,
        Self::Reactive,
        Self::Ripple,
        Self::Starlight,
        Self::Fire,
        Self::Tidal,
        Self::Battery,
        Self::Audio,
    ];
    pub fn label(self) -> &'static str {
        match self {
            Self::Gradient => "Gradient",
            Self::Static => "Static",
            Self::Breathing => "Breathing",
            Self::Spectrum => "Spectrum",
            Self::Wave => "Wave",
            Self::Wheel => "Wheel",
            Self::Reactive => "Reactive",
            Self::Ripple => "Ripple",
            Self::Starlight => "Starlight",
            Self::Fire => "Fire",
            Self::Tidal => "Tidal",
            Self::Battery => "Battery Level",
            Self::Audio => "Audio Meter",
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Layer {
    pub name: String,
    pub kind: Kind,
    /// Temporary device effects are constructed by an explicit gesture, never deserialized.
    #[serde(skip)]
    pub quick: Option<quick::Live>,
    /// Generated Studio presets are distinct from a device's linked Quick Effect.
    #[serde(skip)]
    pub(crate) preset_rate: Option<ambient::Rate>,
    /// Live output colors are private to the rendering worker.
    #[serde(skip)]
    pub(crate) projection: Option<ambient::Projection>,
    /// Never overwrite the user's gradient or serialize sampled screen colors.
    #[serde(skip)]
    pub(crate) ambient_average: Option<Rgb>,
    /// A synthetic or live activation time is never persisted.
    #[serde(skip)]
    pub(crate) pulse: Option<Press>,
    #[serde(skip)]
    binding: Option<trigger::Binding>,
    #[serde(skip)]
    random_phase: Option<u32>,
    /// Default center and drawing count for the routed desk, never a
    /// playback source, identifier or stored metering preference.
    #[serde(skip)]
    audio_origin: Option<(i16, u16)>,
    /// Live consent is scoped to a physical display, never a saved selector.
    #[serde(skip)]
    pub(crate) display: crate::catalog::scenes::AmbientDisplay,
    pub visible: bool,
    /// Clearing selects no lights. Keep `visible` false on disk so older versions
    /// cannot interpret the empty zone mask as an instruction to light every zone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    cleared_visibility: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder: Option<Folder>,
    pub opacity: u8,
    pub blend: Blend,
    /// Empty applies to all zones of the selected device(s).
    pub mask: BTreeSet<u8>,
    // Two products can have the same numeric zone with different meanings.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<Output>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pixels: Option<layout::Selection>,
    /// Additional imported device instances share the model's live output.
    /// Their visual coordinates stay separate without storing a hardware ID.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instance: Option<Instance>,
    #[serde(default)]
    pub angle: u16,
    #[serde(default, skip_serializing_if = "Motion::plain")]
    pub motion: Motion,
    pub start: u32,
    pub end: u32,
    pub reverse: bool,
    /// Locally normalized to 0..1000, so trimming a layer keeps its stops.
    pub stops: BTreeMap<u16, Rgb>,
}
impl Layer {
    fn live_model(model: u16) -> bool {
        static LIVE: std::sync::LazyLock<BTreeSet<u16>> = std::sync::LazyLock::new(|| {
            crate::catalog::PRODUCTS
                .values()
                .filter(|p| {
                    !p.dedicated()
                        && p.variant != "Shared"
                        && crate::catalog::scenes::candidate(p.pid)
                })
                .map(|p| p.model)
                .collect()
        });
        LIVE.contains(&model)
    }

    /// A native backup may name a model without carrying a pixel map.
    /// The existence of a drawing says nothing about a live transport.
    pub fn preview_only(&self) -> bool {
        let Some(Output::Product(model)) = self.target else {
            return false;
        };
        !Self::live_model(model)
            || self
                .pixels
                .as_ref()
                .is_some_and(|p| layout::find(model, p.layout).is_none())
    }

    pub fn new(kind: Kind, end: u32) -> Self {
        Self {
            name: kind.label().into(),
            kind,
            quick: None,
            preset_rate: None,
            projection: None,
            ambient_average: None,
            pulse: None,
            binding: None,
            random_phase: None,
            audio_origin: None,
            display: Default::default(),
            visible: true,
            cleared_visibility: None,
            folder: None,
            target: None,
            pixels: None,
            instance: None,
            angle: 0,
            motion: if kind == Kind::Reactive {
                Motion {
                    period: Some(1500),
                    ..Default::default()
                }
            } else {
                Motion::default()
            },
            opacity: 100,
            blend: Blend::Normal,
            mask: Default::default(),
            start: 0,
            end,
            reverse: false,
            stops: if kind == Kind::Reactive {
                BTreeMap::from([(0, [0, 255, 0]), (1000, [0, 255, 0])])
            } else if kind == Kind::Fire {
                BTreeMap::from([
                    (0, [215, 32, 0]),
                    (500, [255, 170, 8]),
                    (1000, [215, 32, 0]),
                ])
            } else {
                BTreeMap::from([
                    (0, [68, 240, 30]),
                    (500, [0, 150, 255]),
                    (1000, [68, 240, 30]),
                ])
            },
        }
    }
    pub fn selection_cleared(&self) -> bool {
        self.cleared_visibility.is_some()
    }
    pub fn editor_visible(&self) -> bool {
        self.cleared_visibility.unwrap_or(self.visible)
    }
    pub fn editor_visible_mut(&mut self) -> &mut bool {
        self.cleared_visibility
            .as_mut()
            .unwrap_or(&mut self.visible)
    }
    pub fn clear_selection(&mut self) {
        self.mask.clear();
        self.pixels = None;
        self.cleared_visibility.get_or_insert(self.visible);
        self.visible = false;
    }
    pub fn select_all(&mut self) {
        self.mask.clear();
        self.pixels = None;
        if let Some(visible) = self.cleared_visibility.take() {
            self.visible = visible;
        }
    }
    pub fn copy_selection(&mut self, from: &Self) {
        self.target = from.target;
        self.instance = from.instance;
        if from.selection_cleared() {
            self.clear_selection();
        } else {
            self.select_all();
            self.mask.clone_from(&from.mask);
            self.pixels.clone_from(&from.pixels);
        }
    }
    pub fn enabled(&self) -> bool {
        self.visible && !self.selection_cleared() && self.folder.as_ref().is_none_or(|f| f.visible)
    }
    pub fn contains(&self, zone: u8) -> bool {
        self.enabled() && (self.mask.is_empty() || self.mask.contains(&zone))
    }
    /// A room projection cannot reuse live samples or a capture request.
    pub fn has_screen_data(&self) -> bool {
        self.screen().is_some() || self.projection.is_some() || self.ambient_average.is_some()
    }
    /// The live source is fixed at Start, independent of later editor changes.
    pub fn ambient_display(&self) -> crate::catalog::scenes::AmbientDisplay {
        self.display
    }
    pub fn screen(&self) -> Option<(quick::Area, ambient::Rate)> {
        let live = self.quick.filter(|_| self.enabled())?;
        Some((
            live.screen?,
            self.projection.as_ref().map_or(live.rate, |p| p.rate),
        ))
    }
    pub fn gradient(&self, t: u16) -> Rgb {
        let (&x, &a) = self.stops.range(..=t).next_back().unwrap_or((&0, &[0; 3]));
        let Some((&y, &b)) = self.stops.range(t..).next() else {
            return a;
        };
        if x == y {
            return a;
        }
        lerp(a, b, (t - x) as f32 / (y - x) as f32)
    }
    pub fn sample(&self, phase: f32, index: usize, battery: Option<u8>, peak: f32) -> Result<Rgb> {
        if self.kind == Kind::Static
            && self.quick.is_some_and(|q| q.screen.is_some())
            && let Some(color) = self.ambient_average
        {
            return Ok(color);
        }
        let p = if self.reverse { 1. - phase } else { phase };
        let t = (p * 1000.).round() as u16;
        let wave = p * std::f32::consts::TAU;
        let g = if self.quick.is_some_and(|q| q.random) {
            rainbow(phase + index as f32 * 0.011)
        } else {
            self.gradient(t)
        };
        let mut light = Light {
            rgb: self.gradient(0),
            alt: self.gradient(500),
            ..Default::default()
        };
        let result = match self.kind {
            // The timeline strip shows the configured color. Actual playback
            // requires a key press or the device's own Reactive effect.
            Kind::Static | Kind::Reactive => self.gradient(0),
            Kind::Gradient => g,
            // A single envelope peaks only on the second color. Give the two
            // generated colors a smooth pulse each, leaving authored gradients alone.
            Kind::Breathing
                if self.preset_rate.is_some()
                    || (self.quick.is_some_and(|q| !q.random) && light.rgb != light.alt) =>
            {
                let color = if p < 0.5 { light.rgb } else { light.alt };
                lerp([0; 3], color, 0.5 - 0.5 * (2. * wave).cos())
            }
            Kind::Breathing => lerp([0; 3], g, 0.5 - 0.5 * wave.cos()),
            Kind::Spectrum => self.spectrum(p),
            Kind::Wheel | Kind::Wave => self.spectrum(p - self.spread(index as f32 / 4.)),
            Kind::Fire => {
                let t = p * std::f32::consts::TAU / 1.35;
                let flicker =
                    0.5 + 0.26 * (t * 11.).sin() + 0.18 * (t * 19.).sin() + 0.13 * (t * 7.).cos();
                lerp(self.gradient(0), self.gradient(500), flicker.clamp(0., 1.))
            }
            Kind::Audio if self.motion.palette => {
                self.gradient((self.audio_level(peak) * 1000.).round() as u16)
            }
            Kind::Ripple => lerp(
                [0; 3],
                g,
                (wave - index as f32 * 1.15).cos().max(0.).powi(3),
            ),
            Kind::Starlight => {
                let [a, b] = scatter(index);
                let pulse = ((wave * 3. + a).sin() * (wave * 7. + b).cos())
                    .abs()
                    .powi(6);
                let pulse = (pulse * f32::from(self.motion.density)).min(1.);
                lerp([0; 3], g, pulse)
            }
            k => {
                light.effect = match k {
                    Kind::Battery => 7,
                    Kind::Tidal => 9,
                    Kind::Audio => 10,
                    _ => unreachable!(),
                };
                crate::live_effects::color(
                    light,
                    p * std::f32::consts::TAU / 1.35,
                    battery,
                    self.audio_level(peak),
                )?
            }
        };
        Ok(result)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Timeline {
    pub length: u32,
    pub level: u8,
    /// Visually topmost layer first. Compositing starts at the bottom.
    pub layers: Vec<Layer>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub positions: BTreeMap<Output, [i16; 2]>,
    /// Optional device dimensions in the same canvas units as positions.
    /// Older scenes keep their physical aspect ratios and original centers.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub extents: ambient::Extents,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub orientations: BTreeMap<Output, Orientation>,
    /// Optional controls for the next manual Start, ignored by playback.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ambient: Option<ambient::Preset>,
}
impl Default for Timeline {
    fn default() -> Self {
        Self {
            length: 4000,
            level: 35,
            layers: vec![Layer::new(Kind::Gradient, 4000)],
            positions: BTreeMap::new(),
            extents: BTreeMap::new(),
            orientations: BTreeMap::new(),
            ambient: None,
        }
    }
}
/// The editor can preview a press. Live playback also supplies the time
/// since each toggled layer turned on, indexed by the output's layer order.
#[derive(Clone, Copy, Default)]
pub(crate) struct KeyFrame<'a> {
    pub press: Option<Press>,
    pub elapsed: Option<&'a [Option<u32>]>,
}

impl Timeline {
    pub fn has_extended_playback(&self) -> bool {
        self.length > LEGACY_LENGTH
            || self.layers.iter().any(|l| {
                l.motion.period.is_some_and(|ms| ms > LEGACY_LENGTH) || l.motion.trigger.is_some()
            })
    }

    pub fn has_ambient_settings(&self) -> bool {
        !self.extents.is_empty() || self.ambient.is_some()
    }

    /// A slow screen layer must not slow down a normal animation underneath.
    pub fn frame_interval(&self) -> std::time::Duration {
        self.layers
            .iter()
            .filter(|l| l.enabled())
            .map(|l| {
                l.screen().map_or_else(
                    || {
                        if let Some(rate) = l.preset_rate {
                            return rate.interval();
                        }
                        // Generic quick frames use the guarded worker, not
                        // the USB ARGB independent sender.
                        if matches!(l.target, Some(Output::Product(model)) if model != crate::catalog::strips::USB)
                            && let Some(fps @ (10 | 15 | 20 | 30)) = l.quick.and_then(|q| q.argb_fps)
                        {
                            return ambient::Rate::new(fps).interval();
                        }
                        crate::live_effects::FRAME
                    },
                    |(_, rate)| rate.interval(),
                )
            })
            .min()
            .unwrap_or(crate::live_effects::FRAME)
    }

    pub fn validate(&self) -> Result<()> {
        ensure!(
            (100..=MAX_LENGTH).contains(&self.length)
                && self.level <= 100
                && (1..=32).contains(&self.layers.len()),
            "Choose a duration of 0.1 to 3600 seconds and 1 to 32 layers."
        );
        ensure!(
            self.layers.iter().any(|layer| !layer.selection_cleared()),
            "Select one or more lights on the device map."
        );
        ensure!(
            self.layers.iter().any(Layer::enabled),
            "Enable at least one layer."
        );
        ambient::validate_arrangement(&self.positions, &self.extents)?;
        self.check_geometry()?;
        if let Some(preset) = self.ambient {
            preset.validate()?;
        }
        layers::check(&self.layers)?;
        layout::validate(&self.layers)?;
        for l in &self.layers {
            l.motion.validate(l.kind)?;
            ensure!(
                l.motion.trigger.as_ref().is_none_or(|t| t.check(l)),
                "Invalid lighting trigger."
            );
            ensure!(
                !l.motion.toggle_on_keys || !l.enabled() || l.can_toggle_keys(),
                "Select mapped keys on a keyboard or keypad to toggle this layer."
            );
            ensure!(l.angle < 360, "Choose a lighting angle below 360 degrees.");
            ensure!(
                l.start < l.end && l.end <= self.length && l.opacity <= 100 && l.name.len() <= 256,
                "Check the timing, opacity and name of each layer."
            );
            ensure!(
                (2..=64).contains(&l.stops.len())
                    && l.stops.contains_key(&0)
                    && l.stops.last_key_value().map(|p| *p.0) == Some(1000),
                "Invalid color stops"
            );
        }
        Ok(())
    }
    fn select_output(&mut self, target: Output) {
        self.layers.retain(|l| l.target.is_none_or(|t| t == target));
        self.positions.retain(|&t, _| t == target);
        self.extents.retain(|&t, _| t == target);
        self.orientations.retain(|&t, _| t == target);
    }
    pub fn selected(&self, target: Output) -> std::borrow::Cow<'_, Self> {
        if self
            .layers
            .iter()
            .all(|l| l.target.is_none_or(|t| t == target))
            && self.positions.keys().all(|&t| t == target)
            && self.extents.keys().all(|&t| t == target)
            && self.orientations.keys().all(|&t| t == target)
        {
            return std::borrow::Cow::Borrowed(self);
        }
        let mut selected = self.clone();
        selected.select_output(target);
        std::borrow::Cow::Owned(selected)
    }
    fn phase(&self, l: &Layer, phase: f32) -> f32 {
        let Some([x, y]) = l
            .instance
            .and_then(|d| d.placement)
            .map(|p| p.center)
            .or_else(|| self.positions.values().next().copied())
        else {
            return phase;
        };
        if !matches!(l.kind, Kind::Wave | Kind::Tidal | Kind::Ripple | Kind::Fire) {
            return phase;
        }
        let (s, c) = (l.angle as f32).to_radians().sin_cos();
        let offset = if l.kind == Kind::Ripple {
            (x as f32).hypot(y as f32)
        } else {
            x as f32 * c + y as f32 * s
        };
        (phase - offset / 1250.).rem_euclid(1.)
    }
    /// Use only on a timeline filtered to one output.
    pub fn matrix_layout(&self) -> Option<u8> {
        self.layers
            .iter()
            .filter(|l| l.enabled())
            .find_map(|l| l.pixels.as_ref().map(|p| p.layout))
    }
    /// Identical compositing for the editor and device. The normal zone
    /// layers form the backdrop for layers painted onto individual keys.
    pub fn pixel(
        &self,
        ms: u32,
        zone: u8,
        layout: &layout::Layout,
        cell: &layout::Cell,
        peak: impl Into<crate::meter::Signal>,
    ) -> Result<Rgb> {
        self.pixel_with_press(ms, zone, layout, cell, peak, None)
    }
    pub fn pixel_with_press(
        &self,
        ms: u32,
        zone: u8,
        layout: &layout::Layout,
        cell: &layout::Cell,
        peak: impl Into<crate::meter::Signal>,
        press: Option<Press>,
    ) -> Result<Rgb> {
        self.pixel_with_keys(
            ms,
            zone,
            layout,
            cell,
            peak,
            KeyFrame {
                press,
                elapsed: None,
            },
        )
    }
    pub(crate) fn pixel_with_keys(
        &self,
        ms: u32,
        zone: u8,
        layout: &layout::Layout,
        cell: &layout::Cell,
        peak: impl Into<crate::meter::Signal>,
        keys: KeyFrame<'_>,
    ) -> Result<Rgb> {
        let signal = peak.into();
        let peak = signal.peak();
        let now = ms % self.length.max(1);
        let mut rgb = [0; 3];
        for (index, l) in self.layers.iter().enumerate().rev() {
            let Some((now, pulse)) = l.clock(now, self.length)? else {
                continue;
            };
            let now = if l.motion.toggle_on_keys {
                let age = match keys.elapsed {
                    Some(times) => times.get(index).copied().flatten(),
                    None => keys.press.map(|p| p.age_ms),
                };
                let Some(age) = age else { continue };
                age % self.length.max(1)
            } else {
                now
            };
            if !l.contains(zone)
                || !(l.start..l.end).contains(&now)
                || l.pixels
                    .as_ref()
                    .is_some_and(|s| !s.cells.contains(&cell.id))
            {
                continue;
            }
            if l.kind == Kind::Reactive {
                if let Some(press) = pulse.or(keys.press) {
                    rgb = l.react(rgb, press, now, self.length);
                }
                continue;
            }
            let Some(elapsed) = l.progress(now) else {
                continue;
            };
            let phase = if l.motion.canvas_center.is_some() {
                elapsed
            } else {
                self.phase(l, elapsed)
            };
            let p = if l.reverse { 1. - phase } else { phase };
            let [x, y] = self.offset(l, layout, cell.bounds);
            let next = match l.kind {
                Kind::Static if l.projection.is_some() => l
                    .projection
                    .as_ref()
                    .and_then(|map| map.color(cell.id))
                    .or(l.ambient_average)
                    .unwrap_or_else(|| l.gradient(0)),
                Kind::Wheel => l.spectrum(p - y.atan2(x) / std::f32::consts::TAU),
                Kind::Wave | Kind::Tidal => {
                    let (s, c) = (l.angle as f32).to_radians().sin_cos();
                    let offset = (p - l.spread(x * c + y * s)).rem_euclid(1.);
                    if l.kind == Kind::Wave {
                        l.spectrum(offset)
                    } else {
                        lerp(
                            l.gradient(0),
                            l.gradient(500),
                            0.5 - 0.5 * (offset * std::f32::consts::TAU).cos(),
                        )
                    }
                }
                Kind::Ripple => lerp(
                    [0; 3],
                    l.gradient((p * 1000.).round() as u16),
                    ((p - 1.7 * l.spread(x.hypot(y))) * std::f32::consts::TAU)
                        .cos()
                        .max(0.)
                        .powi(3),
                ),
                Kind::Audio => {
                    let turn = self.layer_orientation(l);
                    let [x, _, w, _] = turn.cell(layout.size, cell.bounds);
                    let size = turn.size(layout.size);
                    let peak = self.band(l, signal.cell(x, w, size[0]), size);
                    let level = l.audio_level(peak);
                    let fill = layout.meter_fill(cell, level, turn);
                    let color = if let Some(energy) = signal.energy() {
                        energy.color(level)
                    } else {
                        l.sample(phase, 0, None, peak)?
                    };
                    lerp([0; 3], color, fill)
                }
                Kind::Fire => {
                    let (s, c) = (l.angle as f32).to_radians().sin_cos();
                    l.sample(
                        (phase + (x * c + y * s) * 1.7 + (y * c - x * s) * 0.4).rem_euclid(1.),
                        0,
                        None,
                        peak,
                    )?
                }
                _ => l.sample(phase, cell.id as usize, None, peak)?,
            };
            rgb = l.blend.composite(rgb, next, l.opacity);
        }
        Ok(rgb)
    }
    pub fn uses(&self, id: u8) -> bool {
        self.layers.iter().any(|l| l.contains(id))
    }
    pub fn sample(
        &self,
        ms: u32,
        id: u8,
        index: usize,
        battery: Option<u8>,
        peak: impl Into<crate::meter::Signal>,
    ) -> Result<Rgb> {
        let signal = peak.into();
        let now = ms % self.length.max(1);
        let mut rgb = [0; 3];
        for l in self.layers.iter().rev() {
            let Some((now, pulse)) = l.clock(now, self.length)? else {
                continue;
            };
            if (l.uses_keys() && !l.button_trigger())
                || l.pixels.is_some()
                || !l.contains(id)
                || !(l.start..l.end).contains(&now)
            {
                continue;
            }
            if l.kind == Kind::Reactive {
                if let Some(press) = pulse {
                    rgb = l.react(rgb, press, now, self.length);
                }
                continue;
            }
            let Some(elapsed) = l.progress(now) else {
                continue;
            };
            let phase = self.phase(l, elapsed);
            let level = if l.kind == Kind::Audio {
                self.band(l, signal, [1, 1])
            } else {
                signal.peak()
            };
            let next = if l.kind == Kind::Audio
                && let Some(energy) = signal.energy()
            {
                energy.color(l.audio_level(level))
            } else if l.kind == Kind::Audio
                && level == 0.0
                && signal.mode() != crate::meter::Mode::Peak
            {
                [0; 3]
            } else {
                l.sample(phase, index, battery, level)?
            };
            rgb = l.blend.composite(rgb, next, l.opacity);
        }
        Ok(rgb)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Program {
    Preset(Light),
    Layers(Timeline),
    /// Exact live profile fields. Unlike a Studio preset, a profile can
    /// address only a subset of zones or omit brightness altogether.
    Catalog(crate::catalog::scenes::ProfileLighting),
    Zones(BTreeMap<u8, Light>),
}
impl Program {
    /// Shortest interval this program needs between lighting frames.
    pub fn frame_interval(&self) -> std::time::Duration {
        match self {
            Self::Layers(t) => t.frame_interval(),
            _ => crate::live_effects::FRAME,
        }
    }

    /// Startup permission applies to a saved timeline on one output. Never
    /// open a key, audio or screen sampler through a startup selection.
    pub fn startup_safe(&self, target: Output) -> bool {
        let program = self.for_output(target);
        matches!(program.as_ref(), Self::Layers(t)
            if t.validate().is_ok()
                && !t.reactive()
                && !program.audio()
                && t.layers.iter().all(|l| l.quick.is_none() && l.preset_rate.is_none() && l.projection.is_none()))
    }
    /// Quick ARGB startup is a separate, explicitly scoped profile opt-in.
    /// Only generated, non-capturing port programs may use this path.
    pub fn argb_startup_safe(&self, target: Output) -> bool {
        target == Output::Product(crate::catalog::strips::USB)
            && matches!(self, Self::Layers(t)
                if t.validate().is_ok()
                    && !t.reactive()
                    && !self.audio()
                    && !self.screen()
                    && t.layers.iter().all(|l| l.target == Some(target)
                        && l.quick.is_some_and(|q| q.screen.is_none())
                        && l.pixels.is_some()
                        && l.projection.is_none()
                        && l.ambient_average.is_none()
                        && matches!(l.kind, Kind::Static | Kind::Wave | Kind::Wheel
                            | Kind::Starlight | Kind::Tidal | Kind::Breathing | Kind::Spectrum
                            | Kind::Fire)))
    }
    /// The startup grant for linked software effects never arms an input,
    /// screen or audio sampler. The worker still checks the live frame map.
    pub fn frame_quick_startup_safe(&self, target: Output) -> bool {
        matches!(target, Output::Product(model) if model != crate::catalog::strips::USB)
            && matches!(self, Self::Layers(t) if t.validate().is_ok()
                && !t.reactive() && !self.audio() && !self.screen()
                && t.layers.len() == 1
                && t.layers.iter().all(|l| l.target == Some(target) && l.quick.is_some()
                    && l.pixels.is_some() && l.projection.is_none() && l.ambient_average.is_none()
                    && matches!(l.kind, Kind::Static | Kind::Wave | Kind::Wheel | Kind::Starlight
                        | Kind::Tidal | Kind::Breathing | Kind::Spectrum | Kind::Fire | Kind::Ripple)))
    }
    pub fn for_output(&self, target: Output) -> std::borrow::Cow<'_, Self> {
        if let Self::Layers(t) = self
            && let std::borrow::Cow::Owned(selected) = t.selected(target)
        {
            return std::borrow::Cow::Owned(Self::Layers(selected));
        }
        std::borrow::Cow::Borrowed(self)
    }
    pub fn audio(&self) -> bool {
        match self {
            // Profile lighting never opens a loopback or screen capture.
            Self::Catalog(_) | Self::Zones(_) => false,
            Self::Preset(l) => l.effect == 10,
            Self::Layers(t) => t
                .layers
                .iter()
                .any(|l| l.enabled() && l.kind == Kind::Audio),
        }
    }
    pub fn screen(&self) -> bool {
        matches!(self,Self::Layers(t) if t.layers.iter().any(|l| {
            l.enabled() && l.quick.is_some_and(|q| q.screen.is_some())
        }))
    }

    pub fn supports(&self, dock: bool) -> bool {
        match self {
            Self::Catalog(_) => false,
            Self::Zones(zones) => {
                !zones.is_empty()
                    && zones.iter().all(|(&id, light)| {
                        (id == crate::model::DOCK_ZONE) == dock
                            && light.effect != 10
                            && Light::available(light.effect, dock)
                            && light.valid_scene()
                            && light.playback.is_default()
                    })
            }
            Self::Preset(l) => Light::available(l.effect, dock) && l.valid_scene(),
            Self::Layers(t) => {
                t.validate().is_ok()
                    && (!self.screen()
                        || (crate::catalog::scenes::ambient_available() && t.zone_capture(dock)))
                    && (!self.audio() || crate::meter::AVAILABLE)
                    && (!t.local_reactive() || (!dock && t.native_reactive().is_some()))
            }
        }
    }
}
// Stable model keys survive a change of cable or receiver. A playback
// request also carries the exact current connection for revalidation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(into = "String", try_from = "String")]
pub enum Output {
    Mouse,
    Dock,
    Product(u16),
}
impl From<Output> for String {
    fn from(t: Output) -> Self {
        match t {
            Output::Mouse => "Mouse".into(),
            Output::Dock => "Dock".into(),
            Output::Product(id) => format!("Product-{id:04X}"),
        }
    }
}
impl TryFrom<String> for Output {
    type Error = &'static str;
    fn try_from(name: String) -> Result<Self, Self::Error> {
        match name.as_str() {
            "Mouse" => Ok(Self::Mouse),
            "Dock" => Ok(Self::Dock),
            s => s
                .strip_prefix("Product-")
                .filter(|s| s.len() == 4)
                .and_then(|s| u16::from_str_radix(s, 16).ok())
                .filter(|id| *id > 0)
                .map(Self::Product)
                .ok_or("Unknown lighting destination"),
        }
    }
}
impl Output {
    /// The SDK may already have a frame for this output before the next
    /// worker tick has opened its player.
    pub fn game_pending(self, frames: &crate::chroma::Snapshot) -> bool {
        use crate::chroma::Kind;
        match self {
            Self::Mouse => frames.get(Kind::Mouse).is_some(),
            Self::Dock => frames.get(Kind::Link).is_some(),
            Self::Product(model) => crate::catalog::PRODUCTS
                .get(&model)
                .is_some_and(|p| frames.product(p).is_some()),
        }
    }
    pub fn model(id: u16) -> Self {
        match id {
            crate::model::WIRED => Self::Mouse,
            crate::model::DOCK => Self::Dock,
            id => Self::Product(id),
        }
    }
    pub fn dedicated(self) -> Option<Target> {
        match self {
            Self::Mouse => Some(Target::Mouse),
            Self::Dock => Some(Target::Dock),
            Self::Product(_) => None,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Self::Mouse => "Mouse",
            Self::Dock => "Dock",
            Self::Product(model) => crate::catalog::PRODUCTS
                .get(&model)
                .filter(|p| p.model == model)
                .map_or("Disconnected device", |p| p.name),
        }
    }
}
#[derive(Clone, Debug)]
pub struct Group {
    pub pid: u16,
    pub slot: u8,
    pub token: u64,
    pub targets: BTreeMap<Output, Program>,
    pub replacing: BTreeMap<Output, u64>,
    pub panels: BTreeMap<u16, crate::catalog::scenes::Panel>,
    pub start: std::time::Instant,
}
impl Group {
    pub fn route(&mut self) -> Result<()> {
        use std::hash::{BuildHasher, RandomState};
        let phases = RandomState::new();
        let desk = self.audio_origins();
        for (&target, p) in &mut self.targets {
            if let Program::Layers(t) = p {
                let drawings = t.positions.len().max(desk.len()).clamp(1, 512) as u16;
                t.select_output(target);
                t.validate()?;
                for l in &mut t.layers {
                    if l.kind == Kind::Audio {
                        l.audio_origin = desk.get(&target).map(|&[x, _]| (x, drawings));
                    }
                    if l.motion.trigger == Some(Trigger::Random) {
                        l.random_phase = Some(phases.hash_one(&l.name) as u32);
                    }
                }
            }
        }
        Ok(())
    }
    pub fn dedicated(&self) -> Option<Request> {
        let targets: BTreeMap<_, _> = self
            .targets
            .iter()
            .filter_map(|(o, program)| Some((o.dedicated()?, program.clone())))
            .collect();
        (!targets.is_empty()).then(|| Request {
            pid: self.pid,
            slot: self.slot,
            token: self.token,
            start: self.start,
            targets,
            replacing: self
                .replacing
                .iter()
                .filter_map(|(o, id)| Some((o.dedicated()?, *id)))
                .collect(),
        })
    }
}
#[derive(Clone, Debug)]
pub struct Request {
    pub pid: u16,
    pub slot: u8,
    pub token: u64,
    pub targets: BTreeMap<Target, Program>,
    pub replacing: BTreeMap<Target, u64>,
    // Shared start for synchronized mouse and receiver effects.
    pub start: std::time::Instant,
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn audio_meter_rises_through_the_keys_independently_of_the_wrist_rest() {
        let t = Timeline {
            layers: vec![Layer::new(Kind::Audio, 4000)],
            ..Default::default()
        };
        let mut layouts = 0;
        for (id, map) in layout::variants(0x028d) {
            let lit = |peak: f32, keys: bool| {
                map.visible()
                    .filter(|c| c.key.is_some() == keys)
                    .filter(|c| t.pixel(0, c.region, map, c, peak).unwrap() != [0; 3])
                    .count()
            };
            assert_eq!(lit(0., true) + lit(0., false), 0);
            let quiet = lit(0.04, true);
            assert!(quiet > 0 && lit(0.04, false) > 0, "layout {id}");
            assert!(quiet < lit(0.25, true) && lit(0.25, true) < lit(1., true));
            assert_eq!(lit(1., true) + lit(1., false), map.visible().count());
            layouts += 1;
        }
        assert!(layouts > 0);
    }

    #[test]
    fn audio_meter_quiet_playback_reaches_the_top_of_each_blackwidow_v4_pro_layout() -> Result<()> {
        use crate::product::Preference;

        let effect = Preference::Choice("Audio Meter".into());
        let boost = Preference::Number(i32::from(MAX_AUDIO_GAIN));
        for (id, map) in layout::variants(0x028d) {
            let Program::Layers(t) = quick::make_frame(0x028d, id, map, |name| match name {
                "Quick Effect" => Some(&effect),
                "Color boost" => Some(&boost),
                _ => None,
            })?
            else {
                panic!("expected a live frame");
            };
            // Synthetic signed PCM peaks. The live meter supplies only a normalized level.
            let lit = |sample: i16| {
                let peak = f32::from(sample.unsigned_abs()) / 32768.;
                map.visible()
                    .filter(|c| t.pixel(0, c.region, map, c, peak).unwrap() != [0; 3])
                    .count()
            };
            assert_eq!(lit(0), 0);
            let quiet = lit(-256);
            let medium = lit(1024);
            let loud = lit(-2048);
            assert!(0 < quiet && quiet < medium && medium < loud, "layout {id}");
            assert!(loud < lit(4096));
            assert_eq!(lit(4096), map.visible().count());
            assert_eq!(lit(i16::MIN), map.visible().count());
        }
        Ok(())
    }

    #[test]
    fn audio_meter_sensitivity_also_drives_whole_zone_preset_colors() -> Result<()> {
        let mut light = Light {
            effect: 10,
            rgb: [255; 3],
            alt: [255; 3],
            ..Default::default()
        };
        light.playback.set_audio_gain(MAX_AUDIO_GAIN);
        let t = light.preset_timeline().unwrap();
        for zone in [1, crate::model::DOCK_ZONE] {
            assert_eq!(t.sample(0, zone, 0, None, 0.)?, [0; 3]);
            assert_eq!(t.sample(0, zone, 0, None, 0.03125)?, [128; 3]);
            assert_eq!(t.sample(0, zone, 0, None, 0.125)?, [255; 3]);
        }
        Ok(())
    }

    #[test]
    fn startup_checks_the_routed_timeline_without_enabling_samplers() {
        let safe = |t: &Timeline| Program::Layers(t.clone()).startup_safe(Output::Mouse);
        assert!(!Program::Preset(Light::default()).startup_safe(Output::Mouse));
        let mut t = Timeline::default();
        assert!(safe(&t));
        for kind in [Kind::Audio, Kind::Reactive] {
            let mut sampler = Layer::new(kind, t.length);
            sampler.target = Some(Output::Dock);
            t.layers.push(sampler);
            assert!(safe(&t));
            assert!(!Program::Layers(t.clone()).startup_safe(Output::Dock));
            t.layers[1].target = None;
            assert!(!safe(&t));
            t.layers.pop();
        }
        let mut quick = t.layers[0].clone();
        quick.visible = false;
        quick.quick = Some(quick::Live::default());
        t.layers.push(quick);
        assert!(!safe(&t));
        t.layers.pop();
        t.length = 0;
        assert!(!safe(&t));
    }
    #[test]
    fn starlight_neighbors_twinkle_on_their_own() -> Result<()> {
        let mut layer = Layer::new(Kind::Starlight, 4000);
        layer.stops = BTreeMap::from([(0, [255; 3]), (1000, [255; 3])]);
        assert_eq!(scatter(0), [0.; 2]);
        // Sample the device renderer at its nominal 100 ms cadence. Key
        // IDs are sparse and repeat across editions, so retain each trace
        // only once, with horizontal and vertical neighbors from real maps.
        let mut traces = BTreeMap::<u16, [u8; 40]>::new();
        let mut neighbors = BTreeSet::new();
        for model in layout::models() {
            for (id, map) in layout::variants(model).filter(|(_, map)| map.frames) {
                let cells = map.all();
                layer.target = Some(Output::Product(model));
                layer.pixels = Some(layout::Selection {
                    layout: id,
                    cells: cells.clone(),
                });
                let t = Timeline {
                    layers: vec![layer.clone()],
                    ..Default::default()
                };
                t.validate()?;
                for cell in map.visible() {
                    let i = cell.id;
                    let sample = |ms| t.pixel(ms, cell.region, map, cell, 0.).unwrap()[0];
                    let trace = traces
                        .entry(i)
                        .or_insert_with(|| std::array::from_fn(|n| sample(n as u32 * 100)));
                    assert_eq!(trace[7], sample(700));
                    for delta in [1, 256] {
                        if cells.contains(&(i + delta)) {
                            neighbors.insert((i, i + delta));
                        }
                    }
                }
            }
        }
        assert_eq!(traces.values().collect::<BTreeSet<_>>().len(), traces.len());
        assert!(traces.values().all(|v| v.iter().any(|&n| n > 50)));
        let (mut lit, mut together) = (0, 0);
        for (a, b) in neighbors {
            for (&x, &y) in traces[&a].iter().zip(&traces[&b]) {
                if x > 100 {
                    lit += 1;
                    together += u32::from(y > 100);
                }
            }
        }
        assert!(lit > 0 && together * 4 < lit, "{together} of {lit}");
        Ok(())
    }
    #[test]
    fn layer_routes_distinguish_equal_zone_ids_without_mutating_the_source() {
        let mut t = Timeline::default();
        let outputs = [Output::Product(1), Output::Product(2)];
        t.layers.clear();
        for (output, color) in outputs.into_iter().zip([[5, 6, 7], [1, 2, 3]]) {
            let mut l = Layer::new(Kind::Static, t.length);
            l.target = Some(output);
            l.mask.insert(4);
            l.stops.insert(0, color);
            t.layers.push(l);
        }
        let round: Timeline = serde_json::from_slice(&serde_json::to_vec(&t).unwrap()).unwrap();
        assert_eq!(round, t);
        assert_eq!(
            round
                .selected(outputs[0])
                .sample(0, 4, 0, None, 0.)
                .unwrap(),
            [5, 6, 7]
        );
        assert_eq!(
            round
                .selected(outputs[1])
                .sample(0, 4, 0, None, 0.)
                .unwrap(),
            [1, 2, 3]
        );
        assert!(round.selected(Output::Mouse).validate().is_err());
        assert_eq!(round.layers.len(), 2);
    }
    #[test]
    fn top_layer_mask_blend_window_and_wrap_agree() {
        let mut t = Timeline::default();
        let mut layer = Layer::new(Kind::Static, 3000);
        layer.mask.insert(4);
        layer.start = 1000;
        layer.stops.insert(0, [255, 0, 0]);
        layer.opacity = 50;
        t.layers.insert(0, layer);
        t.validate().unwrap();
        let at = |ms, id| t.sample(ms, id, 0, None, 0.).unwrap();
        assert_eq!(at(2000, 4), [128, 75, 128]);
        assert_eq!(at(2000, 1), [0, 150, 255]);
        assert_eq!(at(0, 1), at(4000, 1));
        assert_eq!(at(3000, 4), at(3000, 1));
        assert_eq!(at(1000, 4), at(5000, 4));
        assert_ne!(at(1000, 4), at(1000, 1));
    }
    #[test]
    fn malformed_timelines_fail_before_playback() {
        let mut t = Timeline {
            length: 0,
            ..Timeline::default()
        };
        assert!(t.validate().is_err());
        t.length = 5000;
        t.layers[0].stops.insert(1001, [0; 3]);
        assert!(t.validate().is_err());
    }
}
