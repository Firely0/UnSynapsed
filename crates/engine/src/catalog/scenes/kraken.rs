//! Volatile frames for the Kraken V4 Pro OLED hub. The headset exposes a
//! hardware effect selector, not the active RGB data. Claim only a normal
//! hub with a restorable built-in effect. Keep brightness and the Synapse
//! UI preset (C2) untouched. See modern_audio/lighting.rs for the wire format.
use super::*;
pub(super) use crate::catalog::oled::RECEIVER as HUB;

const TX: u8 = 31;
const MODE: [u8; 2] = [0, 4];
const EFFECT: [u8; 2] = [15, 2];
const CUSTOM: u8 = 8;
const DRIVER: u8 = 3;

fn read(l: &mut Link, register: [u8; 2]) -> Result<u8> {
    ensure!(l.pid == HUB, "Unexpected headset lighting target");
    let [class, op] = register;
    let [v] = l.request(TX, class, op | 128, 1, &[])?[..] else {
        bail!("Unexpected headset lighting reply");
    };
    ensure!(
        matches!(
            (register, v),
            (MODE, 0 | DRIVER) | (EFFECT, 0..=3 | CUSTOM | 12)
        ),
        "Unexpected headset lighting reply"
    );
    Ok(v)
}

fn set(l: &mut Link, register: [u8; 2], value: u8, record: impl FnOnce()) -> Result<()> {
    ensure!(l.pid == HUB, "Unexpected headset lighting target");
    let [class, op] = register;
    verified_set(l, TX, (class, op), &[value], |l| {
        record();
        ensure!(
            read(l, register)? == value,
            "Lighting changed during verification"
        );
        Ok(())
    })
}

fn ready(l: &mut Link) -> Result<()> {
    let brightness = Control::Brightness {
        tx: TX,
        extended: true,
        zone: 0,
    };
    ensure!(
        matches!(brightness.read(l)?, Value::Brightness(1..=255)),
        "Turn on color lighting before starting a Studio effect."
    );
    Ok(())
}

// One logical output. Individual LED positions cannot be edited or
// restored as independent hardware zones.
pub(super) fn panel(l: &Link, routes: &radio::Routes) -> Result<Panel> {
    ensure!(
        l.pid == HUB && !routes.contains_key(&HUB) && l.io.paired_receiver().is_none(),
        "Unexpected headset lighting target"
    );
    Ok(Panel {
        pid: HUB,
        receiver: None,
        slot: None,
        map: None,
        wiring: None,
        zones: BTreeMap::from([(0, Region::new(TX, 0, 15))]),
    })
}

pub(super) fn probe(l: &mut Link, routes: &radio::Routes) -> Result<Panel> {
    let panel = panel(l, routes)?;
    read(l, MODE)?;
    read(l, EFFECT)?;
    Ok(panel)
}

pub(super) fn prepare(
    l: &mut Link,
    routes: &radio::Routes,
    prior: Option<&Player>,
) -> Result<(Panel, Stream)> {
    let panel = panel(l, routes)?;
    ready(l)?;
    let mut stream = if let Some(previous) = prior {
        previous
            .kraken
            .clone()
            .context("The lighting target changed")?
    } else {
        let saved = read(l, EFFECT)?;
        ensure!(
            saved != CUSTOM,
            "The headset lighting cannot be restored exactly"
        );
        Stream {
            saved,
            phase: Phase::Idle,
            last: None,
        }
    };
    stream.check(l)?;
    stream.last = None;
    Ok((panel, stream))
}

#[derive(Clone, Copy, PartialEq)]
enum Phase {
    Idle,
    TakingMode,
    TakingEffect,
    Playing,
}

#[derive(Clone)]
pub(super) struct Stream {
    saved: u8,
    phase: Phase,
    last: Option<(Instant, [u8; 27])>,
}

impl Stream {
    fn check(&self, l: &mut Link) -> Result<()> {
        let (mode, effect) = if self.phase == Phase::Playing {
            (DRIVER, CUSTOM)
        } else {
            (0, self.saved)
        };
        ensure!(
            read(l, MODE)? == mode && read(l, EFFECT)? == effect,
            "Stop the other headset lighting controller first"
        );
        Ok(())
    }

    pub(super) fn attach_game(
        &self,
        l: &mut Link,
        program: &Program,
        scale: u8,
        frame: &crate::chroma::Frame,
    ) -> Result<()> {
        require_device_management(HUB)?;
        ensure!(
            frame.kind == crate::chroma::Kind::Headset
                && l.pid == HUB
                && l.io.paired_receiver().is_none(),
            "Unexpected headset lighting target"
        );
        let enabled = match program {
            Program::Preset(light) => light.brightness() > 0 && light.effect != 0,
            Program::Layers(t) => {
                t.level > 0
                    && t.layers
                        .iter()
                        .any(|layer| layer.contains(0) && layer.opacity > 0)
            }
            _ => false,
        };
        ensure!(
            self.saved != 0 && scale > 0 && enabled,
            "All lighting zones are off"
        );
        ready(l)?;
        self.check(l)
    }

    pub(super) fn show_game(
        &mut self,
        l: &mut Link,
        frame: &crate::chroma::Frame,
        scale: u8,
        full: bool,
    ) -> Result<()> {
        ensure!(self.saved != 0 && scale > 0, "All lighting zones are off");
        ensure!(
            frame.kind == crate::chroma::Kind::Headset,
            "Unexpected headset lighting target"
        );
        // Project the five logical SDK samples onto the eight visible
        // pixels in row order. The protocol exposes no per-ear addresses.
        let mut row = [0; 27];
        for (i, rgb) in row[..24].chunks_exact_mut(3).enumerate() {
            let index = (2 * i + 1) * 5 / 16;
            rgb.copy_from_slice(&frame.zone(0, index, 5).map(|v| adaptive::scale(v, scale)));
        }
        row.copy_within(0..3, 24);
        self.present(l, row, full, true)
    }

    pub(super) fn resume_studio(&mut self) {
        // Revalidate ownership before redrawing Studio even if the game
        // released its layer less than one frame after the last update.
        self.last = None;
    }

    pub(super) fn show(
        &mut self,
        l: &mut Link,
        program: &Program,
        now: Duration,
        peak: impl Into<crate::meter::Signal> + Copy,
        scale: u8,
        full: bool,
    ) -> Result<()> {
        if !full
            && self
                .last
                .is_some_and(|(at, _)| at.elapsed() < Duration::from_millis(100))
        {
            return Ok(());
        }
        let row = render(program, now, peak, scale)?;
        self.present(l, row, full, false)
    }

    fn present(&mut self, l: &mut Link, row: [u8; 27], full: bool, game: bool) -> Result<()> {
        // Cap updates at ten frames per second. A steady color needs a
        // keepalive only every five seconds (Synapse capture D).
        let due = self.last.is_none_or(|(at, previous)| {
            let elapsed = at.elapsed();
            elapsed >= Duration::from_secs(5)
                || (previous != row && (!game || elapsed >= Duration::from_millis(100)))
        });
        // Verify every changed game frame before sending an unacknowledged
        // row. A brightness read also checks the independent on/off switch.
        if full || self.last.is_none() || (game && due) {
            ready(l)?;
            self.check(l)?;
        }
        if !due {
            return Ok(());
        }
        if self.phase == Phase::Idle {
            set(l, MODE, DRIVER, || self.phase = Phase::TakingMode)?;
            ensure!(
                read(l, EFFECT)? == self.saved,
                "Headset lighting changed. Read again"
            );
            set(l, EFFECT, CUSTOM, || self.phase = Phase::TakingEffect)?;
            self.phase = Phase::Playing;
            self.check(l)?;
        }
        l.lighting_row(TX, 0, &row)?;
        self.last = Some((Instant::now(), row));
        Ok(())
    }

    pub(super) fn stop(self, l: &mut Link) -> Result<()> {
        if self.phase == Phase::Idle {
            return Ok(());
        }
        // A submitted SET can succeed even if its readback was lost.
        // Only undo the exact intermediate state this player could own.
        let mode = read(l, MODE)?;
        let effect = read(l, EFFECT)?;
        match (self.phase, mode, effect) {
            (Phase::TakingMode, 0, id) if id == self.saved => return Ok(()),
            (Phase::TakingMode | Phase::TakingEffect, DRIVER, id) if id == self.saved => {}
            (Phase::TakingEffect | Phase::Playing, DRIVER, CUSTOM) => {
                set(l, EFFECT, self.saved, || {})?
            }
            _ => bail!("Headset or lighting changed. The current effect was left alone."),
        }
        ensure!(
            read(l, MODE)? == DRIVER && read(l, EFFECT)? == self.saved,
            "Headset or lighting changed. The current effect was left alone."
        );
        set(l, MODE, 0, || {})
    }
}

fn render(
    program: &Program,
    now: Duration,
    peak: impl Into<crate::meter::Signal> + Copy,
    scale: u8,
) -> Result<[u8; 27]> {
    let mut row = [0; 27];
    for (index, pixel) in row[..24].chunks_exact_mut(3).enumerate() {
        let (color, level) = match program {
            Program::Preset(light) => (preset_rgb(*light, now)?, light.brightness()),
            Program::Layers(t) => (
                t.sample(
                    (now.as_millis() % u128::from(t.length)) as u32,
                    0,
                    index,
                    None,
                    peak.into().zone(index, 8),
                )?,
                t.level,
            ),
            _ => bail!("Use a supported pixel effect"),
        };
        pixel.copy_from_slice(&color.map(|v| adaptive::scale(adaptive::scale(v, level), scale)));
    }
    // The hub uses eight visible pixels and repeats the first in slot 9.
    // RGBLizard/razer-kraken-v4-pro-linux, reference/lighting.py.
    row.copy_within(0..3, 24);
    Ok(row)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{catalog::presets, link::Transport, product::Preference, studio::quick};
    use std::{cell::RefCell, rc::Rc};
    mod games;

    #[derive(Default)]
    struct Hub {
        effect: u8,
        mode: u8,
        level: u8,
        writes: Vec<Vec<u8>>,
        failed: Option<[u8; 2]>,
        ignore: Option<[u8; 2]>,
        lose: Option<[u8; 2]>,
    }
    struct Mock {
        hub: Rc<RefCell<Hub>>,
        reply: Option<[u8; 90]>,
    }
    impl Transport for Mock {
        fn send(&mut self, p: &[u8; 90]) -> Result<()> {
            let mut h = self.hub.borrow_mut();
            assert!(self.reply.is_none());
            assert_eq!(p[..5], [0, TX, 0, 0, 0]);
            let command = [p[6], p[7]];
            if h.failed == Some(command) {
                bail!("Disconnected")
            }
            let mut reply = *p;
            reply[0] = 2;
            if p[7] < 128 {
                h.writes.push(p[5..8 + usize::from(p[5])].to_vec());
                if h.ignore != Some(command) {
                    match p[5..9] {
                        [1, 0, 4, v @ (0 | 3)] => h.mode = v,
                        [1, 15, 2, v] if h.mode == DRIVER => h.effect = v,
                        [32, 15, 3, 0] if h.mode == DRIVER && h.effect == CUSTOM => return Ok(()),
                        _ => panic!("unexpected write {:?}", &p[5..11]),
                    }
                }
                if h.lose == Some(command) {
                    bail!("Missing acknowledgement")
                }
            } else {
                match p[5..11] {
                    [1, 0, 0x84, 0, 0, 0] => reply[8] = h.mode,
                    [1, 15, 0x82, 0, 0, 0] => reply[8] = h.effect,
                    [3, 15, 0x84, 1, 0, 0] => reply[10] = h.level,
                    _ => panic!("unexpected read {:?}", &p[5..11]),
                }
            }
            reply[88] = reply[2..88].iter().fold(0, |a, b| a ^ b);
            self.reply = Some(reply);
            Ok(())
        }
        fn recv(&mut self) -> Result<[u8; 90]> {
            self.reply.take().context("No response pending")
        }
    }

    fn hub() -> Rc<RefCell<Hub>> {
        Rc::new(RefCell::new(Hub {
            effect: 3,
            level: 140,
            ..Default::default()
        }))
    }
    fn link(hub: &Rc<RefCell<Hub>>) -> Link {
        Link {
            pid: HUB,
            io: Box::new(Mock {
                hub: hub.clone(),
                reply: None,
            }),
        }
    }
    fn player(hub: &Rc<RefCell<Hub>>, prior: Option<&Player>) -> Result<Player> {
        let mut link = link(hub);
        let routes = radio::Routes::new();
        let panel = probe(&mut link, &routes)?;
        let target = Output::Product(PRODUCTS[&HUB].model);
        let prefs = BTreeMap::from([
            (
                presets::port_key(None, "Quick Effect"),
                Preference::Choice("Static".into()),
            ),
            (
                presets::port_key(None, "Color"),
                Preference::Color([255, 0, 0]),
            ),
        ]);
        let program = quick::make(HUB, &[0], None, |key| prefs.get(key))?;
        let program = program.for_output(target).into_owned();
        assert!(panel.supports(&program));
        let g = Group {
            pid: HUB,
            slot: 0,
            token: if prior.is_none() { 1 } else { 2 },
            targets: BTreeMap::from([(target, program.clone())]),
            panels: BTreeMap::from([(PRODUCTS[&HUB].model, panel.clone())]),
            replacing: prior.map(|p| (target, p.token)).into_iter().collect(),
            start: Instant::now(),
        };
        Player::prepare(link, &routes, &panel, &g, program, prior)
    }

    #[test]
    fn kraken_quick_effects_target_the_headset_model_and_repeat_the_first_pixel() -> Result<()> {
        let h = hub();
        let panel = probe(&mut link(&h), &radio::Routes::new())?;
        assert_eq!(panel.labels().collect::<Vec<_>>(), [(0, "Headset")]);
        let target = Output::Product(PRODUCTS[&HUB].model);
        let mut wheels = Vec::new();
        for effect in &presets::quick_field(HUB).unwrap().options {
            for direction in 1..=2 {
                let prefs = BTreeMap::from([
                    (
                        presets::port_key(None, "Quick Effect"),
                        Preference::Choice(effect.clone()),
                    ),
                    (
                        presets::port_key(None, "Color"),
                        Preference::Color([32, 64, 128]),
                    ),
                    (
                        presets::port_key(None, "Wheel Direction"),
                        Preference::Number(direction),
                    ),
                    (
                        presets::port_key(None, presets::LINK_PORTS),
                        Preference::Toggle(false),
                    ),
                ]);
                let program = quick::make(HUB, &[0], None, |key| prefs.get(key))?;
                let program = program.for_output(target);
                assert_eq!(
                    panel.supports(&program),
                    !program.audio() || meter::AVAILABLE
                );
                let rgb = render(&program, Duration::from_millis(500), 0.8, 100)?;
                assert_eq!(rgb[..3], rgb[24..]);
                if effect == "Wheel" {
                    assert_ne!(rgb[..3], rgb[3..6]);
                    wheels.push(rgb);
                }
            }
        }
        assert_eq!(wheels.len(), 2);
        assert_ne!(wheels[0], wheels[1]);
        assert!(h.borrow().writes.is_empty());
        Ok(())
    }

    #[test]
    fn hub_desktop_rules_scale_the_studio_row_and_leave_the_headset_level_alone() -> Result<()> {
        let unit = Unit::new(HUB, b"hub", 1);
        let h = hub();
        let mut p = Scope::Device(unit).run(|| player(&h, None))?;
        p.frame()?;
        h.borrow_mut().writes.clear();
        let mut bank = Bank::default();
        bank.players
            .insert(Output::Product(PRODUCTS[&HUB].model), p);
        adaptive::exercise_playback(unit, &mut bank)?;
        let writes = std::mem::take(&mut h.borrow_mut().writes);
        assert_eq!(writes.len(), 2);
        assert_eq!(writes[0][8..], [0; 27]);
        assert_eq!(writes[1][8..], [255, 0, 0].repeat(9));
        bank.stop(None, None, None)?;
        assert_eq!(h.borrow().level, 140);
        Ok(())
    }

    #[test]
    fn refused_hub_setup_cannot_claim_a_matching_mode_or_selector() -> Result<()> {
        for (command, writes) in [(MODE, 1), (EFFECT, 2)] {
            let h = hub();
            let mut p = player(&h, None)?;
            p.link = matching_refusal(p.link, command);
            assert!(p.frame().is_err());
            let _ = p.restore();
            assert_eq!(h.borrow().writes.len(), writes);
        }
        Ok(())
    }

    #[test]
    fn kraken_streams_red_and_restores_the_prior_selector_once() -> Result<()> {
        let h = hub();
        h.borrow_mut().lose = Some(MODE);
        let mut active = player(&h, None)?;
        assert!(h.borrow().writes.is_empty());
        active.frame()?;
        active.frame()?;
        let writes = std::mem::take(&mut h.borrow_mut().writes);
        assert_eq!(writes.len(), 3);
        assert_eq!(writes[0], [1, 0, 4, DRIVER]);
        assert_eq!(writes[1], [1, 15, 2, CUSTOM]);
        assert_eq!(writes[2][..8], [32, 15, 3, 0, 0, 0, 0, 8]);
        assert_eq!(writes[2][8..], [255, 0, 0].repeat(9));
        active.verified -= Duration::from_secs(2);
        active.frame()?;
        assert!(h.borrow().writes.is_empty());
        active.kraken.as_mut().unwrap().last.as_mut().unwrap().0 -= Duration::from_secs(5);
        active.frame()?;
        assert_eq!(
            std::mem::take(&mut h.borrow_mut().writes),
            [writes[2].clone()]
        );
        let mut next = player(&h, Some(&active))?;
        active.kraken = None;
        active.restore()?;
        next.frame()?;
        next.restore()?;
        assert_eq!(
            h.borrow().writes,
            [writes[2].clone(), vec![1, 15, 2, 3], vec![1, 0, 4, 0]]
        );
        assert_eq!(h.borrow().level, 140);
        Ok(())
    }

    #[test]
    fn kraken_declines_unconfirmed_routes_and_external_owners_without_writes() -> Result<()> {
        let h = hub();
        assert!(candidate(HUB) && quick::handles(HUB));
        assert!(game_candidate(HUB));
        for id in [0x567, 0x572, 0x56c] {
            assert!(!quick::handles(id));
            let mut l = link(&h);
            l.pid = id;
            assert!(probe(&mut l, &radio::Routes::new()).is_err());
        }
        assert!(probe(&mut link(&h), &[(HUB, 0x123)].into()).is_err());
        for (mode, effect, level) in [(3, 3, 80), (4, 3, 80), (0, 8, 80), (0, 9, 80), (0, 3, 0)] {
            let mut s = h.borrow_mut();
            (s.mode, s.effect, s.level) = (mode, effect, level);
            drop(s);
            assert!(player(&h, None).is_err());
        }
        assert!(h.borrow().writes.is_empty());
        for command in [[0, 0x84], [15, 0x82], [15, 0x84]] {
            let h = hub();
            let mut p = player(&h, None)?;
            h.borrow_mut().failed = Some(command);
            assert!(p.frame().is_err());
            p.restore()?;
            assert!(h.borrow().writes.is_empty());
        }
        let h = hub();
        let mut p = player(&h, None)?;
        p.frame()?;
        h.borrow_mut().writes.clear();
        h.borrow_mut().effect = 12;
        p.verified -= Duration::from_secs(2);
        assert!(p.frame().is_err());
        assert!(p.restore().is_err());
        assert!(h.borrow().writes.is_empty());
        Ok(())
    }

    #[test]
    fn kraken_only_releases_the_part_of_setup_it_took() -> Result<()> {
        for ignored in [MODE, EFFECT, [15, 3]] {
            let h = hub();
            let mut p = player(&h, None)?;
            if ignored == [15, 3] {
                h.borrow_mut().failed = Some(ignored);
            } else {
                h.borrow_mut().ignore = Some(ignored);
            }
            assert!(p.frame().is_err());
            h.borrow_mut().writes.clear();
            p.restore()?;
            let expected = match ignored {
                MODE => vec![],
                EFFECT => vec![vec![1, 0, 4, 0]],
                _ => vec![vec![1, 15, 2, 3], vec![1, 0, 4, 0]],
            };
            assert_eq!(h.borrow().writes, expected);
        }
        Ok(())
    }
}
