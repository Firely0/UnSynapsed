//! Exercise the compiler and the same edge router as a focused session.
//! No input hook, output worker, executable or hardware is opened.
use super::*;
use crate::{
    bindings::Binding,
    catalog::{PRODUCTS, units::Unit},
    games::{Game, LocalKeys},
};

const Q: u8 = 20;
const W: u8 = 26;
const E: u8 = 8;
const A: u8 = 4;
const S: u8 = 22;

fn pad() -> Result<Profiles> {
    let mut set = Profiles::default();
    for (id, name) in [(1, "Default"), (4, "Work"), (8, "Other")] {
        set.entries.entry(name.into()).or_default();
        keymaps::attach(
            &mut set,
            name,
            Some(keymaps::Member {
                id,
                bank: "Pad".into(),
            }),
        )?;
    }
    Ok(set)
}

fn assign(set: &mut Profiles, name: &str, key: &str, binding: Binding) {
    set.entries.get_mut(name).unwrap()[0].insert(
        key.into(),
        Assignment {
            binding,
            name: None,
        },
    );
}

fn key(value: u16) -> Binding {
    Binding {
        value,
        ..Binding::new(ActionKind::Shortcut)
    }
}

#[test]
fn desktop_keymaps_pin_releases_and_pass_unassigned_keys_through_map_changes() -> Result<()> {
    for pid in [0x111, 0x113, 0x201, 0x207, 0x208] {
        let p = &PRODUCTS[&pid];
        let mut set = pad()?;
        assign(&mut set, "Default", "KEY_Q", Action::Hold(4).binding());
        assign(&mut set, "Default", "KEY_A", key(9));
        assign(&mut set, "Work", "KEY_W", Action::Hold(8).binding());
        assign(&mut set, "Work", "KEY_S", key(10));
        assign(&mut set, "Other", "KEY_A", key(11));
        let c = Config::reviewed(p, Some(&set), &[])?;
        assert!(c.live_buttons.is_none() && c.live_dpi.is_none() && c.travel.is_none());
        assert!(c.skipped().is_empty() && c.assigned().len() == 5);
        assert!(c.assigned().iter().any(|a| a.text.starts_with("8 · ")));
        assert_eq!(
            c.assignments,
            Config::linked(p, &set, &[], Sources::default())?.assignments
        );
        let mut r = Routing::configured(&c);
        let pass = Some((Change::Pass, None));
        let switch = Some((Change::Consume, None));
        let first = Some((Change::Consume, Some(0)));
        let last = Some((Change::Consume, Some(2)));
        assert_eq!(r.route(E, true), None);
        assert_eq!(r.route(S, true), pass);
        assert_eq!(r.route(A, true), first);
        assert_eq!(r.route(Q, true), switch);
        assert_eq!(r.route(Q, true), switch);
        assert_eq!(r.maps[&pid].current(), 4);
        assert!(!r.applies(S) && r.applies(A));
        assert_eq!(r.route(S, true), pass);
        assert_eq!(r.route(S, false), pass);
        assert_eq!(r.route(W, true), switch);
        assert_eq!(r.maps[&pid].current(), 8);
        assert_eq!(r.route(Q, false), switch);
        assert_eq!(r.maps[&pid].current(), 8);
        assert_eq!(r.route(A, false), first);
        assert_eq!(r.route(A, true), last);
        assert_eq!(r.route(W, false), switch);
        assert_eq!(r.maps[&pid].current(), 1);
        assert_eq!(r.route(A, false), last);
        assert!(r.held.is_empty());
    }
    Ok(())
}

#[test]
fn shifted_native_key_overrides_a_map_hold_even_as_the_only_shifted_action() -> Result<()> {
    let pid = 0x0207;
    let p = &PRODUCTS[&pid];
    let mut set = pad()?;
    assign(&mut set, "Default", "KEY_Q", Action::Hold(4).binding());
    assign(
        &mut set,
        "Default",
        "KEY_W",
        Binding::new(ActionKind::HyperShift),
    );
    assign(&mut set, "Work", "KEY_E", key(9));
    set.entries.get_mut("Default").unwrap()[1].insert(
        "KEY_Q".into(),
        Assignment {
            binding: key(Q.into()),
            name: None,
        },
    );
    for config in [
        Config::reviewed(p, Some(&set), &[])?,
        Config::linked(p, &set, &[], Sources::default())?,
        Config::shortcut(p, &set, &[], Sources::default())?,
    ] {
        assert!(config.skipped().is_empty(), "{:?}", config.skipped());
        let mut r = Routing::configured(&config);
        let pass = Some((Change::Pass, None));
        let consume = Some((Change::Consume, None));
        assert_eq!(r.route(W, true), consume);
        assert_eq!(r.route(Q, true), pass);
        assert_eq!(r.maps[&pid].current(), 1);
        assert_eq!(r.route(W, false), consume);
        assert_eq!(r.route(Q, true), pass);
        assert_eq!(r.route(Q, false), pass);
        assert_eq!(r.maps[&pid].current(), 1);
        assert_eq!(r.route(Q, true), consume);
        assert_eq!(r.maps[&pid].current(), 4);
        assert_eq!(r.route(Q, false), consume);
        assert_eq!(r.maps[&pid].current(), 1);
        assert!(r.held.is_empty());
    }
    Ok(())
}

#[test]
fn a_step_at_either_end_of_a_held_map_keeps_nested_releases() -> Result<()> {
    for pid in [0x111, 0x113, 0x201, 0x207, 0x208] {
        let mut set = pad()?;
        for (from, source, target) in [
            ("Default", "KEY_Q", Action::Hold(4)),
            ("Work", "KEY_W", Action::Hold(8)),
            ("Other", "KEY_E", Action::Next),
            ("Work", "KEY_A", Action::Hold(1)),
            ("Default", "KEY_S", Action::Previous),
            ("Default", "KEY_E", Action::Select(1)),
        ] {
            assign(&mut set, from, source, target.binding());
        }
        let cfg = Config::reviewed(&PRODUCTS[&pid], Some(&set), &[])?;
        assert!(cfg.skipped().is_empty(), "{pid:04x} {:?}", cfg.skipped());
        let mut r = Routing::configured(&cfg);
        for (key, down, id) in [
            (Q, true, 4),
            (W, true, 8),
            (E, true, 8),
            (E, true, 8),
            (W, false, 4),
            (E, false, 4),
            (A, true, 1),
            (S, true, 1),
            (S, false, 1),
            (A, false, 4),
            // Deliberately selecting a temporarily held map still commits it.
            (A, true, 1),
            (E, true, 1),
            (E, false, 1),
            (A, false, 1),
            (Q, false, 1),
        ] {
            assert_eq!(r.change(key, down), Some(Change::Consume));
            assert_eq!(r.maps[&pid].current(), id, "{pid:04x} {key} {down}");
        }
        assert!(r.held.is_empty());
    }
    Ok(())
}

#[test]
fn permanent_choice_supersedes_holds_and_steps_follow_surviving_numbers() -> Result<()> {
    let p = &PRODUCTS[&0x207];
    let mut set = pad()?;
    for (from, source, target) in [
        ("Default", "KEY_Q", Action::Hold(4)),
        ("Work", "KEY_W", Action::Select(8)),
        ("Other", "KEY_E", Action::CycleUp),
        ("Default", "KEY_E", Action::CycleDown),
        ("Other", "KEY_Q", Action::Previous),
        ("Work", "KEY_E", Action::Next),
    ] {
        assign(&mut set, from, source, target.binding());
    }
    let cfg = Config::reviewed(p, Some(&set), &[])?;
    let mut r = Routing::configured(&cfg);
    for (key, down, id) in [
        (Q, true, 4),
        (W, true, 8),
        (W, false, 8),
        (Q, false, 8),
        (E, true, 1),
        (E, false, 1),
        (E, true, 8),
        (E, false, 8),
        (Q, true, 4),
        (Q, false, 4),
        (E, true, 8),
        (E, false, 8),
    ] {
        assert_eq!(r.change(key, down), Some(Change::Consume));
        assert_eq!(r.maps[&p.pid].current(), id);
    }
    assert!(r.held.is_empty());
    assert_eq!(Routing::configured(&cfg).maps[&p.pid].current(), 1);
    Ok(())
}

#[test]
fn approvals_and_overlaps_cover_reachable_maps_only_and_never_claim_a_missing_target() -> Result<()>
{
    let p = &PRODUCTS[&0x207];
    let mut set = pad()?;
    assign(&mut set, "Default", "KEY_Q", Action::Select(4).binding());
    assign(&mut set, "Work", "KEY_W", Action::Select(1).binding());
    assign(&mut set, "Work", "KEY_E", key(12));
    assign(&mut set, "Other", "KEY_A", key(13));
    let cfg = |profiles: &Profiles| -> Result<Config> {
        let mut compiled = Config::linked(p, profiles, &[], Sources::default())?;
        compiled.bind_input(p.pid, Unit::new(p.pid, b"pad", 2), None)?;
        Ok(compiled)
    };
    let game = Game {
        keyboard: Some(LocalKeys {
            model: p.model,
            profile: "Default".into(),
        }),
        program: Some(std::env::temp_dir().join("editor.exe")),
        ..Game::new_link()
    };
    let linked = cfg(&set)?;
    assert!(linked.conflicts_with(E) && !linked.conflicts_with(A));
    assert!(linked.presses(12) && !linked.presses(13));
    let approval = linked.approval(&game)?;
    assign(&mut set, "Other", "KEY_A", key(14));
    assert_eq!(cfg(&set)?.approval(&game)?, approval);
    assign(&mut set, "Work", "KEY_E", key(14));
    assert_ne!(cfg(&set)?.approval(&game)?, approval);
    let mut second = Profiles::default();
    assign(&mut second, "Default", "KEY_A", key(17));
    let setup = |s: &Profiles| Config::reviewed(&PRODUCTS[&0x113], Some(s), &[]);
    let merged = setup(&second)?.with_keyboard(linked.clone())?;
    let mut r = Routing::configured(&merged);
    assert_eq!(r.route(Q, true), Some((Change::Consume, None)));
    assert_eq!(r.route(E, true), Some((Change::Consume, Some(1))));
    assert_eq!(r.route(A, true), Some((Change::Consume, Some(0))));
    assert_eq!(r.maps[&p.pid].programs.as_ref(), &[1]);
    assign(&mut second, "Default", "KEY_E", key(16));
    assert!(setup(&second)?.with_keyboard(linked).is_err());
    set.entries.remove("Work");
    let missing = cfg(&set)?;
    assert!(missing.empty() && !missing.uses(Q));
    assert!(missing.skipped()[0].contains("Keymap is missing."));
    Ok(())
}
