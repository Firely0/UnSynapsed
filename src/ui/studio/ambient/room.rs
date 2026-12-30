//! Room lights use their own temporary selection. They share Studio's
//! display picker, crop editor, color controls and desktop permission rules.
use super::*;
use scenes::ambient::room::{MAX_FPS, Request};

pub(in crate::ui) struct RoomDisplay {
    displays: displays::Displays,
    region: [i32; 4],
    rate: Rate,
    spatial: bool,
    tuning: Tuning,
}

impl Default for RoomDisplay {
    fn default() -> Self {
        Self {
            displays: Default::default(),
            region: [0, 0, 100, 100],
            rate: Rate::default(),
            spatial: true,
            tuning: Tuning::default(),
        }
    }
}

impl RoomDisplay {
    pub(in crate::ui) fn draw(&mut self, ui: &mut Ui) -> Option<Request> {
        let wayland = wayland();
        let ready = self.displays.draw(ui, wayland);
        screen_region(ui, &mut self.region, self.displays.selected());
        ui.horizontal_wrapped(|ui| {
            ui.selectable_value(&mut self.spatial, true, tr("Map colors to LEDs"));
            ui.selectable_value(&mut self.spatial, false, tr("One color"));
        });
        if let Some(rate) = limited_rate(ui, "Refresh Rate", Some(self.rate), MAX_FPS) {
            self.rate = rate;
        }
        CollapsingHeader::new(tr("Advanced")).show(ui, |ui| adjust_tone(ui, &mut self.tuning));
        caption(ui, ambient_notice(wayland));
        if !scenes::ambient_available() {
            caption(
                ui,
                tr("Ambient needs a compatible desktop screen capture service."),
            );
            return None;
        }
        ready.then(|| Request {
            display: self.displays.choice(wayland),
            region: self.region.map(|n| n as u8),
            rate: self.rate,
            spatial: self.spatial,
            tuning: self.tuning,
        })
    }
}

pub(in crate::ui) fn region_summary(r: Request) -> String {
    let source = match r.display {
        scenes::AmbientDisplay::Native(m) => displays::display_name(m),
        scenes::AmbientDisplay::Wayland { .. } => "Wayland".into(),
        scenes::AmbientDisplay::Default => tr("Primary").to_string(),
    };
    let [x, y, right, bottom] = r.region;
    let rate = trf!("Up to {0} fps", r.rate.fps());
    let mapping = if r.spatial {
        tr("Map colors to LEDs")
    } else {
        tr("One color")
    };
    format!("{source} · {rate} · X {x}%–{right}% · Y {y}%–{bottom}% · {mapping}")
}
