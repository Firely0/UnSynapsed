//! Older SDK clients submit a timed effect instead of a sequence of frames.
//! Render these on the existing game clock, with the same per-app and
//! per-device policy as a static frame. No input hook or device animation.
//! https://github.com/tgraupmann/UnityRESTChromaSDK#chroma_breathing
//! https://assets.razerzone.com/dev_portal/C%2B%2B/en/_rz_chroma_s_d_k_types_8h_source.html
use super::{Frame, Image, Kind, Plane, Rgb, Value, bgr};
use crate::{chroma::Address, studio::rainbow};
use std::{
    collections::BTreeMap,
    hash::{BuildHasher, RandomState},
    sync::Arc,
    time::Instant,
};

const MOUSE_LEDS: usize = 17;

#[derive(Clone, Copy)]
enum Pattern {
    Static(Rgb),
    Blink(Rgb),
    Breathe(Rgb, Rgb),
    Random,
    Spectrum,
    Wave { reverse: bool },
}

#[derive(Clone, Copy)]
pub(in crate::chroma) struct Program {
    pattern: Pattern,
    led: Option<usize>,
}

impl Program {
    pub(in crate::chroma) fn parse(kind: Kind, value: &Value) -> Option<Self> {
        // Explicit envelope for native partial effects. Old hosts reject
        // this effect name rather than setting the entire mouse to one color.
        let (led, body) = if value["effect"] == "USC_MOUSE_LED" {
            let patch = &value["param"];
            let n = patch["led"].as_u64()?;
            if kind != Kind::Mouse || !(1..=MOUSE_LEDS as u64).contains(&n) {
                return None;
            }
            (Some(n as usize - 1), patch.get("value")?)
        } else {
            (None, value)
        };
        let p = &body["param"];
        let effect = body["effect"].as_str()?;
        if !p.is_null() && !p.is_object() {
            return None;
        }
        // Some Unity serializers emit null fields for unused parameters.
        // Do not accept conflicting selectors, waves over one LED or a
        // request to apply a class-sized effect to an individual lamp.
        let fields = |names: &[&str]| {
            p.as_object().is_none_or(|o| {
                o.iter()
                    .all(|(k, v)| v.is_null() || names.contains(&k.as_str()))
            })
        };
        let pattern = match effect {
            "CHROMA_NONE" if led.is_some() && fields(&[]) => Pattern::Static([0; 3]),
            "CHROMA_STATIC" if led.is_some() && fields(&["color"]) => {
                Pattern::Static(bgr(&p["color"])?)
            }
            "CHROMA_BLINKING" if kind == Kind::Mouse && fields(&["color"]) => {
                Pattern::Blink(bgr(&p["color"])?)
            }
            "CHROMA_BREATHING" if fields(&["color"]) => {
                let color = bgr(&p["color"])?;
                Pattern::Breathe(color, color)
            }
            "CHROMA_BREATHING" if fields(&["type", "color1", "color2"]) => {
                match p["type"].as_u64()? {
                    1 => Pattern::Breathe(bgr(&p["color1"])?, bgr(&p["color2"])?),
                    2 => {
                        for name in ["color1", "color2"] {
                            if !p[name].is_null() {
                                bgr(&p[name])?;
                            }
                        }
                        Pattern::Random
                    }
                    _ => return None,
                }
            }
            "CHROMA_SPECTRUMCYCLING" if fields(&[]) => Pattern::Spectrum,
            "CHROMA_WAVE" if led.is_none() && fields(&["direction"]) => Pattern::Wave {
                reverse: match p["direction"].as_u64()? {
                    1 => false,
                    2 => true,
                    _ => return None,
                },
            },
            _ => return None,
        };
        Some(Self { led, pattern })
    }

    pub(in crate::chroma) fn partial(&self) -> bool {
        self.led.is_some()
    }

    pub(in crate::chroma) fn apply(
        &self,
        target: Address,
        frames: &mut BTreeMap<Address, Canvas>,
        now: Instant,
    ) -> bool {
        let play = Playback {
            pattern: self.pattern,
            start: now,
            seed: if matches!(self.pattern, Pattern::Random) {
                RandomState::new().hash_one(now) as u32
            } else {
                0
            },
        };
        if let Some(index) = self.led {
            // Only change an existing base owned by this session. Never
            // borrow a different game's pixels or erase unrelated model
            // frames in response to a class-wide partial command.
            if !frames.contains_key(&target) {
                return false;
            }
            for (address, canvas) in frames.iter_mut() {
                if address.0 == target.0 {
                    canvas
                        .patches
                        .get_or_insert_with(|| Box::new([None; MOUSE_LEDS]))[index] = Some(play);
                }
            }
        } else {
            target.publish(
                frames,
                Canvas {
                    base: Base::Motion(target.0, play),
                    patches: None,
                },
            );
        }
        true
    }
}

#[derive(Clone, Copy)]
struct Playback {
    pattern: Pattern,
    start: Instant,
    seed: u32,
}

impl Playback {
    // Use one instant for all devices in a snapshot. Take the modulus
    // before converting to f32 so long sessions keep smooth transitions.
    fn elapsed(self, now: Instant) -> f64 {
        now.saturating_duration_since(self.start).as_secs_f64()
    }

    fn color(self, now: Instant) -> Rgb {
        let t = self.elapsed(now);
        match self.pattern {
            Pattern::Static(color) => color,
            Pattern::Blink(color) => {
                if t % 1. < 0.5 {
                    color
                } else {
                    [0; 3]
                }
            }
            Pattern::Spectrum => rainbow((t % 12. / 12.) as f32),
            Pattern::Breathe(..) | Pattern::Random => {
                let cycle = t / 3.;
                let pulse = cycle.floor() as u64;
                let color = match self.pattern {
                    Pattern::Breathe(a, b) => {
                        if pulse.is_multiple_of(2) {
                            a
                        } else {
                            b
                        }
                    }
                    _ => rainbow(
                        (f64::from(self.seed) / 4294967296. + cycle.floor() * 0.61803398875).fract()
                            as f32,
                    ),
                };
                let gain = (std::f64::consts::PI * cycle.fract()).sin().powi(2);
                color.map(|v| (f64::from(v) * gain).round() as u8)
            }
            Pattern::Wave { .. } => unreachable!("a wave requires a complete canvas"),
        }
    }

    fn frame(self, kind: Kind, now: Instant) -> Frame {
        if let Pattern::Wave { reverse } = self.pattern {
            let t = (self.elapsed(now) % 6. / 6.) as f32;
            Frame::pattern(kind, |x, y| {
                let along = if kind == Kind::Mouse { y } else { x };
                rainbow(t - if reverse { 1. - along } else { along } * 0.85)
            })
        } else {
            Frame {
                kind,
                image: Image::Solid(self.color(now)),
            }
        }
    }
}

enum Base {
    Still(Arc<Frame>),
    Motion(Kind, Playback),
}

pub(in crate::chroma) struct Canvas {
    base: Base,
    // Only allocated on a partial mouse change. Further writes to an LED
    // replace the original program and cannot grow the list.
    patches: Option<Box<[Option<Playback>; MOUSE_LEDS]>>,
}

impl Canvas {
    pub(in crate::chroma) fn fixed(frame: Arc<Frame>) -> Self {
        Self {
            base: Base::Still(frame),
            patches: None,
        }
    }

    pub(in crate::chroma) fn sample(&self, now: Instant) -> Arc<Frame> {
        let mut frame = match &self.base {
            Base::Still(frame) => frame.clone(),
            Base::Motion(kind, play) => Arc::new(play.frame(*kind, now)),
        };
        if let Some(patches) = &self.patches {
            let mut plane = match &frame.image {
                Image::Colors(plane) => plane.clone(),
                Image::Solid(color) => Plane {
                    rows: 9,
                    cols: 7,
                    data: vec![*color; 63].into_boxed_slice(),
                    keys: None,
                },
                Image::Hdk(_) => unreachable!("HDK frames do not target mice"),
            };
            for (i, play) in patches.iter().enumerate() {
                if let Some(play) = play {
                    let slot = plane.mouse_led(i + 1);
                    plane.data[slot] = play.color(now);
                }
            }
            frame = Arc::new(Frame {
                kind: Kind::Mouse,
                image: Image::Colors(plane),
            });
        }
        frame
    }
}

#[cfg(test)]
mod tests;
