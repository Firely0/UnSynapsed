//! Quick Effects in Studio use the original Light numbering. In particular,
//! 6 means dual breathing here, but ripple on the wire. Resolve a scene per
//! connected output without mutating a saved preset or its other targets.
use super::*;
use crate::studio::{Layer, REACTIVE_DURATIONS, Timeline, layout};
use std::borrow::Cow;

impl Panel {
    pub(super) fn resolve<'a>(&self, program: &'a Program) -> Option<Cow<'a, Program>> {
        if self.supports_render(program) {
            return Some(Cow::Borrowed(program));
        }
        let Program::Preset(light) = program else {
            return None;
        };
        let live = self.room_layer(*light)?;
        self.supports_render(&live).then_some(Cow::Owned(live))
    }

    fn room_layer(&self, light: Light) -> Option<Program> {
        if light.level > 100 || !(1..=3).contains(&light.speed) {
            return None;
        }
        let speed = usize::from(light.speed - 1);
        let (kind, period) = match light.effect {
            4 => (Kind::Wave, [6000, 4000, 2500][speed]),
            5 => (Kind::Reactive, REACTIVE_DURATIONS[speed]),
            // A single Breathing envelope always peaks on the second
            // color. Two separate pulses let both colors reach full intensity.
            6 => (Kind::Gradient, 4000),
            8 => (Kind::Fire, 4000),
            9 => (Kind::Tidal, 4000),
            10 if meter::AVAILABLE => (Kind::Audio, 4000),
            // Battery Level needs a dedicated telemetry source.
            _ => return None,
        };
        let model = PRODUCTS.get(&self.pid)?.model;
        let mut layer = Layer::new(kind, 120_000);
        layer.target = Some(Output::Product(model));
        layer.motion.period = Some(period);
        layer.reverse = kind == Kind::Wave && light.reverse;
        if kind == Kind::Gradient {
            layer.stops = [
                (0, [0; 3]),
                (250, light.rgb),
                (500, [0; 3]),
                (750, light.alt),
                (1000, [0; 3]),
            ]
            .into();
        } else if matches!(kind, Kind::Reactive | Kind::Tidal | Kind::Audio) {
            let other = if kind == Kind::Reactive {
                light.rgb
            } else {
                light.alt
            };
            layer.stops = [(0, light.rgb), (500, other), (1000, light.rgb)].into();
        }
        // A whole-zone reactive layer can use a native command. stream_layout
        // checks every zone before allowing it or a mapped keyboard fallback.
        // Other animations may only stream to a verified custom frame map.
        if kind != Kind::Reactive {
            let (id, true) = self.lighting_map()? else {
                return None;
            };
            let ports = self.port_map();
            let map = ports.as_ref().or_else(|| layout::find(model, id))?;
            if !map.frames || (strips::spec(self.pid).is_some() && ports.is_none()) {
                return None;
            }
            layer.pixels = Some(layout::Selection {
                layout: id,
                cells: map.all(),
            });
        }
        let timeline = Timeline {
            length: layer.end,
            level: light.brightness(),
            layers: vec![layer],
            ..Default::default()
        };
        Some(Program::Layers(timeline))
    }
}
