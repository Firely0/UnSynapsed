//! One temporary sampler shared by the exact room layouts selected at Start.
//! No source, image, display identity or effect program leaves this session.
use super::{Ambient, Area, Batch, Display, Layer, Program, Projection, Rate, Rgb, Timeline};
use crate::studio::{
    Kind,
    ambient::{Tuning, View},
    layout::Layout,
    quick::Live,
};
use anyhow::{Context, Result, ensure};

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct Request {
    pub display: Display,
    pub region: [u8; 4],
    pub rate: Rate,
    pub spatial: bool,
    pub tuning: Tuning,
}

pub const MAX_LIGHTS: usize = 32;
pub const MAX_FPS: u8 = 25;

pub struct Sampler {
    live: Option<Ambient>,
    source: Program,
    counts: Vec<usize>,
    spatial: bool,
}

impl Sampler {
    /// Validate geometry without requesting the display. All lights see the
    /// same region. Their shapes are independent, even for duplicate models.
    pub fn plan(request: Request, layouts: &[&Layout]) -> Result<Self> {
        let Request {
            display,
            region,
            rate,
            spatial,
            tuning,
        } = request;
        let area = Area(region);
        area.rect(100, 100)?;
        ensure!(
            super::available() && (display != Display::Default || crate::TEST_SUPPORT),
            "Check the display selection before starting Ambient."
        );
        ensure!(rate.fps() <= MAX_FPS.into(), "Invalid lighting frame rate");
        ensure!(
            (1..=MAX_LIGHTS).contains(&layouts.len()),
            "Check the lighting layout and live frame support"
        );
        let mut t = Timeline {
            level: 100,
            layers: Vec::new(),
            ..Default::default()
        };
        let mut counts = Vec::new();
        for layout in layouts {
            // The room packetizer identifies cells by their checked wire
            // order. Refuse sparse, hidden, repeated or out-of-range indices.
            ensure!(
                layout.frames
                    && !layout.size.contains(&0)
                    && (1..=240).contains(&layout.cells.len())
                    && layout.cells.iter().enumerate().all(|(i, c)| {
                        c.visible()
                            && usize::from(c.id) == i
                            && c.bounds[0] <= layout.size[0]
                            && c.bounds[1] <= layout.size[1]
                    }),
                "Invalid LED matrix dimensions"
            );
            counts.push(layout.cells.len());
            if !spatial && !t.layers.is_empty() {
                continue;
            }
            let mut layer = Layer::new(Kind::Static, t.length);
            layer.quick = Some(Live {
                rate,
                screen: Some(area),
                random: false,
                argb_fps: None,
            });
            layer.display = display;
            let mut projection = Projection::new(View::WHOLE, layout, spatial, rate);
            projection.tune(tuning)?;
            layer.projection = Some(projection);
            t.layers.push(layer);
        }
        #[cfg(target_os = "linux")]
        if spatial {
            let lines = crate::studio::ambient::native::Scanlines::arranged(
                layouts.iter().map(|&l| (View::WHOLE, l)),
            );
            for layer in &mut t.layers {
                layer.projection.as_mut().unwrap().scanlines = lines;
            }
        }
        Ok(Self {
            live: Some(Ambient::default()),
            source: Program::Layers(t),
            counts,
            spatial,
        })
    }

    /// Call only on the worker while the desktop lease is active. The first
    /// consumer refreshes all projections in one batch. Pending permission
    /// sends no placeholder colors. An error ends this grant permanently.
    pub fn sample(&mut self, index: usize) -> Result<Option<Vec<Rgb>>> {
        self.sample_in(index, &mut Batch::default())
    }

    #[cfg(feature = "test-support")]
    pub fn sample_fixture(&mut self, index: usize, batch: &mut Batch) -> Result<Option<Vec<Rgb>>> {
        self.sample_in(index, batch)
    }

    fn sample_in(&mut self, index: usize, batch: &mut Batch) -> Result<Option<Vec<Rgb>>> {
        let mut live = self
            .live
            .take()
            .context("The desktop closed the session.")?;
        let n = *self
            .counts
            .get(index)
            .context("The lighting target changed.")?;
        let ready = live.refresh(&mut self.source, 0, batch)?;
        #[cfg(target_os = "linux")]
        if let Some(error) = live.take_warning() {
            return Err(error);
        }
        ensure!(!live.interrupted, "The desktop closed the session.");
        super::super::require_management()?;
        let colors = if !ready {
            None
        } else {
            let Program::Layers(t) = &self.source else {
                unreachable!()
            };
            if self.spatial {
                let projection = t.layers[index].projection.as_ref().unwrap();
                Some(
                    (0..n)
                        .map(|i| projection.color(i as u16))
                        .collect::<Option<Vec<_>>>()
                        .context("Invalid LED matrix dimensions")?,
                )
            } else {
                let color = t.layers[0]
                    .ambient_average
                    .context("Could not read the selected screen region.")?;
                Some(vec![color; n])
            }
        };
        self.live = Some(live);
        Ok(colors)
    }
}

#[cfg(test)]
mod tests;
