//! Only synthetic downsampled colors and simulated live reports.
use super::*;
use crate::{
    catalog::scenes::{AmbientOptions, ambient_layers},
    link::Transport,
    studio::{
        Output,
        ambient::{Grid, Rate, TILES, WIDTH},
        quick::Area,
    },
};
use std::{cell::RefCell, rc::Rc};

const AREA: Area = Area([0, 0, 100, 100]);
const TOKEN: u64 = 43;
const IDS: [u8; 4] = [1, 4, 5, DOCK_ZONE];

fn request(link: &mut Link) -> Result<Request> {
    let targets = ambient_layers(
        &Default::default(),
        AREA,
        &AmbientOptions {
            dedicated: [(Output::Mouse, [-500, 0]), (Output::Dock, [500, 0])].into(),
            extents: [(Output::Mouse, [1000, 1000]), (Output::Dock, [1000, 1000])].into(),
            ..Default::default()
        },
    )?;
    Ok(Request {
        pid: link.pid,
        slot: link.slot()?,
        token: TOKEN,
        targets: targets
            .into_iter()
            .map(|(o, p)| (o.dedicated().unwrap(), p))
            .collect(),
        replacing: Default::default(),
        start: Instant::now(),
    })
}

fn sample(rgb: [u8; 3]) -> AmbientBatch {
    AmbientBatch::synthetic(TOKEN, AREA, Grid([rgb; TILES]))
}

fn levels(l: &mut Link, selector: u8) -> [(Light, u8); 4] {
    IDS.map(|id| l.read_light_raw(id, selector).unwrap())
}

type Reports = Rc<RefCell<Vec<[u8; 90]>>>;
struct Counted(Box<dyn Transport>, Reports);
impl Transport for Counted {
    fn send(&mut self, report: &[u8; 90]) -> Result<()> {
        self.1.borrow_mut().push(*report);
        self.0.send(report)
    }
    fn recv(&mut self) -> Result<[u8; 90]> {
        self.0.recv()
    }
}

fn counted(mut link: Link) -> (Link, Reports) {
    let reports = Reports::default();
    link.io = Box::new(Counted(link.io, reports.clone()));
    (link, reports)
}

#[test]
fn a_mouse_and_dock_wait_for_their_shared_sample_until_interrupted() -> Result<()> {
    let mut l = LiveEffects::lit_mock()?;
    let mut live = LiveEffects::default();
    let req = request(&mut l)?;
    let start = Instant::now();
    live.preview_in(&mut l, req, None, &mut sample([21; 3]))?;
    assert_eq!(live.frame_interval(), Rate::default().interval());
    let next = live.frame_deadline(start).at;
    assert!(next >= start + Rate::default().interval());
    let busy = next + Duration::from_millis(1);
    assert_eq!(live.frame_deadline(busy).at, busy);
    live.interrupt_ambient(Some(TOKEN), Some(Target::Mouse));
    assert_eq!(live.frame_deadline(start).at, start);
    live.stop_preview(&mut l, Some(TOKEN))
}

#[test]
fn arranged_mouse_and_dock_preserve_dark_zones_and_exact_live_levels() -> Result<()> {
    let mut l = LiveEffects::lit_mock()?;
    for (id, raw) in [(1, 77), (4, 0), (DOCK_ZONE, 241)] {
        cmd::BRIGHTNESS.write_on(&mut l, tx(id), 3, &[0, id, raw])?;
    }
    let mut req = request(&mut l)?;
    let before = levels(&mut l, 0);
    let saved = levels(&mut l, req.slot);
    let (mut l, sent) = counted(l);
    let mut live = LiveEffects::default();
    for p in req.targets.values_mut() {
        p.set_brightness(50)?;
    }
    let grid = Grid(std::array::from_fn(|i| {
        if i % WIDTH < WIDTH / 2 {
            [200, 0, 0]
        } else {
            [0, 0, 180]
        }
    }));
    let mut batch = AmbientBatch::synthetic(TOKEN, AREA, grid);
    live.preview_in(&mut l, req.clone(), None, &mut batch)?;
    let after = levels(&mut l, 0);
    assert_eq!(after[1], before[1]);
    for i in [0, 2, 3] {
        assert_eq!(after[i].1, before[i].1);
        assert_eq!(
            after[i].0.rgb,
            if i == 3 { [0, 0, 90] } else { [100, 0, 0] }
        );
    }
    live.stop_preview(&mut l, Some(TOKEN + 1))?;
    assert_eq!(live.tokens().len(), 2);
    let mut stale = req.clone();
    stale.token += 1;
    stale.replacing.insert(Target::Dock, TOKEN);
    assert!(live.preview_in(&mut l, stale, None, &mut batch).is_err());
    assert_eq!(levels(&mut l, 0), after);
    // The hardware cache still checks one slot for the whole group and
    // performs no brightness reads or writes on an unchanged frame.
    live.checked = Some((l.pid, Instant::now()));
    let unchanged = sent.borrow().len();
    let quiet = live.tick_in(&mut l, None, &Default::default(), &mut batch)?;
    assert_eq!(quiet, Duration::from_millis(100));
    assert_eq!(sent.borrow().len() - unchanged, 1);
    let mut changed = sample([20; 3]);
    changed.advance(Duration::from_secs(1));
    live.checked = Some((l.pid, Instant::now()));
    let start = sent.borrow().len();
    let quiet = live.tick_in(&mut l, None, &Default::default(), &mut changed)?;
    assert_eq!(quiet, Duration::from_millis(80));
    assert_eq!(sent.borrow().len() - start, 1 + 4 * 3);
    live.stop_targets(&mut l, Some(TOKEN), Some(Target::Mouse))?;
    assert_eq!(live.tokens(), [(Target::Dock, TOKEN)].into());
    assert_eq!(l.read_light_raw(DOCK_ZONE, 0)?.0.rgb, [10; 3]);
    live.stop_preview(&mut l, Some(TOKEN))?;
    assert_eq!(levels(&mut l, 0), before);
    assert_eq!(levels(&mut l, req.slot), saved);
    for report in sent.borrow().iter().filter(|r| r[7] < 128) {
        assert_eq!(&report[6..9], &[0x0f, 0x02, 0]);
        assert!(matches!(report[9], 1 | 5 | DOCK_ZONE));
    }
    Ok(())
}

#[test]
fn failed_mouse_brightness_rolls_back_without_sampling_or_stopping_the_dock() -> Result<()> {
    use crate::brightness::{Scope, Turns};
    let mut l = LiveEffects::lit_mock()?;
    let req = request(&mut l)?;
    let mut live = LiveEffects::default();
    let mut prior = AmbientBatch::prior_sample(TOKEN, AREA, Grid([[63; 3]; TILES]));
    live.preview_in(&mut l, req, None, &mut prior)?;
    let before = levels(&mut l, 0);
    let mut turns = Turns::default();
    turns.push(crate::catalog::backlight::Action::Down);
    let scope = Scope {
        pid: l.pid,
        slot: Some(l.slot()?),
        turns: &turns,
        origin: Default::default(),
    };
    let e = live
        .brightness(&mut l, Target::Mouse, None, scope, &mut Default::default())
        .unwrap_err();
    assert_eq!(e.to_string(), "Could not read the selected screen region.");
    assert_eq!(levels(&mut l, 0), before);
    live.tick_in(&mut l, None, &Default::default(), &mut sample([121; 3]))?;
    let next = levels(&mut l, 0);
    assert_eq!(next[..3], before[..3]);
    assert_eq!(next[3].0.rgb, [121; 3]);
    Ok(())
}

#[test]
fn ambient_requires_explicit_start_matching_route_and_at_least_one_lit_zone() -> Result<()> {
    let mut l = LiveEffects::lit_mock()?;
    let req = request(&mut l)?;
    let (mut l, sent) = counted(l);
    let mut live = LiveEffects::default();
    assert!(live.preview(&mut l, req.clone(), None).is_err());
    l.pid = 0;
    let mut unknown = req.clone();
    unknown.pid = 0;
    assert!(
        live.preview_in(&mut l, unknown, None, &mut sample([2; 3]))
            .is_err()
    );
    l.pid = WIRED;
    let mut cable = req.clone();
    cable.pid = WIRED;
    assert!(
        live.preview_in(&mut l, cable, None, &mut sample([2; 3]))
            .is_err()
    );
    assert!(sent.borrow().is_empty());
    for mut l in [
        crate::simulation::mock(false),
        crate::simulation::dock([0; 7]),
    ] {
        assert!(
            live.preview_in(&mut l, req.clone(), None, &mut sample([2; 3]))
                .is_err()
        );
        assert!(live.tokens().is_empty());
    }
    Ok(())
}

#[test]
fn replacing_a_dark_preview_never_switches_a_zone_on() -> Result<()> {
    let mut l = LiveEffects::lit_mock()?;
    let mut next = request(&mut l)?;
    next.targets.remove(&Target::Dock);
    let mut prior = next.clone();
    prior.token -= 1;
    next.replacing.insert(Target::Mouse, prior.token);
    prior.targets.insert(
        Target::Mouse,
        Program::Preset(Light {
            disabled: true,
            ..Light::default()
        }),
    );
    let before = levels(&mut l, 0);
    let mut live = LiveEffects::default();
    live.preview(&mut l, prior, None)?;
    let dark = levels(&mut l, 0);
    assert_eq!(dark[0].1, 0);
    assert!(
        live.preview_in(&mut l, next, None, &mut sample([89; 3]))
            .is_err()
    );
    assert_eq!(levels(&mut l, 0), dark);
    live.stop_preview(&mut l, Some(TOKEN - 1))?;
    assert_eq!(levels(&mut l, 0), before);
    Ok(())
}

#[test]
fn a_foreign_color_ends_the_group_without_overwriting_the_new_owner() -> Result<()> {
    let mut l = LiveEffects::lit_mock()?;
    let req = request(&mut l)?;
    let before = levels(&mut l, 0);
    let mut live = LiveEffects::default();
    live.preview_in(&mut l, req, None, &mut sample([35; 3]))?;
    let data = effect_data(
        0,
        4,
        Light {
            effect: 1,
            rgb: [77; 3],
            ..Default::default()
        },
    );
    cmd::EFFECT.write_on(&mut l, tx(4), data.len() as u8, &data)?;
    let foreign = l.read_light_raw(4, 0)?;
    let mut batch = sample([92; 3]);
    batch.advance(Duration::from_secs(1));
    assert!(
        live.tick_in(&mut l, None, &Default::default(), &mut batch)
            .is_err()
    );
    assert!(live.tokens().is_empty());
    let mut expected = before;
    expected[1] = foreign;
    assert_eq!(levels(&mut l, 0), expected);
    Ok(())
}

#[cfg(target_os = "linux")]
mod wayland {
    use super::*;
    use crate::{screencast::Simulated, studio::ambient::Rate};

    fn pending(l: &mut Link) -> Result<(LiveEffects, Simulated)> {
        let mut live = LiveEffects::default();
        let req = request(l)?;
        let mut batch = sample([4, 5, 6]);
        // Prepare the real reversible scenes with unchanged output. Replace
        // just their sources with two users awaiting the same fake portal.
        live.preview_in(l, req.clone(), None, &mut batch)?;
        let mut first = None;
        for (&target, (_, scene)) in &mut live.previews {
            let (player, worker) = batch.pending(AREA, Rate::FIVE)?;
            assert_eq!(first.is_none(), worker.is_some());
            first = first.or(worker);
            scene.program = Some(req.targets[&target].clone());
            scene.screen = Some((TOKEN, player));
        }
        Ok((live, first.unwrap()))
    }

    #[test]
    fn only_an_actual_link_or_profile_change_interrupts_a_pending_dial_target() -> Result<()> {
        let mut l = LiveEffects::lit_mock()?;
        let slot = l.slot()?;
        let (mut live, mut worker) = pending(&mut l)?;
        let turns = crate::brightness::Turns::default();
        let mut scope = crate::brightness::Scope {
            pid: l.pid,
            slot: Some(slot + 1),
            turns: &turns,
            origin: Default::default(),
        };
        assert!(live.brightness_slot(&mut l, &mut scope).is_err());
        assert!(!worker.stopped());
        // The link is valid, but these older players no longer own its slot.
        for (_, scene) in live.previews.values_mut() {
            scene.slot = slot + 1;
        }
        scope.slot = Some(slot);
        assert_eq!(live.brightness_slot(&mut l, &mut scope)?, slot);
        assert!(worker.stopped());

        let (mut live, mut worker) = pending(&mut l)?;
        let mut lost = crate::simulation::dock([0; 7]);
        assert!(live.brightness_slot(&mut lost, &mut scope).is_err());
        assert!(worker.stopped());
        Ok(())
    }

    #[test]
    fn pending_permission_then_denial_never_writes_a_placeholder() -> Result<()> {
        let (mut l, sent) = counted(LiveEffects::lit_mock()?);
        let (mut live, mut worker) = pending(&mut l)?;
        live.tick(&mut l, None, &Default::default())?;
        worker.fail("Desktop permission denied or cancelled.");
        let err = live.tick(&mut l, None, &Default::default()).unwrap_err();
        assert!(format!("{err:#}").contains("Desktop permission denied or cancelled."));
        assert!(worker.stopped());
        assert!(live.tokens().is_empty());
        assert!(sent.borrow().iter().all(|r| r[7] >= 128));
        Ok(())
    }

    #[test]
    fn darkening_the_last_dedicated_output_stops_capture_until_fresh_start() -> Result<()> {
        use crate::brightness::{Memory, Scope, Turns};
        let mut l = LiveEffects::lit_mock()?;
        let (mut live, mut worker) = pending(&mut l)?;
        let raw = l.read_light_raw(1, 0)?.1;
        worker.frame([68; 3]);
        live.tick(&mut l, None, &Default::default())?;
        live.stop_targets(&mut l, Some(TOKEN), Some(Target::Dock))?;
        assert!(!worker.stopped());
        let mut turns = Turns::default();
        turns.push(crate::catalog::backlight::Action::Toggle);
        let scope = Scope {
            pid: l.pid,
            slot: Some(l.slot()?),
            turns: &turns,
            origin: Default::default(),
        };
        let mut memory = Memory::default();
        for (level, rgb) in [(0, [0; 3]), (100, [68; 3])] {
            assert_eq!(
                live.brightness(&mut l, Target::Mouse, None, scope, &mut memory)?,
                Some(level)
            );
            let (color, level) = l.read_light_raw(1, 0)?;
            assert_eq!(color.rgb, rgb);
            assert_eq!(level, raw);
            assert!(worker.stopped());
        }
        let mut later = sample([77; 3]);
        later.advance(Duration::from_secs(1));
        live.tick_in(&mut l, None, &Default::default(), &mut later)?;
        assert_eq!(l.read_light_raw(1, 0)?.0.rgb, [68; 3]);
        Ok(())
    }

    #[test]
    fn no_recapture_after_game_or_stop_even_if_hardware_fails() -> Result<()> {
        let mut l = LiveEffects::lit_mock()?;
        let (mut live, mut worker) = pending(&mut l)?;
        worker.frame([95; 3]);
        live.tick(&mut l, None, &Default::default())?;
        let game = crate::chroma::fixture(
            crate::chroma::Kind::Mouse,
            serde_json::json!({"effect":"CHROMA_STATIC","param":{"color":0x123456}}),
        );
        live.game(&mut l, Target::Mouse, 1, &game, true)?;
        live.tick(&mut l, None, &Default::default())?;
        live.stop_game(&mut l, Target::Mouse)?;
        assert!(!worker.stopped());
        worker.frame([33; 3]);
        let mut batch = AmbientBatch::default();
        batch.advance(Duration::from_secs(1));
        live.tick_in(&mut l, None, &Default::default(), &mut batch)?;
        assert_eq!(l.read_light_raw(1, 0)?.0.rgb, [95; 3]);
        assert_eq!(l.read_light_raw(DOCK_ZONE, 0)?.0.rgb, [33; 3]);
        live.interrupt_ambient(Some(TOKEN + 1), None);
        assert!(!worker.stopped());
        let mut lost = crate::simulation::dock([0; 7]);
        assert!(live.stop_preview(&mut lost, Some(TOKEN)).is_err());
        assert!(worker.stopped());
        assert!(live.tokens().is_empty());
        Ok(())
    }
}
