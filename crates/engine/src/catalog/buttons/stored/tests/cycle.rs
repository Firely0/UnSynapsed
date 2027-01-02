//! Product 226, #17. The receiver reported Standard on both selectors.
//! The key actions below are synthetic. A full review and two explicit
//! assignments are required even though the factory default is shared.
use super::*;

const KEY: &str = "DKM_SB_01";
const CYCLE: [u8; 7] = [7, 1, 4, 0, 0, 0, 0];
const ALT: [u8; 7] = [2, 2, 0, 7, 0, 0, 0];

fn both() -> Layers {
    let mut layers = edit(KEY, ActionKind::Profile, 4);
    layers[1] = layers[0].clone();
    layers
}

fn receiver() -> (Link, Rc<RefCell<State>>) {
    let (link, state) = device(0xe3);
    {
        let mut st = state.borrow_mut();
        st.alter_read = Some(zero_mode);
        st.last_write_mode = true;
        st.actions.insert([1, 14, 1], ALT);
        st.actions.insert([2, 14, 0], ALT);
        st.actions.insert([2, 14, 1], ALT);
    }
    (link, state)
}

#[test]
fn restore_both_explicit_cycle_assignments_even_when_the_slot_starts_flat() -> Result<()> {
    for old in [[0; 7], ALT, [17, 1, 80, 0, 0, 0, 0]] {
        let (mut link, state) = receiver();
        for layer in 0..=1 {
            state.borrow_mut().actions.insert([2, 14, layer], old);
        }
        let mut excluded = vec![];
        let plan = review_profile(&mut link, 0x1f, 2, &both(), Some(&mut excluded))?;
        assert_eq!(plan.len(), 2, "{excluded:?}");
        assert!(excluded.is_empty() && plan.restores_cycle());
        assert!(state.borrow().writes.is_empty());
        let mut guards = 0;
        plan.commit(&mut link, &BTreeMap::new(), |_| {
            guards += 1;
            Ok(())
        })?;
        assert!(guards >= 2);
        {
            let st = state.borrow();
            assert_eq!(
                st.writes,
                [
                    [2, 14, 0, 7, 1, 4, 0, 0, 0, 0],
                    [2, 14, 1, 7, 1, 4, 0, 0, 0, 0]
                ]
            );
            assert_eq!(st.actions[&[1, 14, 1]], ALT);
            assert!(st.reads.iter().all(|(tx, key)| *tx < 31 && key[0] == 2));
        }
        // A new read cannot infer independent selectors from those same values.
        assert!(review_stored(&mut link, 0x1f, 2, &both()).is_err());
        let next = review_profile(&mut link, 0x1f, 2, &both(), Some(&mut excluded))?;
        assert_eq!(next.len(), 0);
        next.commit(&mut link, &BTreeMap::new(), |_| Ok(()))?;
        assert_eq!(state.borrow().writes.len(), 2);
    }
    Ok(())
}

#[test]
fn no_cycle_override_on_a_single_layer_or_undecodable_assignments() -> Result<()> {
    let (mut link, state) = receiver();
    let normal = edit(KEY, ActionKind::Profile, 4);
    let mut other = edit(KEY, ActionKind::Shortcut, 4);
    other[1] = other[0].clone();
    let mut conflict = both();
    conflict[1] = other[1].clone();
    for changes in [
        normal.clone(),
        [Default::default(), normal[0].clone()],
        other,
        conflict,
    ] {
        let mut excluded = vec![];
        let plan = review_profile(&mut link, 0x1f, 2, &changes, Some(&mut excluded))?;
        assert_eq!(plan.len(), 0);
        assert!(!plan.restores_cycle());
        assert_eq!(excluded.len(), 1);
        assert_eq!(excluded[0].contains("both layers"), changes == normal);
    }
    for value in [
        [0xff, 0, 0, 0, 0, 0, 0],
        [17, 1, 89, 0, 0, 0, 0],
        [4, 2, 0, 7, 0, 0, 0],
    ] {
        for layer in 0..=1 {
            state.borrow_mut().actions.insert([2, 14, layer], value);
        }
        let mut excluded = vec![];
        assert_eq!(
            review_profile(&mut link, 0x1f, 2, &both(), Some(&mut excluded))?.len(),
            0
        );
    }
    assert!(state.borrow().writes.is_empty());
    Ok(())
}

#[test]
fn interrupted_cycle_restore_only_finishes_the_missing_assignment() -> Result<()> {
    let (mut link, state) = receiver();
    let plan = review_profile(&mut link, 0x1f, 2, &both(), Some(&mut vec![]))?;
    let mut guards = 0;
    assert!(
        plan.commit(&mut link, &BTreeMap::new(), |_| {
            guards += 1;
            ensure!(guards == 1, "Destination changed");
            Ok(())
        })
        .is_err()
    );
    assert_eq!(state.borrow().writes.len(), 1);
    assert_eq!(state.borrow().actions[&[2, 14, 0]], CYCLE);
    assert!(
        plan.commit(&mut link, &BTreeMap::new(), |_| Ok(()))
            .is_err()
    );
    assert_eq!(state.borrow().writes.len(), 1);
    let fresh = review_profile(&mut link, 0x1f, 2, &both(), Some(&mut vec![]))?;
    fresh.commit(&mut link, &BTreeMap::new(), |_| Ok(()))?;
    assert_eq!(state.borrow().writes.len(), 2);
    assert_eq!(state.borrow().actions[&[2, 14, 1]], CYCLE);
    Ok(())
}

#[test]
fn cycle_restore_refuses_stale_replies_and_a_changed_sibling() -> Result<()> {
    for case in 0..4 {
        let (mut link, state) = receiver();
        let plan = review_profile(&mut link, 0x1f, 2, &both(), Some(&mut vec![]))?;
        {
            let mut s = state.borrow_mut();
            match case {
                0 => {
                    s.actions.insert([2, 14, 1], [0; 7]);
                }
                1 => s.alter_read = Some(|_, b| b[8] = 1),
                2 => s.clobber_sibling = true,
                _ => s.lose_ack = true,
            }
        }
        assert!(
            plan.commit(&mut link, &BTreeMap::new(), |_| Ok(()))
                .is_err()
        );
        let st = state.borrow();
        assert_eq!(st.writes.len(), usize::from(case >= 2));
        if case == 3 {
            assert!(st.reads_after_loss > 0);
        }
    }
    Ok(())
}

#[test]
fn cycle_review_uses_the_requested_slot_and_finishes_other_edits_first() -> Result<()> {
    // A visible difference on input 14 can vouch for a change on the
    // same bank before (but never after) the profile switch is restored.
    let (mut link, state) = receiver();
    state.borrow_mut().actions.insert([2, 14, 0], CYCLE);
    state.borrow_mut().extra_ids.push(52);
    let mut layers = both();
    layers[0].extend(edit("RepeatScrollLeft", ActionKind::Shortcut, 5)[0].clone());
    let plan = review_profile(&mut link, 0x1f, 2, &layers, Some(&mut vec![]))?;
    assert_eq!(plan.len(), 3);
    plan.commit(&mut link, &BTreeMap::new(), |_| Ok(()))?;
    assert_eq!(
        state.borrow().writes,
        [
            [2, 52, 0, 2, 2, 0, 5, 0, 0, 0],
            [2, 14, 1, 7, 1, 4, 0, 0, 0, 0]
        ]
    );
    Ok(())
}

#[test]
fn shared_cycle_needs_the_same_direct_connection_and_a_full_review() -> Result<()> {
    for (pid, via) in [
        (0xe3, None),
        (0xa7, None),
        (0xa8, None),
        (0xa8, Some(0x00a4)),
    ] {
        let (mut link, state) = device(pid);
        {
            let mut st = state.borrow_mut();
            if pid != 0xe3 {
                st.extra_ids.push(14);
            }
            st.via = via;
            st.alter_read = Some(zero_mode);
        }
        let mut layers = both();
        // A stale repeat count on an imported non-macro is not encoded.
        layers[1].get_mut(KEY).unwrap().binding.count = 3;
        assert!(review_stored(&mut link, 0x1f, 2, &layers).is_err());
        let plan = review_profile(&mut link, 0x1f, 2, &layers, Some(&mut vec![]))?;
        assert_eq!(plan.restores_cycle(), via.is_none(), "{pid:04X}");
        assert!(state.borrow().writes.is_empty());
        plan.commit(&mut link, &BTreeMap::new(), |_| Ok(()))?;
        assert_eq!(
            state.borrow().writes.len(),
            if via.is_some() { 0 } else { 2 }
        );
    }
    Ok(())
}

#[test]
fn a_different_echo_or_transport_cannot_reuse_a_cycle_review() -> Result<()> {
    for relay in [false, true] {
        let (mut link, state) = receiver();
        let first = review_profile(&mut link, 0x1f, 2, &both(), Some(&mut vec![]))?;
        if relay {
            state.borrow_mut().via = Some(0xf1);
        } else {
            state.borrow_mut().alter_read = None;
            let fresh = review_profile(&mut link, 0x1f, 2, &both(), Some(&mut vec![]))?;
            assert!(!first.same_scope(&fresh));
        }
        assert!(
            first
                .commit(&mut link, &BTreeMap::new(), |_| Ok(()))
                .is_err()
        );
        assert!(state.borrow().writes.is_empty());
    }
    Ok(())
}
