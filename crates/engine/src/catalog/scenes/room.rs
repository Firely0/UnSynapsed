//! Quick Effects in Studio use the original Light numbering. In particular,
//! 6 means dual breathing here, but ripple on the wire. Resolve a scene per
//! connected output without mutating a saved preset or its other targets.
use super::*;
use crate::studio::layout;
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
        let model = PRODUCTS.get(&self.pid)?.model;
        let mut timeline = light.preset_timeline()?;
        let layer = &mut timeline.layers[0];
        layer.target = Some(Output::Product(model));
        // A whole-zone reactive layer can use a native command. stream_layout
        // checks every zone before allowing it or a mapped keyboard fallback.
        // Other animations may only stream to a verified custom frame map.
        if layer.kind != Kind::Reactive {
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
        Some(Program::Layers(timeline))
    }
}
