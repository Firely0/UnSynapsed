use super::*;

fn baseline() -> Reading {
    Reading {
        buttons: vec![false; 8],
        axes: vec![0., 0.5, 0.5, 1., 0.5, 0.5],
        hats: vec![0],
        mapped: Mapped::default(),
    }
}
fn hold(guide: &mut Guide, target: Target, reading: &Reading) {
    for _ in 0..STABLE {
        guide.sample(target, reading);
    }
}
fn demonstrate(target: Target, changes: impl IntoIterator<Item = Reading>) -> Guide {
    let mut guide = Guide::default();
    hold(&mut guide, target, &baseline());
    for reading in changes {
        hold(&mut guide, target, &reading);
        hold(&mut guide, target, &baseline());
    }
    guide
}
fn move_axis(i: usize, value: f32) -> Reading {
    let mut r = baseline();
    r.axes[i] = value;
    r
}

#[test]
fn trigger_guide_needs_a_stable_released_repetition_and_review() {
    let target = Target::Triggers;
    let left = move_axis(3, 0.);
    let right = move_axis(0, 1.);
    let mut guide = Guide::default();
    hold(&mut guide, target, &baseline());
    for _ in 1..STABLE {
        guide.sample(target, &left);
    }
    hold(&mut guide, target, &baseline());
    assert!(guide.hits.is_empty());
    hold(&mut guide, target, &left);
    hold(&mut guide, target, &right);
    assert_eq!(guide.phase, Phase::Release);
    assert_eq!(guide.hits.len(), 1);

    let mut guide = demonstrate(
        target,
        [left.clone(), right.clone(), left.clone(), right.clone()],
    );
    assert_eq!(guide.phase, Phase::Review);
    let mut reading = baseline();
    reading.axes[3] = 0.375;
    reading.axes[0] = 0.25;
    assert_eq!(
        guide.mapping(target, &reading).unwrap().triggers,
        Some([0.625, 0.25])
    );
    assert!(guide.confirmed(target, &reading).is_none());
    guide.phase = Phase::Confirmed;
    assert_eq!(
        guide.confirmed(target, &reading).unwrap().triggers,
        Some([0.625, 0.25])
    );
    reading.axes.clear();
    assert!(guide.confirmed(target, &reading).is_none());

    for bad in [
        vec![left.clone(), left.clone()],
        vec![left, right.clone(), right],
        vec![move_axis(2, 1.)],
    ] {
        assert_eq!(demonstrate(target, bad).phase, Phase::Conflict);
    }
}

#[test]
fn both_sticks_must_return_to_center_and_use_four_distinct_signed_axes() {
    let target = Target::Sticks;
    let guide = demonstrate(
        target,
        [
            (4, 0.),
            (4, 1.),
            (5, 1.),
            (5, 0.),
            (2, 1.),
            (2, 0.),
            (1, 0.),
            (1, 1.),
        ]
        .map(|(i, x)| move_axis(i, x)),
    );
    assert_eq!(guide.phase, Phase::Review);
    let mut r = baseline();
    r.axes = vec![0., 0.25, 0.125, 1., 0.875, 0.5];
    assert_eq!(
        guide.mapping(target, &r).unwrap().sticks,
        Some([[-0.75, 0.], [-0.75, 0.5]])
    );

    let simultaneous = {
        let mut r = move_axis(1, 0.);
        r.axes[5] = 0.9;
        r
    };
    for bad in [
        vec![simultaneous],
        vec![move_axis(1, 0.), move_axis(2, 1.)],
        vec![move_axis(1, 0.), move_axis(1, 0.)],
        vec![move_axis(1, 0.), move_axis(1, 1.), move_axis(1, 0.)],
    ] {
        assert_eq!(demonstrate(target, bad).phase, Phase::Conflict);
    }
}

#[test]
fn a_dpad_uses_one_hat_or_four_distinct_buttons() {
    let target = Target::Dpad;
    let button = |i: usize| {
        let mut r = baseline();
        r.buttons[i] = true;
        r
    };
    let hat = |direction| {
        let mut r = baseline();
        r.hats[0] = direction;
        r
    };
    let buttons = demonstrate(target, [2, 4, 3, 0].map(button));
    let switch = demonstrate(target, [1, 5, 7, 3].map(hat));
    let mut both = button(4);
    both.buttons[3] = true;
    let expected = Some([false, true, true, false]);
    assert_eq!(buttons.mapping(target, &both).unwrap().dpad, expected);
    assert_eq!(switch.mapping(target, &hat(6)).unwrap().dpad, expected);
    for bad in [
        vec![both],
        vec![hat(3)],
        vec![hat(1), button(1)],
        vec![button(2), button(2)],
    ] {
        assert_eq!(demonstrate(target, bad).phase, Phase::Conflict);
    }
}
