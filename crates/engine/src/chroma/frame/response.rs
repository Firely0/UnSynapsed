//! Legacy SDK duration codes select Studio's local fade lengths. A request
//! carries only a color, duration and optional mouse LED, never an input.
use super::*;
use crate::studio::REACTIVE_DURATIONS;
use std::time::Duration;

#[derive(Clone, Copy)]
pub(in crate::chroma) struct Response {
    led: Option<usize>,
    color: Rgb,
    duration: Duration,
}

impl Response {
    pub(in crate::chroma) fn parse(kind: Kind, value: &Value) -> Option<Self> {
        if !matches!(kind, Kind::Keyboard | Kind::Keypad | Kind::Mouse) {
            return None;
        }
        let (led, body) = if value["effect"] == "USC_MOUSE_LED" {
            let patch = value.get("param")?;
            let index = patch.get("led")?.as_u64()?;
            if kind != Kind::Mouse
                || value.as_object()?.len() != 2
                || !(1..=super::legacy::MOUSE_LEDS as u64).contains(&index)
                || patch.as_object()?.len() != 2
            {
                return None;
            }
            (Some(index as usize), patch.get("value")?)
        } else {
            (None, value)
        };
        if body["effect"] != "CHROMA_REACTIVE" || body.as_object()?.len() != 2 {
            return None;
        }
        let p = body.get("param")?;
        if p.as_object()?
            .keys()
            .any(|k| !matches!(k.as_str(), "duration" | "color"))
        {
            return None;
        }
        let index = usize::try_from(p["duration"].as_u64()?.checked_sub(1)?).ok()?;
        Some(Self {
            led,
            color: bgr(p.get("color")?)?,
            duration: Duration::from_millis(u64::from(*REACTIVE_DURATIONS.get(index)?)),
        })
    }

    pub(in crate::chroma) fn partial(self) -> bool {
        self.led.is_some()
    }

    pub(in crate::chroma) fn background(self, kind: Kind, base: Option<&Frame>) -> Option<Frame> {
        if let Some(led) = self.led {
            return base?.mouse_patch(led, [0; 3]);
        }
        Some(Frame {
            kind,
            image: Image::Solid([0; 3]),
        })
    }

    pub(in crate::chroma) fn draw(self, frame: &Frame, age: Duration) -> Option<Frame> {
        if age >= self.duration {
            return None;
        }
        let gain = 1. - age.as_secs_f64() / self.duration.as_secs_f64();
        let rgb = self.color.map(|c| (f64::from(c) * gain).round() as u8);
        if let Some(led) = self.led {
            return frame.mouse_patch(led, rgb);
        }
        let image = match &frame.image {
            Image::Solid(_) => Image::Solid(rgb),
            // A priority hotkey or health overlay uses the separate key
            // plane. Replace only the background underneath those keys.
            Image::Colors(plane) if frame.kind == Kind::Keyboard => {
                let mut p = plane.clone();
                p.data.fill(rgb);
                Image::Colors(p)
            }
            _ => return None,
        };
        Some(Frame {
            kind: frame.kind,
            image,
        })
    }
}

impl Frame {
    fn mouse_patch(&self, led: usize, color: Rgb) -> Option<Self> {
        if self.kind != Kind::Mouse {
            return None;
        }
        let mut plane = self.mouse_plane()?;
        let slot = plane.mouse_led(led);
        *plane.data.get_mut(slot)? = color;
        Some(Self {
            kind: Kind::Mouse,
            image: Image::Colors(plane),
        })
    }

    pub(super) fn mouse_plane(&self) -> Option<Plane> {
        match &self.image {
            Image::Colors(plane) => Some(plane.clone()),
            Image::Solid(color) => Some(Plane {
                rows: 9,
                cols: 7,
                data: vec![*color; 63].into_boxed_slice(),
                keys: None,
            }),
            Image::Hdk(_) => None,
        }
    }
}
