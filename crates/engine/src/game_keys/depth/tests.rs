use super::*;

#[test]
fn two_actions_keep_independent_distance_and_reverse_release_on_full_lift() -> Result<()> {
    use stages::{Output, Pair};
    let mut models = Vec::new();
    for p in crate::catalog::PRODUCTS
        .values()
        .filter(|p| pad::supported(p.pid) && p.pid == p.model && !p.bluetooth)
    {
        let b = p
            .layout()
            .buttons
            .iter()
            .find(|b| stages::available(p, b))
            .unwrap_or_else(|| panic!("no staged key for {:04X}", p.pid));
        models.push(p.pid);
        let mut pair = Pair::new(p.pid, 4);
        assert!(pair.validate(p.pid).is_err());
        pair.stages[1].output = Output::Keyboard { key: 5, mods: 1 };
        let mut assignments = Mappings::default();
        let action = Action::Stages(pair.clone());
        assignments.0.insert(b.id.clone(), action.clone());
        assignments.validate(p)?;
        assert_eq!(assignments.sensor_rules(p), assignments);
        let decoded: Action = serde_json::from_str(&serde_json::to_string(&action)?)?;
        assert_eq!(action, decoded);
        let rule = Rule::Mapping(decoded);
        assert_eq!(rule.output(0, 1)?, [224, 5]);
        let mut travel = Travel::default();
        let [low, high] = pair.stages;
        let value = |v| {
            if stages::byte_sensor(p.pid) {
                v * 257u16
            } else {
                v
            }
        };
        let mut frame = |v| {
            let mut events = Vec::new();
            travel.update_mapping(p.pid, &action, v, |i, e| events.push((i, e)));
            events
        };
        use Edge::{Press, Release};
        assert!(frame(value(low.press) - 1).is_empty());
        assert_eq!(frame(value(low.press)), [(0, Press)]);
        assert_eq!(frame(value(high.press)), [(1, Press)]);
        assert!(frame(value(high.release)).is_empty());
        assert_eq!(frame(value(high.release) - 1), [(1, Release)]);
        assert!(frame(value(high.press) - 1).is_empty());
        assert_eq!(frame(0), [(0, Release)]);
        assert_eq!(frame(u16::MAX), [(0, Press), (1, Press)]);
        assert_eq!(frame(0), [(1, Release), (0, Release)]);
        pair.stages[0].release = pair.stages[0].press + 1;
        assert!(pair.validate(p.pid).is_err());
        pair.stages.swap(0, 1);
        pair.stages[1].release = low.release;
        assert!(pair.validate(p.pid).is_err());
    }
    assert!(models.len() >= 15, "{models:?}");
    Ok(())
}
use crate::catalog::PRODUCTS;

fn sample() -> Stroke {
    let mut rule = Stroke::new(719);
    rule.rows[0].key = 6;
    rule.rows[0].span(0, 2);
    rule.rows[1].key = 7;
    rule.rows[1].span(1, 1);
    rule.rows[2].key = 8;
    rule.rows[2].span(2, 3);
    rule
}
fn trace(levels: &[u8]) -> Vec<(usize, Edge)> {
    let mut travel = Travel::default();
    let mut events = Vec::new();
    let rule = sample();
    for level in levels {
        travel.update(&rule, u16::from(*level) * actuation::TENTH, |id, edge| {
            events.push((id, edge))
        });
    }
    assert!(!travel.held.into_iter().any(|b| b));
    events
}
#[test]
fn fast_press_crosses_both_points_and_releases_before_next_chord() {
    use Edge::*;
    let sequence = [(0, Press), (1, Tap), (0, Release), (2, Press), (2, Release)];
    assert_eq!(trace(&[40, 0]), sequence);
    assert_eq!(
        trace(&[1, 11, 12, 12, 13, 34, 35, 36, 35, 33, 13, 12, 11, 0]),
        sequence
    );
    assert_eq!(trace(&[11, 0]), []);
    assert_eq!(trace(&[12, 13, 0]), [(0, Press), (0, Release)]);
}
#[test]
fn reversing_a_drag_toggles_the_same_hold() {
    let mut r = Row::default();
    r.span(3, 0);
    assert_eq!(
        r.points,
        [Trigger::Hold, Trigger::Hold, Trigger::Hold, Trigger::None]
    );
    r.span(0, 3);
    assert_eq!(r, Row::default());
    r.span(2, 2);
    assert_eq!(r.points[2], Trigger::Tap);
    r.span(2, 2);
    assert_eq!(r, Row::default());
}
#[test]
fn validates_catalog_address_and_each_depth_range() -> Result<()> {
    let p = &PRODUCTS[&719];
    let mut rule = sample();
    let mut map = Mappings::default();
    map.0.insert("KEY_A".into(), Action::Keys(rule.clone()));
    map.validate(p)?;
    let mut prefs = Preferences::new();
    map.clone().save(&mut prefs);
    assert_eq!(Mappings::get(&prefs), Some(&map));
    assert!(map.validate(&PRODUCTS[&742]).is_err());
    rule.levels = Stroke::new(742).levels;
    rule.validate(742)?;
    rule.levels[0] = rule.levels[1];
    assert!(rule.validate(742).is_err());
    assert!(map.validate(&PRODUCTS[&0xa7]).is_err());
    Ok(())
}
