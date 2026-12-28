//! A temporary game layer on the very same validated Studio player. Retain
//! its original restore point, and never run the input, audio or screen
//! samplers just to render a game frame. Token zero is internal and cannot
//! collide with a user scene or appear in Studio's token list.
use super::*;
use crate::chroma::Paint;
use std::collections::BTreeSet;

pub(super) struct Layer {
    paint: Paint,
    stream: Option<matrix::Stream>,
}

impl Zone {
    fn lit(&self) -> bool {
        !matches!(self.last.level, Value::Brightness(0))
            && !matches!(self.last.color, Value::Effect(0, _))
    }
}

impl Player {
    pub(super) fn attach_game(&mut self, panel: &Panel, paint: &Paint) -> Result<()> {
        // Custom mode switches all hardware regions at once. If any are
        // switched off, leave them alone and use individual zones instead.
        let lit = self.zones.values().filter(|z| z.lit()).count();
        let all_lit = lit == self.zones.len();
        ensure!(
            lit > 0 || self.nommo.is_some(),
            "All lighting zones are off"
        );
        ensure!(
            all_lit || self.stream.is_none(),
            "Some Studio zones are off"
        );
        let stream = if all_lit
            && self.stream.is_none()
            && self.nommo.is_none()
            && self.zones.len() == panel.zones.len()
            && let Some((id, true)) = panel.lighting_map()
        {
            Some(matrix::Stream::open(panel, id)?)
        } else {
            None
        };
        ensure!(
            self.stream.is_some()
                || stream.is_some()
                || self.nommo.is_some()
                || self
                    .zones
                    .values()
                    .all(|z| !z.lit() || z.region.mask & 2 != 0),
            "This device cannot display game colors on the active zones"
        );
        ensure!(
            !self.zones.values().any(|z| z.region.shared_argb)
                || self.stream.is_some()
                || stream.is_some(),
            "Shared ARGB effects need a verified full-controller stream"
        );
        // The game can release ownership before its first lighting tick.
        self.ambient.interrupt();
        if let Some(stream) = &mut self.stream {
            stream.stop_fast();
        }
        self.game = Some(Layer {
            paint: paint.clone(),
            stream,
        });
        Ok(())
    }
    pub(super) fn game_frame(&mut self, full: bool) -> Result<()> {
        let game = self.game.as_mut().context("No active game frame")?;
        let frame = &game.paint.frame;
        if let Some(s) = &mut self.nommo {
            let mut rgb = [0; 36];
            for (n, led) in rgb.chunks_exact_mut(3).enumerate() {
                led.copy_from_slice(&frame.zone(16 + (n / 6) as u8, 1 - n / 6, 2));
            }
            return s.show(&mut self.link, &rgb, full);
        }
        if let Some(stream) = self.stream.as_mut().or(game.stream.as_mut()) {
            let data = stream.game_image(frame)?;
            return stream.update(&mut self.link, &self.key, &mut self.zones, data, None, full);
        }
        let count = self.zones.len();
        for (index, (&id, zone)) in self.zones.iter_mut().enumerate() {
            if !zone.lit() {
                continue;
            }
            let target = Frame {
                level: zone.last.level,
                color: Value::Effect(1, frame.zone(id, index, count)),
            };
            if full || zone.last != target {
                zone.put(&mut self.link, &self.key, target)?;
            }
        }
        Ok(())
    }
}

pub(super) fn initial(pid: u16) -> (Program, Group) {
    let program = Program::Preset(Light {
        effect: 1,
        ..Default::default()
    });
    let target = Output::Product(PRODUCTS[&pid].model);
    let group = Group {
        pid,
        token: 0,
        slot: 0,
        targets: [(target, program.clone())].into(),
        panels: BTreeMap::new(),
        replacing: BTreeMap::new(),
        start: Instant::now(),
    };
    (program, group)
}

impl Bank {
    pub fn game_owner(&self, out: Output) -> Option<u64> {
        if out == cooler::TARGET {
            return Some(self.1.as_ref()?.game.as_ref()?.owner);
        }
        Some(self.0.get(&out)?.game.as_ref()?.paint.owner)
    }

    pub fn game(
        &mut self,
        pid: u16,
        paint: &Paint,
        begin: bool,
        routes: &radio::Routes,
    ) -> Result<()> {
        let key = Output::Product(PRODUCTS[&pid].model);
        if key == cooler::TARGET {
            if let Some(c) = self.1.as_mut() {
                if c.game.is_some() {
                    c.game = Some(paint.clone());
                } else if begin {
                    c.attach_game(paint)?;
                }
            } else if begin {
                let (program, group) = initial(pid);
                let mut c = cooler::Cooler::prepare(None, &cooler::panel(), &group, &program)?;
                c.attach_game(paint)?;
                if let Err(e) = c.activate(None) {
                    c.stop()
                        .context("Check cooler lighting after interrupted game activation")?;
                    return Err(e);
                }
                self.1 = Some(Box::new(c));
            }
            return Ok(());
        }
        if let Some(p) = self.0.get_mut(&key) {
            ensure!(p.link.pid == pid, "Lighting connection changed");
            if let Some(layer) = p.game.as_mut() {
                layer.paint = paint.clone();
            } else if begin {
                if p.nommo.is_some() {
                    p.game = Some(Layer {
                        paint: paint.clone(),
                        stream: None,
                    });
                } else {
                    let zones = p.zones.iter().map(|(id, z)| (*id, z.region)).collect();
                    let panel = Panel {
                        pid,
                        receiver: routes.get(&pid).copied(),
                        slot: p.key.slot().cloned(),
                        map: matrix::probe(&mut p.link, &zones),
                        zones,
                        wiring: None,
                    };
                    p.attach_game(&panel, paint)?;
                }
            }
        } else if begin {
            let (program, group) = initial(pid);
            let panel = Panel::probe(pid, routes)?;
            let mut p = Player::prepare(open(pid, routes)?, routes, &panel, &group, program, None)?;
            p.attach_game(&panel, paint)?;
            self.0.insert(key, p);
        }
        Ok(())
    }

    pub fn end_games(&mut self, keep: &BTreeSet<Output>) -> Result<()> {
        let mut error = None;
        if !keep.contains(&cooler::TARGET)
            && let Some(c) = self.1.as_mut()
            && c.game.take().is_some()
        {
            if c.token == 0 {
                error = c.stop().err();
                self.1 = None;
            } else if let Err(e) = c.frame() {
                error = Some(c.stop().err().unwrap_or(e));
                self.1 = None;
            }
        }
        let mut remove = Vec::new();
        for (&target, p) in &mut self.0 {
            if keep.contains(&target) || p.game.take().is_none() {
                continue;
            }
            if p.token == 0 {
                remove.push(target);
            } else if let Err(e) = p.frame() {
                error = Some(e);
                remove.push(target);
            }
        }
        for t in remove {
            if let Some(p) = self.0.remove(&t)
                && let Err(e) = p.restore()
            {
                error = Some(e);
            }
        }
        error.map_or(Ok(()), Err)
    }
}
