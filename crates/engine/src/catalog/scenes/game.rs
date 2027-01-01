//! A temporary game layer on the very same validated Studio player. Retain
//! its original restore point, and never run the input, audio or screen
//! samplers just to render a game frame. Token zero is internal and cannot
//! collide with a user scene or appear in Studio's token list.
use super::*;
use crate::chroma::Paint;
use std::collections::BTreeSet;

pub(super) struct Layer {
    paint: Paint,
    pub(super) stream: Option<matrix::Stream>,
    pub(super) classic: Option<classic::Playback>,
}
impl Layer {
    fn plain(paint: &Paint) -> Self {
        Self {
            paint: paint.clone(),
            stream: None,
            classic: None,
        }
    }
}

impl Zone {
    fn lit(&self) -> bool {
        !matches!(self.last.level, Value::Brightness(0))
            && !matches!(self.last.color, Value::Effect(0, _))
    }
}

impl Player {
    pub(super) fn attach_game(&mut self, panel: &Panel, paint: &Paint) -> Result<()> {
        self.check_arrival()?;
        if let Some(stream) = self.media_stream() {
            ensure!(
                panel.pid == self.link.pid && stream.matches_frame_panel(panel),
                "Lighting layout changed"
            );
        }
        if frame_effects_only(self.link.pid) {
            ensure!(
                self.scale > 0
                    && (self.token == 0
                        || matches!(&self.program, Program::Layers(t) if t.level > 0)),
                "All lighting zones are off"
            );
        }
        if let Some(hub) = &self.kraken {
            hub.attach_game(&mut self.link, &self.program, self.scale, &paint.frame)?;
            self.ambient.interrupt();
            self.game = Some(Layer::plain(paint));
            return Ok(());
        }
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
            stream,
            ..Layer::plain(paint)
        });
        Ok(())
    }
    pub(super) fn game_frame(&mut self, full: bool) -> Result<()> {
        let level = (frame_effects_only(self.link.pid) || self.unowned_frame_levels()).then_some(
            matrix::Levels {
                override_level: None,
                scale: self.scale,
            },
        );
        let game = self.game.as_mut().context("No active game frame")?;
        // The UI can revoke a button grant between a game tick and this
        // transfer. Wait for normal game release and its restore checks.
        if !game.paint.can_paint(self.link.pid, self.arrival) {
            return Ok(());
        }
        let frame = &game.paint.frame;
        if let Some(rgb) = &mut game.classic {
            return rgb.show(&mut self.link, frame, Instant::now());
        }
        if let Some(mouse) = &mut self.elite {
            return mouse.show(&mut self.link, frame, Instant::now());
        }
        if let Some(hub) = &mut self.kraken {
            return hub.show_game(&mut self.link, frame, self.scale, full);
        }
        if let Some(s) = &mut self.nommo {
            let mut rgb = [0; 36];
            for (n, led) in rgb.chunks_exact_mut(3).enumerate() {
                led.copy_from_slice(&frame.zone(16 + (n / 6) as u8, 1 - n / 6, 2));
            }
            return s.show(&mut self.link, &rgb, full);
        }
        if let Some(stream) = self.stream.as_mut().or(game.stream.as_mut()) {
            let data = stream.game_image(frame)?;
            return stream
                .update(
                    &mut self.link,
                    &self.key,
                    &mut self.zones,
                    data,
                    level,
                    full,
                )
                .map(|_| ());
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
    // These direct-only routes have no general Chroma command endpoint or
    // profile selector. Never let a partial probe reach the matrix player.
    pub(in crate::catalog) fn begin_discrete(
        &mut self,
        pid: u16,
        mut link: Link,
        paint: &Paint,
    ) -> Result<()> {
        let target = Output::Product(pid);
        ensure!(
            link.pid == pid
                && link.io.paired_receiver().is_none()
                && paint.owner != 0
                && paint.can_paint(pid, super::super::units::selected())
                && PRODUCTS
                    .get(&pid)
                    .is_some_and(|p| paint.frame.kind == crate::chroma::Kind::for_product(p))
                && !self.players.contains_key(&target),
            "Lighting connection changed"
        );
        let (elite, classic) = if pid == elite_lighting::PID {
            (
                Some(Box::new(elite_lighting::Playback::open(&mut link)?)),
                None,
            )
        } else {
            (None, Some(classic::Playback::open(&mut link)?))
        };
        let (program, group) = initial(pid);
        self.players.insert(
            target,
            Player {
                link,
                arrival: super::super::units::selected(),
                key: Profile(None),
                zones: BTreeMap::new(),
                token: 0,
                program,
                start: group.start,
                verified: Instant::now(),
                scale: 100,
                meter: None,
                ambient: Default::default(),
                stream: None,
                shared_argb_ports: None,
                nommo: None,
                kraken: None,
                elite,
                game: Some(Layer {
                    classic,
                    ..Layer::plain(paint)
                }),
            },
        );
        Ok(())
    }

    pub fn game_owner(&self, out: Output) -> Option<u64> {
        if out == cooler::TARGET {
            return Some(self.cooler.as_ref()?.game.as_ref()?.owner);
        }
        Some(self.players.get(&out)?.game.as_ref()?.paint.owner)
    }

    pub fn game(
        &mut self,
        pid: u16,
        paint: &Paint,
        begin: bool,
        routes: &radio::Routes,
    ) -> Result<()> {
        require_device_management(pid)?;
        let product = PRODUCTS.get(&pid).context("Lighting connection changed")?;
        let arrival = super::super::units::selected();
        let receiver = routes.get(&pid).copied();
        ensure!(
            paint.owner != 0
                && paint.can_paint(pid, arrival)
                && paint.frame.kind == crate::chroma::Kind::for_product(product)
                && arrival.is_none_or(|u| !u.bluetooth && u.pid == receiver.unwrap_or(pid))
                && same_arrival(pid, arrival),
            "Lighting connection changed"
        );
        if pid == kraken::HUB {
            ensure!(receiver.is_none(), "Unexpected headset lighting target");
        }
        if pid == elite_lighting::PID || classic::candidate(pid) || frame_effects_only(pid) {
            ensure!(
                arrival.is_some() && receiver.is_none(),
                "Lighting connection changed"
            );
        }
        let key = Output::Product(product.model);
        if key == cooler::TARGET {
            if let Some(c) = self.cooler.as_mut() {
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
                self.cooler = Some(Box::new(c));
            }
            return Ok(());
        }
        if let Some(p) = self.players.get_mut(&key) {
            ensure!(
                p.link.pid == pid
                    && p.arrival == arrival
                    && p.link.io.paired_receiver().map(|r| r.0) == receiver,
                "Lighting connection changed"
            );
            if let Some(layer) = p.game.as_mut() {
                layer.paint = paint.clone();
            } else if begin {
                if let Some(mouse) = &p.elite {
                    ensure!(
                        p.scale > 0 && matches!(&p.program, Program::Layers(t) if t.level > 0),
                        "All lighting zones are off"
                    );
                    mouse.can_cover(&mut p.link)?;
                    p.ambient.interrupt();
                    p.game = Some(Layer::plain(paint));
                } else if p.kraken.is_some() {
                    let panel = kraken::panel(&p.link, routes)?;
                    p.attach_game(&panel, paint)?;
                } else if p.nommo.is_some() {
                    p.game = Some(Layer::plain(paint));
                } else {
                    let zones = p.zones.iter().map(|(id, z)| (*id, z.region)).collect();
                    let panel = Panel {
                        pid,
                        receiver,
                        slot: p.key.slot().cloned(),
                        map: matrix::probe(&mut p.link, &zones),
                        zones,
                        wiring: None,
                    };
                    p.attach_game(&panel, paint)?;
                }
            }
        } else if begin {
            if pid == elite_lighting::PID || classic::candidate(pid) {
                return self.begin_discrete(pid, radio::controls(pid, routes)?, paint);
            }
            let (program, group) = initial(pid);
            let panel = Panel::probe(pid, routes)?;
            let mut p = Player::prepare(open(pid, routes)?, routes, &panel, &group, program, None)?;
            p.attach_game(&panel, paint)?;
            self.players.insert(key, p);
        }
        Ok(())
    }

    pub fn end_games(&mut self, keep: &BTreeSet<Output>) -> Result<()> {
        self.finish_games(keep, |_| {})
    }

    /// Retire a connection's game capability if its snapshot could no
    /// longer be restored. Other units can continue using their own proof.
    pub fn finish_games(
        &mut self,
        keep: &BTreeSet<Output>,
        mut failed_restore: impl FnMut(u16),
    ) -> Result<()> {
        let mut error = None;
        if !keep.contains(&cooler::TARGET)
            && let Some(c) = self.cooler.as_mut()
            && c.game.take().is_some()
        {
            if c.token == 0 {
                error = c.stop().err();
                self.cooler = None;
            } else if let Err(e) = c.frame() {
                error = Some(c.stop().err().unwrap_or(e));
                self.cooler = None;
            }
        }
        let mut remove = Vec::new();
        for (&target, p) in &mut self.players {
            if keep.contains(&target) || p.game.is_none() {
                continue;
            }
            if p.token == 0 {
                // Game-only cleanup needs the stream to verify ownership.
                remove.push(target);
                continue;
            }
            // Verify the game's map before dropping it. The underlying
            // scene can have a native effect and no map of its own.
            if p.media_stream().is_some()
                && let Err(e) = with_device_target(p.link.pid, || {
                    require_management()?;
                    p.check_arrival()?;
                    p.key.check(&mut p.link, true)?;
                    p.verify_frame_map()
                })
            {
                error = Some(e);
                remove.push(target);
                continue;
            }
            p.game = None;
            if let Some(hub) = &mut p.kraken {
                hub.resume_studio();
            }
            if let Some(mouse) = &mut p.elite {
                mouse.resume_studio();
            }
            if let Err(e) = p.frame() {
                error = Some(e);
                remove.push(target);
            }
        }
        for t in remove {
            if let Some(p) = self.players.remove(&t) {
                let pid = p.link.pid;
                if let Err(e) = p.restore() {
                    failed_restore(pid);
                    error = Some(e);
                }
            }
        }
        error.map_or(Ok(()), Err)
    }
}
