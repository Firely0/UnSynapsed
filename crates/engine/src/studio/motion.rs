//! Effect timing is independent of the clip's position and the global loop.
use super::*;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Motion {
    /// None runs one cycle over the full clip.
    pub period: Option<u32>,
    pub speed: Option<u16>,
    pub pause: u32,
    pub cycles: u8,
    pub split: bool,
    pub width: u16,
    /// Origin in thousandths of the device's width and height.
    pub center: [u16; 2],
    /// An absolute center shared by layers on different devices.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub canvas_center: Option<[i16; 2]>,
    pub palette: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub random_color: bool,
    /// Only the user's trigger choice persists. A new session starts dark.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub toggle_on_keys: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trigger: Option<Trigger>,
    pub density: u8,
    pub gain: u16,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub extra_gain: Option<u16>,
}
impl Default for Motion {
    fn default() -> Self {
        Self {
            period: None,
            speed: None,
            pause: 0,
            cycles: 0,
            split: false,
            width: 100,
            center: [500; 2],
            canvas_center: None,
            palette: false,
            random_color: false,
            toggle_on_keys: false,
            trigger: None,
            density: 1,
            gain: 100,
            extra_gain: None,
        }
    }
}
impl Motion {
    // A stationary effect has no advancing cycle clock. For a moving
    // effect the final pause belongs to the last repeat, just as in preview.
    pub(super) fn finite_duration(&self, period: u32) -> Option<u32> {
        (self.cycles != 0 && period != 0).then(|| (period + self.pause) * u32::from(self.cycles))
    }

    pub fn audio_gain(&self) -> u16 {
        self.gain
            .saturating_add(self.extra_gain.unwrap_or_default())
    }
    pub fn set_audio_gain(&mut self, percent: u16) {
        (self.gain, self.extra_gain) = split_audio_gain(percent);
    }
    pub(super) fn plain(&self) -> bool {
        self == &Self::default()
    }
    pub(super) fn validate(&self, k: Kind) -> Result<()> {
        if k == Kind::Reactive {
            ensure!(
                self.period
                    .is_some_and(|ms| REACTIVE_DURATIONS.contains(&ms)),
                "Select a Reactive duration of 500, 1500 or 2000 ms."
            );
        }
        ensure!(
            self.period.is_none_or(|p| (1..=MAX_LENGTH).contains(&p))
                && self.pause <= 60000
                && self.cycles <= 100
                && self
                    .speed
                    .is_none_or(|v| k.speed().is_some_and(|r| r.contains(&v)))
                && self.center.iter().all(|&n| n <= 1000)
                && self
                    .canvas_center
                    .is_none_or(|c| k.has_center() && c.iter().all(|v| (-1000..=1000).contains(v)))
                && (10..=400).contains(&self.width)
                && (1..=10).contains(&self.density)
                && valid_audio_gain(self.gain, self.extra_gain)
                && (k == Kind::Audio || self.extra_gain.is_none()),
            "Check the effect speed, timing, width, gain and center point."
        );
        Ok(())
    }
}
impl Kind {
    pub fn speed(self) -> Option<std::ops::RangeInclusive<u16>> {
        match self {
            Self::Wheel => Some(0..=360),
            Self::Wave | Self::Tidal => Some(0..=50),
            Self::Ripple => Some(1..=50),
            _ => None,
        }
    }
    pub fn base_speed(self) -> u16 {
        match self {
            Self::Wheel => 60,
            Self::Wave => 15,
            _ => 10,
        }
    }
    pub fn has_gradient(self) -> bool {
        matches!(self, Self::Wave | Self::Wheel | Self::Spectrum)
    }
    pub fn has_center(self) -> bool {
        matches!(self, Self::Tidal | Self::Wheel | Self::Ripple)
    }
}
impl Layer {
    pub fn change(&mut self, kind: Kind) {
        if self.kind == kind {
            return;
        }
        if self.name == self.kind.label() {
            self.name = kind.label().into();
        }
        self.kind = kind;
        self.reset();
    }
    pub fn reset(&mut self) {
        let default = Self::new(self.kind, self.end);
        self.angle = 0;
        self.opacity = 100;
        self.blend = Blend::default();
        self.reverse = false;
        self.motion = default.motion;
        self.pulse = None;
        self.random_phase = None;
        self.stops = default.stops;
    }
    pub fn period(&self) -> u32 {
        if let Some(speed) = self.motion.speed {
            if speed == 0 {
                return 0;
            }
            // Wheel speed is expressed in degrees per second. Traveling
            // effects use device-relative distances, independent of zoom.
            let span = if self.kind == Kind::Wheel {
                360000
            } else {
                4000 * u32::from(self.kind.base_speed())
            };
            return (span / u32::from(speed)).max(1);
        }
        self.motion.period.unwrap_or(self.end - self.start)
    }
    pub(super) fn progress(&self, ms: u32) -> Option<f32> {
        let period = self.period();
        if period == 0 {
            return Some(0.);
        }
        let elapsed = ms.saturating_sub(self.start);
        if self
            .motion
            .finite_duration(period)
            .is_some_and(|end| elapsed >= end)
        {
            return None;
        }
        let total = period + self.motion.pause;
        let offset = if self.motion.trigger == Some(Trigger::Random) {
            self.random_phase.unwrap_or(total / 3) % total
        } else {
            0
        };
        Some((((elapsed + offset) % total) as f32 / period as f32).min(1.))
    }
    pub(super) fn spectrum(&self, t: f32) -> Rgb {
        if self.motion.palette {
            self.gradient((t.rem_euclid(1.) * 1000.).round() as u16)
        } else {
            rainbow(t)
        }
    }
    pub(super) fn spread(&self, offset: f32) -> f32 {
        (if self.motion.split {
            offset.abs()
        } else {
            offset
        }) * 100.
            / f32::from(self.motion.width)
    }
    pub(super) fn audio_level(&self, level: f32) -> f32 {
        (level * f32::from(self.motion.audio_gain()) * 0.01).clamp(0., 1.)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn audio_meter_extends_the_linear_gain_range_only_for_audio_layers() {
        let mut layer = Layer::new(Kind::Audio, 4000);
        for (gain, level) in [(100, 0.125), (200, 0.25), (400, 0.5), (800, 1.)] {
            layer.motion.set_audio_gain(gain);
            assert_eq!(layer.motion.gain, gain.min(200));
            assert!(layer.motion.validate(Kind::Audio).is_ok());
            assert_eq!(layer.motion.validate(Kind::Static).is_ok(), gain <= 200);
            assert_eq!(layer.audio_level(0.), 0.);
            assert_eq!(layer.audio_level(0.125), level);
            assert_eq!(layer.audio_level(1.), 1.);
        }
        for gain in [0, MAX_AUDIO_GAIN + 1] {
            layer.motion.set_audio_gain(gain);
            assert!(layer.motion.validate(Kind::Audio).is_err());
        }
        for (base, extra) in [
            (201, None),
            (100, Some(1)),
            (200, Some(0)),
            (200, Some(u16::MAX)),
        ] {
            layer.motion.gain = base;
            layer.motion.extra_gain = extra;
            assert!(layer.motion.validate(Kind::Audio).is_err());
        }
    }

    #[test]
    fn speed_pause_and_finite_cycles_are_independent_per_layer() {
        let mut l = Layer::new(Kind::Wheel, 15000);
        l.motion.speed = Some(60);
        l.motion.pause = 350;
        l.motion.cycles = 2;
        assert_eq!(l.progress(3000), Some(0.5));
        assert_eq!(l.progress(6150), Some(1.));
        assert_eq!(l.progress(6350), Some(0.));
        assert_eq!(l.progress(12699), Some(1.));
        assert_eq!(l.progress(12700), None);
        l.motion.speed = Some(0);
        assert_eq!(l.progress(12700), Some(0.));
        l.change(Kind::Static);
        assert_eq!(l.motion, Motion::default());
    }
    #[test]
    fn center_and_palette_affect_what_a_wheel_sends_to_the_device() {
        let m = layout::find(619, 1).unwrap();
        let cell = m.visible().next().unwrap();
        let mut t = Timeline::default();
        t.layers[0].change(Kind::Wheel);
        let sample = |t: &Timeline| t.pixel(1200, 1, m, cell, 0.).unwrap();
        let rgb = sample(&t);
        t.layers[0].motion.center = [0, 1000];
        assert_ne!(rgb, sample(&t));
        t.layers[0].motion.palette = true;
        t.layers[0]
            .stops
            .values_mut()
            .for_each(|v| *v = [55, 212, 31]);
        assert_eq!(sample(&t), [55, 212, 31]);
        t.layers[0].motion.center[0] = 1001;
        assert!(t.validate().is_err());
    }
}
