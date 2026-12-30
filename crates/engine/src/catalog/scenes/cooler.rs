//! The 240 mm controller streams the pump as row 0, then fans 1 and 2.
//! Its caps use 16 LEDs in a common 18-column frame. The last two pump
//! columns are unused. Neither the permanent effect nor its brightness
//! is modified when the temporary scene starts.
use super::*;
use crate::catalog::hanbo::{Lights, PID, ZONES};
use crate::studio::layout;
pub(super) const TARGET: Output = Output::Product(PID);
pub(super) fn panel() -> Panel {
    Panel {
        pid: PID,
        receiver: None,
        slot: None,
        wiring: None,
        map: Some(matrix::Map {
            ports: None,
            id: 0,
            frames: Ok(matrix::Coverage::Full),
        }),
        zones: ZONES
            .into_iter()
            .map(|id| (id, Region::new(0, id, 15)))
            .collect(),
    }
}
pub(super) fn label(id: u8) -> &'static str {
    match id {
        4 => "Pump Cap",
        129 => "Fan 1",
        130 => "Fan 2",
        _ => "Fan",
    }
}
fn selected(program: &Program) -> Result<[bool; 3]> {
    let map = layout::find(PID, 0).context("Missing cooler light map")?;
    ensure!(
        map.frames && map.rows == 3 && map.cols == 18 && map.cells.len() == 52,
        "Unexpected cooler light map"
    );
    Ok(match program {
        Program::Preset(_) => [true; 3],
        Program::Catalog(_) | Program::Zones(_) => bail!("Choose a cooler lighting scene"),
        Program::Layers(t) => ZONES.map(|id| {
            t.layers.iter().any(|l| {
                l.enabled()
                    && l.target.is_none_or(|v| v == TARGET)
                    && (l.mask.is_empty() || l.mask.contains(&id))
                    && l.pixels.as_ref().is_none_or(|p| {
                        map.cells
                            .iter()
                            .any(|c| c.region == id && p.cells.contains(&c.id))
                    })
            })
        }),
    })
}
pub(super) struct Cooler {
    pub(super) game: Option<crate::chroma::Paint>,
    pub(super) token: u64,
    pub(super) program: Program,
    rows: [bool; 3],
    lights: Lights,
    start: Instant,
    verified: Instant,
    meter: Option<meter::Meter>,
}
impl Cooler {
    pub(super) fn probe(&self) -> Result<Panel> {
        Lights::open(Some(&self.lights))?;
        Ok(panel())
    }

    pub(super) fn attach_game(&mut self, paint: &crate::chroma::Paint) -> Result<()> {
        let enabled = self.lights.enabled_rows()?;
        if self.token == 0 {
            self.rows = enabled;
            ensure!(self.rows.contains(&true), "Cooler lighting is off");
        } else {
            ensure!(
                self.rows
                    .iter()
                    .zip(enabled)
                    .all(|(&active, on)| !active || on),
                "Some cooler zones are off"
            );
        }
        self.game = Some(paint.clone());
        Ok(())
    }
    pub(super) fn prepare(
        previous: Option<&Self>,
        requested: &Panel,
        g: &Group,
        p: &Program,
    ) -> Result<Self> {
        ensure!(
            requested == &panel()
                && previous.map(|s| s.token) == g.replacing.get(&TARGET).copied()
                && previous.is_none_or(|s| s.token != g.token),
            "Check the cooler and previous lighting scene"
        );
        let p = requested
            .resolve(p)
            .context("Choose a cooler lighting scene")?
            .into_owned();
        let rows = selected(&p)?;
        ensure!(rows.contains(&true), "Select a light on the cooler.");
        Ok(Self {
            meter: p.audio().then(meter::open).transpose()?,
            program: p,
            game: None,
            rows,
            token: g.token,
            start: g.start,
            verified: Instant::now(),
            lights: Lights::open(previous.map(|s| &s.lights))?,
        })
    }
    pub(super) fn activate(&mut self, old: Option<&mut Self>) -> Result<()> {
        self.lights.begin(old.map(|v| &mut v.lights), self.rows)?;
        self.frame()
    }
    pub(super) fn frame(&mut self) -> Result<()> {
        if let Some(game) = &self.game {
            let mut frame = [0u8; 162];
            for (i, led) in frame.chunks_exact_mut(3).enumerate() {
                led.copy_from_slice(&game.frame.zone(0, i / 18, 3));
            }
            let refresh = self.verified.elapsed() >= Duration::from_secs(1);
            self.lights.show(self.rows, &frame, refresh)?;
            if refresh {
                self.verified = Instant::now();
            }
            return Ok(());
        }
        let peak = self
            .meter
            .as_mut()
            .map(meter::Meter::frame)
            .transpose()?
            .unwrap_or_default();
        let frame = render(&self.program, self.start.elapsed(), peak)?;
        let refresh = self.verified.elapsed() >= Duration::from_secs(1);
        self.lights.show(self.rows, &frame, refresh)?;
        if refresh {
            self.verified = Instant::now()
        }
        Ok(())
    }
    pub(super) fn stop(&mut self) -> Result<()> {
        if !super::device_pid_allowed(PID) {
            self.lights.relinquish();
            return Ok(());
        }
        self.lights.stop()
    }
    pub(super) fn relinquish(&mut self) {
        self.lights.relinquish();
    }
}
fn render(
    program: &Program,
    now: Duration,
    peak: impl Into<crate::meter::Signal> + Copy,
) -> Result<[u8; 162]> {
    let map = layout::find(PID, 0).context("Missing cooler light map")?;
    let mut frame = [0; 162];
    for c in &map.cells {
        let rgb = pixel(program, now, peak, map, c)?;
        for a in &c.leds {
            let offset = (usize::from(a / 32) * 18 + usize::from(a % 32)) * 3;
            frame
                .get_mut(offset..offset + 3)
                .context("Unexpected LED address")?
                .copy_from_slice(&rgb)
        }
    }
    Ok(frame)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cooler_streams_both_colors_of_a_dual_breathing_preset() -> Result<()> {
        let dual = Light {
            effect: 6,
            level: 100,
            ..Default::default()
        };
        let preset = Program::Preset(dual);
        let program = panel().resolve(&preset).unwrap();
        assert_eq!(selected(&program)?, [true; 3]);
        for (ms, color) in [
            (0, [0; 3]),
            (1000, dual.rgb),
            (2000, [0; 3]),
            (3000, dual.alt),
        ] {
            let frame = render(&program, Duration::from_millis(ms), 0.)?;
            for row in frame.chunks_exact(54) {
                assert_eq!(row[..3], color);
            }
        }
        Ok(())
    }

    #[test]
    fn fan_only_layers_do_not_claim_the_cap() -> Result<()> {
        let (g, _, _) = super::super::tests::fixture()?;
        let mut p = g.targets.values().next().unwrap().clone();
        if let Program::Layers(ref mut t) = p {
            for l in &mut t.layers {
                l.target = Some(TARGET);
                l.mask = [129].into_iter().collect();
                l.pixels = None
            }
            assert_eq!(selected(&p)?, [false, true, false]);
            assert!(panel().supports(&p));
        } else {
            panic!("expected layers")
        }
        Ok(())
    }
    #[test]
    fn cooler_frame_uses_52_leds_in_physical_order() -> Result<()> {
        let p = Program::Preset(Light {
            level: 50,
            rgb: [200, 70, 32],
            effect: 1,
            ..Default::default()
        });
        assert!(panel().supports(&p));
        let data = render(&p, Duration::ZERO, 0.)?;
        for (i, pixel) in data.chunks_exact(3).enumerate() {
            assert_eq!(
                pixel,
                if (16..18).contains(&i) {
                    [0; 3]
                } else {
                    [100, 35, 16]
                }
            )
        }
        Ok(())
    }
}
