use super::*;
use crate::catalog::units::Unit;

#[test]
fn linked_speaker_eq_never_rewrites_the_saved_curve() {
    use crate::catalog::speakers::v2;
    for pid in [v2::PRO, v2::V2, v2::X] {
        let p = &PRODUCTS[&pid];
        assert!(p.controls.contains(&Control::PlaybackEq));
        assert!(!Output.native(p));
        let choices = Output.choices(p);
        assert!(choices.iter().any(|m| matches!(m, Mode::Preset(_))));
        for choice in choices {
            let mut profile = Profiles::default();
            profile.set(Output, Some(choice));
            assert!(profile.valid(p.model));
            let unit = Unit::new(pid, b"speaker", 1);
            assert!(
                commands(&Rules::from([(p.model, profile)]), &[pid], |_| Some(unit)).is_empty()
            );
        }
    }
}

#[test]
fn every_game_card_has_real_presets_and_validates_its_saved_choices() {
    let mut n = [0usize; 2];
    let mut direct = 0;
    for p in PRODUCTS.values().filter(|p| p.model == p.pid) {
        for (index, key) in Field::ALL.into_iter().enumerate() {
            let choices = key.choices(p);
            if !key.available(p.model) {
                assert!(choices.is_empty());
                continue;
            }
            if key == Output && crate::catalog::levels::surround::supported(p.pid) {
                assert_eq!(choices, [Mode::Current]);
                assert!(!key.native(p));
                continue;
            }
            n[index] += 1;
            if key == Output && key.native(p) {
                direct += 1;
            }
            assert!(
                choices
                    .iter()
                    .filter(|m| matches!(m, Mode::Preset(_)))
                    .count()
                    >= 3,
                "{} {:?}",
                p.pid,
                choices
            );
            for choice in choices {
                let mut profile = Profiles::default();
                profile.set(key, Some(choice));
                assert!(profile.valid(p.model));
            }
        }
    }
    assert_eq!(n, [36, 2]);
    assert!(direct >= 10);
}
#[test]
fn two_games_override_only_requested_columns_and_closing_restores_the_previous_game() {
    const MODEL: u16 = 1383;
    let unit = Unit::new(MODEL, b"headset", 1);
    let arrival = |_| Some(unit);
    let mut games = Games::new();
    let mut set = |key: &str, field, choice| {
        games
            .entry(key.into())
            .or_default()
            .audio
            .entry(MODEL)
            .or_default()
            .set(field, Some(choice));
    };
    set("first", Output, Mode::Preset("Game".into()));
    set("first", Haptics, Mode::Preset("Controlled".into()));
    set("next", Output, Mode::Preset("Movie".into()));
    let mut running = vec!["first".into(), "next".into()];
    let overrides = wanted(&games, &running);
    assert_eq!(
        commands(&overrides, &[MODEL], arrival),
        Request::from([
            ((MODEL, Output), (unit, "Movie".into())),
            ((MODEL, Haptics), (unit, "Controlled".into()))
        ])
    );
    assert!(commands(&overrides, &[MODEL, 0x568], arrival).is_empty());
    assert!(commands(&overrides, &[], arrival).is_empty());
    let copy: Games = serde_json::from_str(&serde_json::to_string(&games).unwrap()).unwrap();
    assert_eq!(copy, games);
    running.pop();
    assert_eq!(
        commands(&wanted(&games, &running), &[MODEL], arrival)[&(MODEL, Output)],
        (unit, "Game".into())
    );
    running.clear();
    assert!(wanted(&games, &running).is_empty());
}

#[test]
fn an_unchanged_game_preset_is_reconsidered_only_on_a_new_arrival() {
    let pid = 1383;
    let mut profiles = Profiles::default();
    profiles.set(Output, Some(Mode::Preset("Movie".into())));
    profiles.set(Haptics, Some(Mode::Preset("Controlled".into())));
    let rules = Rules::from([(pid, profiles)]);
    let selection = |arrival| {
        commands(&rules, &[pid], |_| {
            Some(Unit::new(pid, b"headset", arrival))
        })
    };
    let first = selection(1);
    assert_eq!(first.len(), 2);
    assert_eq!(first, selection(1));
    assert_ne!(first, selection(2));
    assert!(commands(&rules, &[pid], |_| None).is_empty());
}

#[test]
fn every_title_pair_is_local_and_requires_an_existing_output_link() {
    let mut count = 0;
    for p in PRODUCTS
        .values()
        .filter(|p| p.pid == p.model && Output.available(p.pid))
    {
        count += 1;
        let pair = Curves {
            name: "My title".into(),
            immersive: [3; 10],
            competitive: [-5; 10],
        };
        let mut profiles = Profiles::default();
        assert!(!profiles.select_curves(pair.clone(), Style::Competitive));
        profiles.set(Output, Some(Mode::Title(Style::Competitive)));
        assert!(!profiles.valid(p.model));
        for style in Style::ALL {
            assert!(profiles.select_curves(pair.clone(), style));
            assert!(profiles.valid(p.model));
            assert!(profiles.choices(Output, p).contains(&Mode::Title(style)));
            assert!(!profiles.choices(Haptics, p).contains(&Mode::Title(style)));
            let selected = Rules::from([(p.model, profiles.clone())]);
            assert!(
                commands(&selected, &[p.pid], |pid| Some(Unit::new(pid, b"unit", 1))).is_empty()
            );
            let json = serde_json::to_string(&profiles).unwrap();
            assert_eq!(serde_json::from_str::<Profiles>(&json).unwrap(), profiles);
        }
        profiles.set(Output, Some(Mode::Current));
        assert!(profiles.valid(p.model));
        assert_eq!(profiles.curves(), Some(&pair));
        profiles.set(Output, None);
        assert!(profiles.curves().is_none() && profiles.empty());
    }
    assert_eq!(count, 39);
    for model in [
        0x2b6, 0x51a, 0x51c, 0x51e, 0x520, 0x521, 0x527, 0x528, 0x529, 0x52d, 0x532, 0x533, 0x549,
        0x555, 0x55a, 0x55c, 0x55e, 0x567, 0x56b, 0x56e, 0x570, 0x5a2, 0x5a3, 0xf66,
    ] {
        assert!(Output.available(model), "{model:04X}");
    }
}

#[test]
fn title_curves_follow_only_the_winning_output_and_survive_haptics_changes() {
    let model = 1383;
    let mut games = Games::new();
    let pair = Curves {
        name: "Custom title".into(),
        ..Default::default()
    };
    let output = games
        .entry("title".into())
        .or_default()
        .audio
        .entry(model)
        .or_default();
    output.set(Output, Some(Mode::Current));
    assert!(output.select_curves(pair.clone(), Style::Competitive));
    let other = games
        .entry("other".into())
        .or_default()
        .audio
        .entry(model)
        .or_default();
    other.set(Haptics, Some(Mode::Current));
    let legacy: Profiles =
        serde_json::from_str(r#"{"output":"Immersive","haptics":null}"#).unwrap();
    assert!(legacy.curves().is_none());
    games
        .entry("legacy".into())
        .or_default()
        .audio
        .insert(model, legacy);
    let mut running = vec!["title".into(), "other".into()];
    assert_eq!(wanted(&games, &running)[&model].curves(), Some(&pair));
    running.push("legacy".into());
    assert!(wanted(&games, &running)[&model].curves().is_none());
    running.pop();
    assert_eq!(wanted(&games, &running)[&model].curves(), Some(&pair));
}
