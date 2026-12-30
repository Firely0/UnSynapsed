//! Reactive is driven by a press, independent of the timeline clock. Only
//! the current fade and its color are needed. Neither is part of a scene file.
use super::*;

// Studio 4 defaults to Medium. The hardware preset encodes Fast, Medium,
// Slow as 1, 2, 3 (Razer lighting-engine main.501f0f6f.js).
pub const REACTIVE_DURATIONS: [u32; 3] = [500, 1500, 2000];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Press {
    pub age_ms: u32,
    pub color: Rgb,
}
impl Press {
    /// Pick a color once per press so all frames and selected layers agree.
    pub fn random_color() -> Rgb {
        use std::hash::{BuildHasher, RandomState};
        let hue = RandomState::new().hash_one(()) % 360;
        rainbow(hue as f32 / 360.)
    }
}

impl Layer {
    pub(super) fn react(&self, base: Rgb, press: Press, now: u32, length: u32) -> Rgb {
        let duration = self.motion.period.unwrap_or(1500);
        // A clip spanning the whole timeline can fade across its loop
        // boundary. A clipped layer must not resurrect an earlier hit.
        if press.age_ms >= duration
            || ((self.start != 0 || self.end != length)
                && press.age_ms > now.saturating_sub(self.start))
        {
            return base;
        }
        let color = if self.motion.random_color {
            press.color
        } else {
            self.gradient(0)
        };
        let lit = self.blend.composite(base, color, self.opacity);
        lerp(lit, base, press.age_ms as f32 / duration as f32)
    }
}

impl Layer {
    /// Only a single selected, visible lock key can follow an indicator.
    /// Filtering out unmapped pixels first would change the semantics of
    /// a chord or a larger selection containing one supported key.
    pub fn lock_key(&self) -> Option<u8> {
        let super::Output::Product(model) = self.target? else {
            return None;
        };
        let selection = self.pixels.as_ref()?;
        if selection.cells.len() != 1 {
            return None;
        }
        let id = *selection.cells.first()?;
        super::layout::find(model, selection.layout)?
            .visible()
            .find(|c| c.id == id)?
            .key
            .filter(|key| matches!(key, 0x39 | 0x47 | 0x53))
    }

    pub fn can_toggle_keys(&self) -> bool {
        let (Some(super::Output::Product(model)), Some(selection)) = (self.target, &self.pixels)
        else {
            return false;
        };
        self.quick.is_none()
            && !matches!(self.kind, Kind::Audio | Kind::Battery | Kind::Reactive)
            && crate::catalog::PRODUCTS
                .get(&model)
                .is_some_and(|p| matches!(p.family, "Keyboard" | "Keypad"))
            && super::layout::find(model, selection.layout).is_some_and(|map| {
                map.frames
                    && map
                        .visible()
                        .any(|c| c.key.is_some() && selection.cells.contains(&c.id))
            })
    }

    pub fn uses_keys(&self) -> bool {
        self.kind == Kind::Reactive || self.motion.toggle_on_keys || self.button_trigger()
    }
}

impl Timeline {
    /// All key-driven layers share the Reactive input and consent rules.
    pub fn reactive(&self) -> bool {
        self.layers.iter().any(|l| l.enabled() && l.uses_keys())
    }

    /// Only these layers require an input reader on the lighting target.
    /// Linked layers use their approved source, even for a Reactive fade.
    pub(crate) fn local_reactive(&self) -> bool {
        self.layers
            .iter()
            .any(|l| l.enabled() && l.uses_keys() && !l.button_trigger())
    }

    /// A whole-zone, single-color layer can use the device's own key
    /// detection. Never substitute a firmware preset for a layer stack.
    pub(crate) fn native_reactive(&self) -> Option<Light> {
        let mut layers = self.layers.iter().filter(|l| l.enabled());
        let l = layers.next()?;
        if l.kind != Kind::Reactive
            || l.motion.toggle_on_keys
            || l.motion.trigger.is_some()
            || l.pixels.is_some()
            || l.motion.random_color
            || l.quick.is_some()
            || l.start != 0
            || l.end != self.length
            || l.blend != Blend::Normal
            || l.opacity != 100
            || layers.next().is_some()
        {
            return None;
        }
        let duration = l.motion.period?;
        let speed = REACTIVE_DURATIONS.iter().position(|&ms| ms == duration)? as u8 + 1;
        Some(Light {
            rgb: l.gradient(0),
            effect: 5,
            speed,
            level: self.level,
            ..Light::default()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reactive_is_idle_until_triggered_and_fades_over_the_selected_keys_only() -> Result<()> {
        let map = layout::find(0x295, 1).unwrap();
        let mut keys = map.visible().filter(|cell| cell.key.is_some());
        let a = keys.next().unwrap();
        let b = keys.next().unwrap();
        let mut layer = Layer::new(Kind::Reactive, 4000);
        layer.target = Some(Output::Product(0x295));
        layer.pixels = Some(layout::Selection {
            layout: 1,
            cells: [a.id].into(),
        });
        let mut base = Layer::new(Kind::Static, 4000);
        base.stops = [(0, [0, 0, 200]), (1000, [0, 0, 200])].into();
        let t = Timeline {
            layers: vec![layer, base],
            ..Default::default()
        };
        t.validate()?;
        let hit = |age_ms| {
            Some(Press {
                age_ms,
                color: [255, 0, 0],
            })
        };
        let sample = |c, p| t.pixel_with_press(100, 5, map, c, 0., p);
        assert_eq!(sample(a, None)?, [0, 0, 200]);
        assert_eq!(sample(a, hit(0))?, [0, 255, 0]);
        assert_eq!(sample(a, hit(750))?, [0, 128, 100]);
        assert_eq!(sample(a, hit(1500))?, [0, 0, 200]);
        assert_eq!(sample(b, hit(0))?, [0, 0, 200]);
        assert!(t.native_reactive().is_none());
        let mut t = t;
        t.layers[0].motion.random_color = true;
        t.layers[0].opacity = 50;
        t.layers[0].start = 100;
        assert_eq!(t.pixel_with_press(102, 5, map, a, 0., hit(3))?, [0, 0, 200]);
        assert_eq!(
            t.pixel_with_press(102, 5, map, a, 0., hit(0))?,
            [128, 0, 100]
        );
        t.layers[0].visible = false;
        assert!(!t.reactive());
        assert_eq!(t.pixel_with_press(102, 5, map, a, 0., hit(0))?, [0, 0, 200]);
        Ok(())
    }

    #[test]
    fn reactive_keeps_its_speed_without_turning_layered_effects_into_presets() -> Result<()> {
        let mut t = Timeline::default();
        t.layers[0].change(Kind::Reactive);
        assert_eq!(t.layers[0].motion.period, Some(1500));
        for (ms, speed) in REACTIVE_DURATIONS.into_iter().zip([1, 2, 3]) {
            t.layers[0].motion.period = Some(ms);
            t.validate()?;
            let light = t.native_reactive().unwrap();
            assert_eq!(
                (light.effect, light.speed, light.rgb),
                (5, speed, [0, 255, 0])
            );
            assert_eq!(
                serde_json::from_str::<Timeline>(&serde_json::to_string(&t)?)?,
                t
            );
        }
        t.layers[0].motion.random_color = true;
        assert!(t.native_reactive().is_none());
        t.layers[0].motion.period = Some(499);
        assert!(t.validate().is_err());
        t.layers[0].change(Kind::Static);
        assert!(!t.layers[0].motion.random_color);
        assert!(!serde_json::to_string(&t)?.contains("random_color"));
        Ok(())
    }
}
