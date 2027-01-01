//! Nommo V2 Pro and V2 use one volatile twelve-pixel row. Quick-effect
//! acknowledgements do not imply visible output. Never write the stored
//! effect or brightness as part of playback. See speakers::v2 for captures.
//!
//! Synapse's 055A manifest selects `rzDevice25NommoV2Pro` (report 7).
//! It inherits `getDeviceMode` and `setDeviceMode` from module 4001. Modules
//! 2968, 9935 and 3966 encode 00/84 and 00/04 with `[mode, parameter]`.
//! The lighting engine selects driver mode 3 and exits to normal mode 0.
//! <https://apps.razer.com/synapse/lighting-engine/manifest/DeviceManifest_1370_0.json>
//! <https://apps.razer.com/synapse/lighting-engine/static/js/2632.cca36b34.chunk.js>
//! <https://apps.razer.com/synapse/lighting-engine/static/js/main.501f0f6f.js>
use super::*;
use crate::catalog::speakers::v2::PRO;
pub(super) use crate::catalog::speakers::v2::lighting as supported;
use crate::studio::layout;

const TX: u8 = 0x1f;
const CUSTOM_PRO: [u8; 6] = [0, 0, 8, 0, 0, 0];
const CUSTOM_V2: [u8; 6] = [0, 0, 8, 0, 1, 0];
const RESUME_V2: [u8; 6] = [0; 6];

pub(in crate::catalog) fn allowed(pid: u16, b: &[u8; 90]) -> bool {
    let end = 8 + usize::from(b[5]);
    if !supported(pid) || b[1] != TX || end > 88 || b[end..88].iter().any(|&v| v != 0) {
        return false;
    }
    match (b[6], b[7], &b[8..end]) {
        (15, 0x84, [1, 0, 0]) | (15, 4, [1, 0, _]) => true,
        (0, 0x84, [0, 0]) | (0, 4, [0 | 3, 0]) => pid == PRO,
        (15, 2, data) if pid == PRO => data == CUSTOM_PRO,
        (15, 2, data) => data == CUSTOM_V2 || data == RESUME_V2,
        (15, 3, [0, 0, 0, 0, 11, rgb @ ..]) => rgb.len() == 36,
        _ => false,
    }
}

pub(super) fn label(id: u8) -> &'static str {
    match id {
        17 => "Left speaker",
        16 => "Right speaker",
        _ => "Speaker",
    }
}

fn lights(pid: u16) -> Result<&'static layout::Layout> {
    let m = layout::find(pid, 0).context("Missing Nommo lighting map")?;
    ensure!(
        supported(pid)
            && m.frames
            && m.rows == 1
            && m.cols == 12
            && m.cells.len() == 2
            && m.cells
                .iter()
                .any(|c| c.region == 16 && c.leds == [0, 1, 2, 3, 4, 5])
            && m.cells
                .iter()
                .any(|c| c.region == 17 && c.leds == [6, 7, 8, 9, 10, 11]),
        "Unexpected Nommo speaker layout"
    );
    Ok(m)
}

fn brightness(l: &mut Link) -> Result<u8> {
    let control = Control::Brightness {
        tx: TX,
        extended: true,
        zone: 0,
    };
    let Value::Brightness(n) = control.read_at(l, 1)? else {
        bail!("Unexpected Nommo brightness");
    };
    Ok(n)
}

fn mode(l: &mut Link) -> Result<u8> {
    ensure!(l.pid == PRO, "Only the Nommo V2 Pro uses device mode");
    match l.request(TX, 0, 0x84, 2, &[])?.as_slice() {
        &[m @ (0 | 3), 0] => Ok(m),
        _ => bail!("Unexpected Nommo V2 Pro device mode"),
    }
}

fn set_mode(l: &mut Link, target: u8) -> Result<()> {
    verified_set(l, TX, (0, 4), &[target, 0], |l| {
        ensure!(
            mode(l)? == target,
            "The speaker did not confirm its lighting mode"
        );
        Ok(())
    })
}

fn inspect(l: &mut Link, routes: &radio::Routes) -> Result<(Panel, u8)> {
    let pid = l.pid;
    ensure!(
        supported(pid) && !routes.contains_key(&pid) && l.io.paired_receiver().is_none(),
        "Connect a single Nommo USB speaker"
    );
    let zones = lights(pid)?
        .cells
        .iter()
        .map(|c| {
            let id = c.region;
            (id, Region::new(TX, id, 15))
        })
        .collect();
    let panel = Panel {
        pid,
        receiver: None,
        slot: None,
        zones,
        map: Some(matrix::Map {
            id: 0,
            frames: Ok(matrix::Coverage::Full),
            ports: None,
        }),
        wiring: None,
    };
    Ok((panel, brightness(l)?))
}

pub(super) fn probe(l: &mut Link, routes: &radio::Routes) -> Result<Panel> {
    let (panel, _) = inspect(l, routes)?;
    if l.pid == PRO {
        mode(l)?;
    }
    Ok(panel)
}

pub(super) fn prepare(
    link: &mut Link,
    routes: &radio::Routes,
    prior: Option<&Player>,
) -> Result<(Panel, Stream)> {
    let (fresh, level) = inspect(link, routes)?;
    ensure!(
        level > 0,
        "Raise the speaker brightness before playing lighting"
    );
    let mut stream = match prior {
        Some(old) => old.nommo.clone().context("The lighting target changed")?,
        None => Stream {
            pid: link.pid,
            level,
            active: false,
            last: None,
        },
    };
    stream.check(link, level)?;
    // Ensure even a static replacement starts with a complete fresh row.
    stream.last = None;
    Ok((fresh, stream))
}

#[derive(Clone)]
pub(super) struct Stream {
    pid: u16,
    level: u8,
    active: bool,
    last: Option<[u8; 36]>,
}
impl Stream {
    fn check(&self, l: &mut Link, level: u8) -> Result<()> {
        ensure!(
            self.pid == l.pid
                && self.level == level
                && (self.pid != PRO || mode(l)? == if self.active { 3 } else { 0 }),
            "Speaker lighting changed. Stop other lighting controllers and check the device."
        );
        Ok(())
    }
    pub(super) fn show(&mut self, l: &mut Link, rgb: &[u8; 36], full: bool) -> Result<()> {
        if full || self.last.is_none() {
            let level = brightness(l)?;
            self.check(l, level)?;
        }
        if !self.active {
            if self.pid == PRO {
                set_mode(l, 3)?;
                self.active = true;
                l.request(TX, 15, 2, 6, &CUSTOM_PRO)?;
            } else {
                l.request(TX, 15, 2, 6, &CUSTOM_V2)?;
                self.active = true;
            }
        }
        if full || self.last.as_ref() != Some(rgb) {
            l.lighting_row(TX, 0, rgb)?;
            self.last = Some(*rgb);
        }
        Ok(())
    }
    pub(super) fn stop(self, l: &mut Link) -> Result<()> {
        if !self.active {
            return Ok(());
        }
        let level = brightness(l)?;
        self.check(l, level)?;
        if self.pid == PRO {
            // Frames time out into the built-in cycle. Return only the
            // device mode we took from normal to driver and verified.
            set_mode(l, 0)?;
        } else {
            // V2 has a distinct resume-animation command and no color GET.
            l.request(TX, 15, 2, 6, &RESUME_V2)?;
        }
        Ok(())
    }
}

pub(super) fn render(
    pid: u16,
    program: &Program,
    now: Duration,
    peak: impl Into<crate::meter::Signal> + Copy,
    scale: u8,
) -> Result<[u8; 36]> {
    let map = lights(pid)?;
    let mut frame = [0; 36];
    for c in &map.cells {
        let rgb = pixel(program, now, peak, map, c)?.map(|v| adaptive::scale(v, scale));
        for &led in &c.leds {
            let offset = usize::from(led) * 3;
            frame[offset..offset + 3].copy_from_slice(&rgb);
        }
    }
    Ok(frame)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::{
        audio::nommo::{Sim, fake},
        presets,
        speakers::v2::V2,
    };
    use crate::{product::Preference, studio::quick};
    use std::{cell::RefCell, rc::Rc};

    fn static_red() -> Program {
        Program::Preset(Light {
            effect: 1,
            rgb: [255, 0, 0],
            level: 100,
            ..Default::default()
        })
    }
    fn player(l: Link, panel: &Panel, prior: Option<&Player>) -> Result<Player> {
        let target = Output::Product(l.pid);
        let g = Group {
            pid: l.pid,
            slot: 0,
            token: if prior.is_none() { 1 } else { 2 },
            targets: BTreeMap::from([(target, static_red())]),
            panels: BTreeMap::from([(l.pid, panel.clone())]),
            replacing: prior.map(|p| (target, p.token)).into_iter().collect(),
            start: Instant::now(),
        };
        Player::prepare(l, &radio::Routes::new(), panel, &g, static_red(), prior)
    }
    fn fixture(pid: u16) -> Result<(Player, Rc<RefCell<Sim>>)> {
        let (mut l, s) = fake(pid);
        let p = probe(&mut l, &radio::Routes::new())?;
        assert_eq!(p.lighting_map(), Some((0, true)));
        assert_eq!(
            p.labels().collect::<Vec<_>>(),
            [(16, "Right speaker"), (17, "Left speaker")]
        );
        let p = player(l, &p, None)?;
        assert!(s.borrow().writes().is_empty());
        Ok((p, s))
    }

    #[test]
    fn speaker_display_rules_leave_both_stored_levels_unchanged() -> Result<()> {
        for pid in [PRO, V2] {
            let unit = Unit::new(pid, b"speakers", 1);
            let (mut p, s) = Scope::Device(unit).run(|| fixture(pid))?;
            p.frame()?;
            s.borrow_mut().log.clear();
            let mut bank = Bank::default();
            bank.players.insert(Output::Product(pid), p);
            adaptive::exercise_playback(unit, &mut bank)?;
            let writes = s.borrow().writes();
            assert_eq!(writes.len(), 2);
            assert_eq!(writes[0][8..], [0; 36]);
            assert_eq!(writes[1][8..], [255, 0, 0].repeat(12));
            bank.stop(None, None, None)?;
            assert_eq!(s.borrow().brightness, 177);
        }
        Ok(())
    }

    #[test]
    fn captured_red_frame_custom_mode_keepalive_and_release() -> Result<()> {
        for pid in [PRO, V2] {
            let (mut p, s) = fixture(pid)?;
            p.frame()?;
            let mut writes = s.borrow().writes();
            if pid == PRO {
                assert_eq!(writes.remove(0), [2, 0, 4, 3, 0]);
            }
            assert_eq!(
                writes.remove(0),
                [6, 15, 2, 0, 0, 8, 0, u8::from(pid == V2), 0]
            );
            assert_eq!(writes.len(), 1);
            assert_eq!(writes[0][..8], [41, 15, 3, 0, 0, 0, 0, 11]);
            assert_eq!(writes[0][8..], [255, 0, 0].repeat(12));
            assert_eq!(s.borrow().log.last().unwrap()[88], 0x2e);
            s.borrow_mut().log.clear();
            p.frame()?;
            assert!(s.borrow().log.is_empty());
            p.verified -= Duration::from_secs(2);
            p.frame()?;
            assert_eq!(s.borrow().writes(), writes);
            s.borrow_mut().log.clear();
            p.restore()?;
            if pid == PRO {
                assert_eq!(s.borrow().writes(), [[2, 0, 4, 0, 0]]);
                assert_eq!(s.borrow().mode, 0);
            } else {
                assert_eq!(s.borrow().writes(), [[6, 15, 2, 0, 0, 0, 0, 0, 0]]);
            }
            assert_eq!(s.borrow().brightness, 177);
        }
        Ok(())
    }

    #[test]
    fn refused_pro_mode_does_not_start_or_restore_another_stream() -> Result<()> {
        let (mut p, s) = fixture(PRO)?;
        p.link = matching_refusal(p.link, [0, 4]);
        assert!(p.frame().is_err());
        p.restore()?;
        assert_eq!(s.borrow().writes(), [[2, 0, 4, 3, 0]]);
        Ok(())
    }

    #[test]
    fn only_confirmed_modes_are_owned_and_external_changes_are_left_alone() -> Result<()> {
        for pid in [0x55b, 0x55d, 0x55e, 0x55f] {
            assert!(!candidate(pid));
            assert!(!quick::handles(pid));
            let (mut l, s) = fake(pid);
            assert!(probe(&mut l, &radio::Routes::new()).is_err());
            assert!(s.borrow().log.is_empty());
        }
        let (mut l, s) = fake(PRO);
        assert!(probe(&mut l, &[(PRO, 123)].into()).is_err());
        let panel = probe(&mut l, &radio::Routes::new())?;
        for mode in [3, 2] {
            s.borrow_mut().mode = mode;
            assert!(player(Sim::link(&s, PRO), &panel, None).is_err());
        }
        assert!(s.borrow().writes().is_empty());
        let (mut p, s) = fixture(PRO)?;
        s.borrow_mut().ignore = Some([0, 4]);
        assert!(p.frame().is_err());
        p.restore()?;
        assert_eq!(s.borrow().writes(), [[2, 0, 4, 3, 0]]);
        for pid in [PRO, V2] {
            let (mut p, s) = fixture(pid)?;
            s.borrow_mut().lose_ack = Some([0, 4]);
            p.frame()?;
            s.borrow_mut().log.clear();
            if pid == PRO {
                s.borrow_mut().mode = 0;
            } else {
                s.borrow_mut().brightness = 0;
            }
            p.verified -= Duration::from_secs(2);
            assert!(p.frame().is_err());
            assert!(p.restore().is_err());
            assert!(s.borrow().writes().is_empty());
        }
        Ok(())
    }

    #[test]
    fn replacement_transfers_ownership_and_row_errors_release_once() -> Result<()> {
        for pid in [PRO, V2] {
            let (mut old, s) = fixture(pid)?;
            old.frame()?;
            s.borrow_mut().log.clear();
            let mut l = Sim::link(&s, pid);
            let panel = probe(&mut l, &radio::Routes::new())?;
            let p = player(l, &panel, Some(&old))?;
            old.nommo = None;
            old.restore()?;
            let mut bank = Bank::default();
            bank.players.insert(Output::Product(pid), p);
            assert!(bank.animated());
            s.borrow_mut().fail_row = true;
            assert!(bank.tick().is_err());
            assert!(bank.tokens().next().is_none());
            bank.tick()?;
            let writes = s.borrow().writes();
            assert_eq!(writes.len(), 2);
            assert_eq!(writes[0][..3], [41, 15, 3]);
            assert_eq!(
                writes[1][..3],
                if pid == PRO { [2, 0, 4] } else { [6, 15, 2] }
            );
        }
        Ok(())
    }

    #[test]
    fn game_frames_use_physical_channel_order_then_return_to_studio_or_release() -> Result<()> {
        let paint = crate::chroma::fixture(
            crate::chroma::Kind::Headset,
            serde_json::json!({
                "effect":"CHROMA_CUSTOM", "param":[0x332211, 0x665544, 0, 0, 0]
            }),
        );
        for pid in [PRO, V2] {
            for standalone in [true, false] {
                let (mut p, s) = fixture(pid)?;
                if standalone {
                    p.token = 0;
                } else {
                    p.frame()?;
                }
                let target = Output::Product(pid);
                let mut bank = Bank::default();
                bank.players.insert(target, p);
                bank.game(pid, &paint, true, &radio::Routes::new())?;
                bank.tick()?;
                let writes = s.borrow().writes();
                let rgb = &writes.last().unwrap()[8..];
                assert_eq!(rgb[..18], [0x44, 0x55, 0x66].repeat(6));
                assert_eq!(rgb[18..], [0x11, 0x22, 0x33].repeat(6));
                assert_eq!(writes.iter().filter(|w| w[1..3] == [15, 2]).count(), 1);
                s.borrow_mut().log.clear();
                bank.end_games(&Default::default())?;
                if !standalone {
                    assert_eq!(bank.tokens().next(), Some((target, 1)));
                    assert_eq!(s.borrow().writes()[0][8..], [255, 0, 0].repeat(12));
                    s.borrow_mut().log.clear();
                    bank.stop(None, None, Some(pid))?;
                }
                assert!(bank.players.is_empty());
                assert_eq!(s.borrow().writes().len(), 1);
                assert_eq!(s.borrow().mode, 0);
            }
        }
        Ok(())
    }

    #[test]
    fn quick_and_studio_layers_route_right_first_and_left_last() -> Result<()> {
        let prefs = BTreeMap::from([
            (
                presets::port_key(None, presets::LINK_PORTS),
                Preference::Toggle(false),
            ),
            (
                presets::port_key(Some(16), "Quick Effect"),
                Preference::Choice("Static".into()),
            ),
            (
                presets::port_key(Some(16), "Color"),
                Preference::Color([2, 100, 254]),
            ),
            (
                presets::port_key(Some(17), "Quick Effect"),
                Preference::Choice("Static".into()),
            ),
            (
                presets::port_key(Some(17), "Color"),
                Preference::Color([40, 0, 0]),
            ),
        ]);
        for pid in [PRO, V2] {
            let (mut l, _) = fake(pid);
            let panel = probe(&mut l, &radio::Routes::new())?;
            for map in [None, Some(lights(pid)?)] {
                let p = quick::make(pid, &[17, 16], map, |key| prefs.get(key))?;
                assert!(panel.supports(&p));
                let row = render(pid, &p, Duration::ZERO, 0., 50)?;
                assert_eq!(row[..18], [1, 50, 127].repeat(6));
                assert_eq!(row[18..], [20, 0, 0].repeat(6));
            }
            for effect in [2, 3] {
                let p = Program::Preset(Light {
                    effect,
                    rgb: [112, 44, 33],
                    level: 100,
                    ..Default::default()
                });
                assert!(panel.supports(&p));
                assert_ne!(
                    render(pid, &p, Duration::ZERO, 0., 100)?,
                    render(pid, &p, Duration::from_secs(1), 0., 100)?
                );
            }
        }
        Ok(())
    }
}
