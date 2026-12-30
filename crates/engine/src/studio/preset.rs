//! Studio Quick Effects and named scenes. Never encode playback options as
//! device settings. Existing scenes can have a leftover Wave speed, which
//! must not switch Spectrum or dual breathing away from the native preset.
use super::{Kind, Layer, Light, REACTIVE_DURATIONS, Timeline, ambient};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Playback {
    /// Same ordering as device Quick Effects. 0 selects the default animation.
    pub speed: u8,
    /// Zero keeps automatic selection, including firmware on native effects.
    pub fps: u8,
    pub sensitivity: u16,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub extra_gain: Option<u16>,
}

impl Default for Playback {
    fn default() -> Self {
        Self {
            speed: 0,
            fps: 0,
            sensitivity: 100,
            extra_gain: None,
        }
    }
}

impl Playback {
    pub const RATES: [u8; 5] = [0, 10, 15, 20, 30];

    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    pub fn audio_gain(&self) -> u16 {
        self.sensitivity
            .saturating_add(self.extra_gain.unwrap_or_default())
    }

    pub fn set_audio_gain(&mut self, percent: u16) {
        (self.sensitivity, self.extra_gain) = super::split_audio_gain(percent);
    }

    pub fn available(effect: u8) -> bool {
        matches!(effect, 3 | 6 | 8 | 10)
    }

    fn valid(self, effect: u8) -> bool {
        if !Self::available(effect) {
            return self.is_default();
        }
        Self::RATES.contains(&self.fps)
            && if effect == 10 {
                self.speed == 0 && super::valid_audio_gain(self.sensitivity, self.extra_gain)
            } else {
                self.speed <= 3 && self.sensitivity == 100 && self.extra_gain.is_none()
            }
    }

    pub(super) fn period(self, normal: u32) -> u32 {
        match self.speed {
            1 => normal / 2,
            3 => normal * 2,
            _ => normal,
        }
    }

    fn fps(self) -> u8 {
        if self.fps == 0 { 30 } else { self.fps }
    }
}

impl Light {
    pub fn valid_scene(&self) -> bool {
        self.level <= 100
            && self.effect <= 10
            && (1..=3).contains(&self.speed)
            && self.playback.valid(self.effect)
    }

    /// The caller binds the timeline to validated zones or an exact LED map.
    pub(crate) fn preset_timeline(self) -> Option<Timeline> {
        if !self.valid_scene() {
            return None;
        }
        let speed = usize::from(self.speed - 1);
        let (kind, period) = match self.effect {
            // Keep the firmware default unless the user explicitly selected software playback.
            3 if !self.playback.is_default() => (Kind::Spectrum, self.playback.period(12000)),
            4 => (Kind::Wave, [6000, 4000, 2500][speed]),
            5 => (Kind::Reactive, REACTIVE_DURATIONS[speed]),
            6 => (Kind::Breathing, self.playback.period(4000)),
            8 => (Kind::Fire, self.playback.period(4000)),
            9 => (Kind::Tidal, 4000),
            10 if crate::meter::AVAILABLE => (Kind::Audio, 4000),
            // Battery Level needs a dedicated telemetry source.
            _ => return None,
        };
        let mut layer = Layer::new(kind, 120_000);
        layer.motion.period = Some(period);
        if Playback::available(self.effect) {
            layer.preset_rate = Some(ambient::Rate::new(self.playback.fps()));
        }
        layer.motion.set_audio_gain(self.playback.audio_gain());
        layer.reverse = kind == Kind::Wave && self.reverse;
        if matches!(
            kind,
            Kind::Breathing | Kind::Reactive | Kind::Tidal | Kind::Audio
        ) {
            let other = if kind == Kind::Reactive {
                self.rgb
            } else {
                self.alt
            };
            layer.stops = [(0, self.rgb), (500, other), (1000, self.rgb)].into();
        }
        Some(Timeline {
            length: layer.end,
            level: self.brightness(),
            layers: vec![layer],
            ..Default::default()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{DOCK, DOCK_ZONE, Profile, route};
    use crate::studio::{Output, Program};

    #[test]
    fn audio_meter_retains_legacy_percentages_and_rejects_invalid_boosts() -> anyhow::Result<()> {
        let old = r#"{"speed":0,"fps":30,"sensitivity":200}"#;
        let mut p: Playback = serde_json::from_str(old)?;
        assert_eq!(p.audio_gain(), 200);
        assert_eq!(serde_json::to_string(&p)?, old);
        for gain in [201, 400, 800] {
            p.set_audio_gain(gain);
            assert!(p.valid(10));
            assert_eq!(p.audio_gain(), gain);
            assert_eq!(p.sensitivity, 200);
            assert_eq!(
                serde_json::from_str::<Playback>(&serde_json::to_string(&p)?)?,
                p
            );
        }
        p.set_audio_gain(200);
        assert_eq!(serde_json::to_string(&p)?, old);
        for (base, extra) in [(100, 1), (200, 0), (200, 601), (200, u16::MAX)] {
            p.sensitivity = base;
            p.extra_gain = Some(extra);
            assert!(!p.valid(10));
            assert!(!p.valid(6));
        }
        Ok(())
    }

    #[test]
    fn old_scene_bytes_stay_stable_and_only_studio_accepts_tuning() -> anyhow::Result<()> {
        let legacy = r#"{"disabled":false,"random":false,"effect":3,"rgb":[1,2,3],"alt":[4,5,6],"level":75,"speed":3,"reverse":true}"#;
        let mut scene: Light = serde_json::from_str(legacy)?;
        assert_eq!(serde_json::to_string(&scene)?, legacy);
        assert!(scene.preset_timeline().is_none());
        let mut profile = Profile::default();
        profile.lights.insert(DOCK_ZONE, scene);
        profile.validate(route(DOCK))?;
        scene.playback.speed = 1;
        assert_eq!(
            serde_json::from_str::<Light>(&serde_json::to_string(&scene)?)?,
            scene
        );
        assert!(Program::Preset(scene).supports(true));
        assert!(!Program::Zones([(DOCK_ZONE, scene)].into()).supports(true));
        profile.lights.insert(DOCK_ZONE, scene);
        assert!(profile.validate(route(DOCK)).is_err());
        for (effect, speed, fps, sensitivity) in [
            (1, 0, 30, 100),
            (3, 4, 0, 100),
            (6, 0, 31, 100),
            (8, 1, 15, 200),
            (10, 1, 0, 100),
            (10, 0, 0, 0),
            (10, 0, 0, 201),
        ] {
            let invalid = Light {
                effect,
                playback: Playback {
                    speed,
                    fps,
                    sensitivity,
                    ..Default::default()
                },
                ..scene
            };
            assert!(!invalid.valid_scene());
            assert!(invalid.preset_timeline().is_none());
        }
        Ok(())
    }

    #[test]
    fn frame_rate_never_retimes_the_animation_or_grants_startup() -> anyhow::Result<()> {
        for (effect, normal) in [(3, 12000), (6, 4000), (8, 4000)] {
            for (speed, period) in [(1, normal / 2), (2, normal), (3, normal * 2)] {
                for fps in Playback::RATES {
                    let light = Light {
                        effect,
                        playback: Playback {
                            speed,
                            fps,
                            ..Default::default()
                        },
                        ..Light::default()
                    };
                    let t = light.preset_timeline().unwrap();
                    t.validate()?;
                    assert_eq!(t.layers[0].motion.period, Some(period));
                    let hz = if fps == 0 { 30 } else { fps };
                    assert_eq!(t.frame_interval(), ambient::Rate::new(hz).interval());
                    assert_eq!(
                        t.sample(0, 1, 0, None, 0.)?,
                        t.sample(period, 1, 0, None, 0.)?
                    );
                    let program = Program::Layers(t);
                    assert!(!program.audio() && !program.screen());
                    assert!(!program.startup_safe(Output::Dock));
                    assert!(!program.frame_quick_startup_safe(Output::Product(0x28d)));
                }
            }
        }
        Ok(())
    }

    #[test]
    fn dual_breathing_has_two_full_pulses_and_distinct_in_between_frames() -> anyhow::Result<()> {
        let light = Light {
            effect: 6,
            rgb: [255, 0, 0],
            alt: [0, 255, 0],
            ..Default::default()
        };
        let t = light.preset_timeline().unwrap();
        let sample = |ms| t.sample(ms, 1, 0, None, 0.);
        for (i, color) in [light.rgb, light.alt].into_iter().enumerate() {
            let start = (i as u32) * 2000;
            assert_eq!(sample(start)?, [0; 3]);
            assert_eq!(sample(start + 1000)?, color);
            let mut prev = 0;
            for frame in 1..=30 {
                let ms = start + frame * 1000 / 30;
                let current = sample(ms)?;
                assert!(current[i] > prev);
                assert_eq!(current[1 - i], 0);
                prev = current[i];
            }
            assert_eq!(sample(start + 2000)?, [0; 3]);
        }
        Ok(())
    }
}
