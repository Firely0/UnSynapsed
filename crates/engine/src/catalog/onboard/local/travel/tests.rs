use super::*;
use crate::{
    bindings::keymaps::Action,
    catalog::PRODUCTS,
    game_keys::pad::{Control as Button, Destination},
    product::keymaps::{self, Member},
};
use std::cell::RefCell;

const UP: Destination = Destination::Controller(Button::Lu);

#[derive(Default)]
struct Output {
    keys: RefCell<Vec<(u8, bool)>>,
    axes: RefCell<Axes>,
}
impl player::Sink for &Output {
    fn send(&mut self, key: player::Key, down: bool) -> Result<()> {
        let player::Key::Keyboard(k) = key else {
            panic!("Unexpected key")
        };
        self.keys.borrow_mut().push((k, down));
        Ok(())
    }
    fn pressure(&mut self, values: &Axes) -> Result<()> {
        self.axes.borrow_mut().clone_from(values);
        Ok(())
    }
}

fn setup(nav: Action) -> Result<Library> {
    let mut lib = Library::default();
    let set = lib.products.entry(PID).or_default();
    for (id, name) in [(1, "Default"), (3, "Controller")] {
        set.entries.entry(name.into()).or_default()[0].insert(
            "KEY_LEFT_ALT".to_owned(),
            Assignment {
                binding: nav.binding(),
                name: None,
            },
        );
        keymaps::attach(
            set,
            name,
            Some(Member {
                id,
                bank: "Maps".into(),
            }),
        )?;
    }
    let mut map = Mappings::default();
    map.0.insert(
        "KEY_W".into(),
        depth::Action::Pad(pad::Mapping::new(PID, UP)),
    );
    map.save(set.preferences.entry("Controller".into()).or_default());
    Ok(lib)
}

fn rows(lib: &Library) -> Vec<Rule> {
    let (rules, errors, _) = playback_rules(&PRODUCTS[&PID], lib, false);
    assert!(errors.is_empty(), "{errors:?}");
    rules
}

fn controls(count: usize) -> (Control, Vec<Gate>) {
    let ctl = Control::default();
    let active = (1u32 << count) - 1;
    ctl.armed.store(active, Ordering::Release);
    ctl.replace.store(active, Ordering::Release);
    ctl.isolated.store(true, Ordering::Release);
    (ctl, (0..count).map(|_| Gate::default()).collect())
}

#[test]
fn changing_banks_releases_both_stages_before_the_next_action() -> Result<()> {
    use depth::stages::{Output as StageOutput, Pair};
    let mut lib = setup(Action::Hold(3))?;
    let set = lib.products.get_mut(&PID).unwrap();
    let mut pair = Pair::new(PID, 27);
    let button = Destination::Controller(Button::A);
    pair.stages[0].output = StageOutput::Keyboard { key: 27, mods: 1 };
    pair.stages[1].output = StageOutput::Button(button);
    let mut map = Mappings::default();
    map.0.insert("KEY_W".into(), depth::Action::Stages(pair));
    map.save(set.preferences.entry("Default".into()).or_default());
    let rules = rows(&lib);
    let (ctl, mut gates) = controls(rules.len());
    assert!(outputs(&rules, 3).any(|d| d == button));
    let out = Output::default();
    let mut player = Player::new(&out, rules.len());
    let mut live = Live::default();
    let mut w = [0; 20];
    w[7] = u16::MAX;
    live.frame(&rules, &mut gates, &ctl, Some(&mut player), [0; 20])?;
    live.frame(&rules, &mut gates, &ctl, Some(&mut player), w)?;
    assert_eq!(*out.keys.borrow(), [(224, true), (27, true)]);
    assert_eq!(out.axes.borrow().get(&button), Some(&255));
    dispatch(
        &rules,
        &mut gates,
        &ctl,
        Some(&mut player),
        Signal::Keypad,
        Sample::Button(20, true),
    )?;
    live.frame(&rules, &mut gates, &ctl, Some(&mut player), w)?;
    assert!(out.axes.borrow().is_empty());
    assert_eq!(
        *out.keys.borrow(),
        [(224, true), (27, true), (27, false), (224, false)]
    );
    live.frame(&rules, &mut gates, &ctl, Some(&mut player), [0; 20])?;
    live.frame(&rules, &mut gates, &ctl, Some(&mut player), w)?;
    assert_eq!(out.axes.borrow().get(&UP), Some(&255));
    drop(player);
    assert!(out.axes.borrow().is_empty());
    Ok(())
}

#[test]
fn controller_entry_clutch_cycle_and_unplug_use_one_reviewed_bank() -> Result<()> {
    for nav in [Action::Hold(3), Action::CycleDown] {
        let lib = setup(nav)?;
        let rules = rows(&lib);
        assert_eq!(rules.len(), 2);
        let i = rules.iter().position(|r| r.uses_travel()).unwrap();
        assert_eq!(rules[i].trigger, Trigger::Keypad(7));
        assert_eq!(required(&rules), 1 << i);
        let (extras, selection) = split(&rules, 3)?;
        assert_eq!(extras, 3 ^ (1 << i));
        assert!(selection.unwrap().selected(8));
        assert!(split(&rules, extras).is_err());
        let p = &PRODUCTS[&PID];
        let (auto, errors, _) = selected_rules(p, &lib, false, Some(&Automatic::default()));
        assert!(auto.is_empty());
        assert!(
            errors.iter().any(|s| s.contains("Test all maps")),
            "{errors:?}"
        );
        let (ctl, mut gates) = controls(rules.len());
        let out = Output::default();
        let mut player = Player::new(&out, rules.len());
        let mut live = Live::default();
        let mut w = [0u16; 20];
        w[7] = u16::MAX;
        let mut frame = |p: &mut Player<_>, gates: &mut [Gate], values| {
            live.frame(&rules, gates, &ctl, Some(p), values)
        };
        let alt = |p: &mut Player<_>, gates: &mut [Gate], down| {
            dispatch(
                &rules,
                gates,
                &ctl,
                Some(p),
                Signal::Keypad,
                Sample::Button(20, down),
            )
        };
        frame(&mut player, &mut gates, [0; 20])?;
        frame(&mut player, &mut gates, w)?;
        assert_eq!(*out.keys.borrow(), [(26, true)]);
        alt(&mut player, &mut gates, true)?;
        assert_eq!(player.active_map(), 3);
        frame(&mut player, &mut gates, w)?;
        assert!(out.axes.borrow().is_empty());
        frame(&mut player, &mut gates, [0; 20])?;
        assert_eq!(*out.keys.borrow(), [(26, true), (26, false)]);
        frame(&mut player, &mut gates, w)?;
        assert_eq!(out.axes.borrow().get(&UP), Some(&255));
        alt(&mut player, &mut gates, false)?;
        if nav == Action::CycleDown {
            alt(&mut player, &mut gates, true)?;
            alt(&mut player, &mut gates, false)?;
        }
        assert_eq!(player.active_map(), 1);
        frame(&mut player, &mut gates, w)?;
        assert!(out.axes.borrow().is_empty());
        assert_eq!(out.keys.borrow().len(), 2);
        frame(&mut player, &mut gates, [0; 20])?;
        alt(&mut player, &mut gates, true)?;
        frame(&mut player, &mut gates, w)?;
        assert_eq!(out.axes.borrow().get(&UP), Some(&255));
        drop(player);
        assert!(out.axes.borrow().is_empty());
    }
    Ok(())
}

#[test]
fn pressure_map_conflicts_stop_before_capture_and_main_key_only_needs_no_extra_filter() -> Result<()>
{
    let mut lib = setup(Action::CycleUp)?;
    let p = &PRODUCTS[&PID];
    let set = lib.products.get_mut(&PID).unwrap();
    for layers in set.entries.values_mut() {
        let step = layers[0].remove("KEY_LEFT_ALT").unwrap();
        layers[0].insert("KEY_Q".into(), step);
    }
    let rules = rows(&lib);
    assert_eq!(split(&rules, 3)?.0, 0);
    let prefs = lib
        .products
        .get_mut(&PID)
        .unwrap()
        .preferences
        .get_mut("Controller")
        .unwrap();
    let mut settings = response::Settings::default();
    settings.0.insert(
        "KEY_W".into(),
        Key {
            point: Some(23),
            ..Default::default()
        },
    );
    settings.save(p, prefs)?;
    let (rejected, errors, _) = playback_rules(p, &lib, false);
    assert!(rejected.is_empty() && !errors.is_empty());
    assert!(depth::keypad_positions(&[6; 20]).is_err());
    assert!(depth::keypad_positions(&[5; 22])?.is_none());
    assert_eq!(depth::keypad_positions(&[6; 22])?.unwrap(), [6 * 257; 20]);
    Ok(())
}

#[test]
fn rapid_trigger_and_axis_have_independent_lifetimes_across_a_bank() -> Result<()> {
    let mut lib = setup(Action::CycleDown)?;
    let set = lib.products.get_mut(&PID).unwrap();
    let mut settings = response::Settings::default();
    settings.0.insert(
        "KEY_W".into(),
        Key {
            point: Some(24),
            rapid: Some(crate::catalog::onboard::actuation::Rapid {
                enabled: true,
                down: 1,
                up: 2,
            }),
            ..Default::default()
        },
    );
    settings.save(
        &PRODUCTS[&PID],
        set.preferences.entry("Default".into()).or_default(),
    )?;
    let rules = rows(&lib);
    let (ctl, mut gates) = controls(rules.len());
    let out = Output::default();
    let mut p = Player::new(&out, rules.len());
    let mut live = Live::default();
    let mut w = [0; 20];
    for depth in [0, 1000, 50000, 30000, 50000, 0] {
        w[7] = depth;
        live.frame(&rules, &mut gates, &ctl, Some(&mut p), w)?;
    }
    assert_eq!(
        *out.keys.borrow(),
        [(26, true), (26, false), (26, true), (26, false)]
    );
    dispatch(
        &rules,
        &mut gates,
        &ctl,
        Some(&mut p),
        Signal::Keypad,
        Sample::Button(20, true),
    )?;
    w[7] = u16::MAX;
    live.frame(&rules, &mut gates, &ctl, Some(&mut p), w)?;
    assert_eq!(out.axes.borrow().get(&UP), Some(&255));
    assert!(
        live.expire(
            rules.len(),
            &mut p,
            Instant::now() + Duration::from_secs(31)
        )
        .is_err()
    );
    p.release_all()?;
    assert!(out.axes.borrow().is_empty());
    Ok(())
}
