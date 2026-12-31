use super::*;
use crate::catalog::{Session, presets::Preset, units::Unit};
use lighting::{PID, Request, Source, View};
use std::time::{Duration, Instant};

struct Mock {
    session: Session,
    state: Rc<RefCell<State>>,
    source: Source,
    unit: Unit,
}
impl Mock {
    fn new() -> Self {
        let (mut link, state) = device(PID);
        let unit = Unit::new(PID, b"controller", 3);
        let (control, value, source) = read_controls(&PRODUCTS[&PID], &mut link)
            .into_iter()
            .find_map(|(c, r)| {
                let value = r.ok()?;
                Some((c, value, Source::from_reading(unit, c, value)?))
            })
            .unwrap();
        let session = Session::from_controls(link, vec![(control, value)], Some(2));
        {
            let mut b = state.borrow_mut();
            b.regions = Some(vec![4, 3, 3, 1, 1]);
            b.effect = Some(vec![2, 0, 3, 0, 0, 0]);
            b.palette = Some(vec![2, 0, 13, 8, 1, 1, 5, 6, 7]);
        }
        Self {
            session,
            state,
            source,
            unit,
        }
    }
    fn read(&mut self) -> Result<View> {
        Request::read(self.source).simulate(&mut self.session, Instant::now(), self.unit)
    }
    fn write(&mut self, view: View, mut request: Request) -> Result<View> {
        assert!(request.approve(view));
        assert!(!request.approve(view));
        request.simulate(&mut self.session, Instant::now(), self.unit)
    }
}

#[test]
fn active_profile_extended_static_appends_custom_and_checks_the_whole_table() -> Result<()> {
    let mut m = Mock::new();
    let v = m.read()?;
    assert_eq!(v.source().slot(), 2);
    assert_eq!(v.effect(), Some(Value::Preset(Preset::Spectrum(2))));
    assert_eq!(v.colors(), Some(&[[5, 6, 7]][..]));
    assert_eq!(v.level(), Some(50));
    assert_eq!(
        m.state.borrow().lighting_reads[0][..6],
        [80, 15, 0x82, 2, 0, 0]
    );
    assert_eq!(
        m.state.borrow().lighting_reads[1],
        [5, 15, 0x82, 2, 0, 13, 0, 1]
    );
    assert!(m.state.borrow().writes.is_empty());

    let color = Value::Effect(1, [33, 22, 11]);
    let next = v.lighting(color, None)?.unwrap();
    assert!(next.replaced().is_none());
    let v = m.write(v, next)?;
    assert_eq!(v.effect(), Some(color));
    assert_eq!(v.colors(), Some(&[[5, 6, 7], [33, 22, 11]][..]));
    assert!(v.lighting(color, None)?.is_none());
    assert_eq!(
        m.state.borrow().writes,
        [vec![12, 15, 2, 2, 0, 13, 9, 1, 2, 5, 6, 7, 33, 22, 11]]
    );
    for (rgb, index) in [([68, 215, 182], 1), ([255, 255, 255], 7), ([5, 6, 7], 8)] {
        let v = m.read()?;
        let v = m.write(v, v.lighting(Value::Effect(1, rgb), None)?.unwrap())?;
        assert_eq!(v.effect(), Some(Value::Effect(1, rgb)));
        assert_eq!(
            m.state.borrow().writes.last().unwrap(),
            &vec![12, 15, 2, 2, 0, 13, index, 1, 2, 5, 6, 7, 33, 22, 11]
        );
    }
    Ok(())
}

#[test]
fn custom_table_needs_positive_read_and_replacing_a_full_entry_requires_selection() -> Result<()> {
    let mut m = Mock::new();
    let value = Value::Effect(1, [11, 55, 77]);
    for invalid in [
        vec![],
        vec![1, 0, 13, 0, 1, 0],
        vec![2, 4, 13, 0, 1, 0],
        vec![2, 0, 3, 0, 0, 0],
        vec![2, 0, 13, 0, 2, 0],
        vec![2, 0, 13, 9, 1, 1, 5, 6, 7],
        vec![2, 0, 13, 8, 1, 1, 5, 6],
        vec![2, 0, 13, 0, 1, 0, 5],
    ] {
        m.state.borrow_mut().palette = Some(invalid);
        let v = m.read()?;
        assert!(v.colors().is_none() && v.lighting(value, None).is_err());
    }
    let mut full = vec![2, 0, 13, 11, 1, 8];
    full.extend(1..=24);
    m.state.borrow_mut().palette = Some(full.clone());
    m.state.borrow_mut().effect = Some(full.clone());
    let v = m.read()?;
    assert_eq!(v.effect(), Some(Value::Effect(1, [10, 11, 12])));
    assert!(v.lighting(value, None).is_err());
    assert!(v.lighting(value, Some(8)).is_err());
    let request = v.lighting(value, Some(1))?.unwrap();
    assert_eq!(request.replaced(), Some((1, [4, 5, 6])));
    let v = m.write(v, request)?;
    assert_eq!(v.effect(), Some(value));
    full[3] = 9;
    full[9..12].copy_from_slice(&[11, 55, 77]);
    assert_eq!(m.state.borrow().writes[0][3..], full);
    Ok(())
}

#[test]
fn cycle_rates_off_and_brightness_each_write_one_scoped_setting() -> Result<()> {
    assert!(
        crate::panels::for_tab(PID, "Lighting")
            .iter()
            .flat_map(|g| &g.fields)
            .any(|f| f.label == "Quick Effect" && f.effect_speed)
    );
    let mut m = Mock::new();
    for (value, effect, rate) in [
        (Value::Preset(Preset::Spectrum(1)), 3, 2),
        (Value::Preset(Preset::Spectrum(3)), 3, 1),
        (Value::Preset(Preset::Spectrum(2)), 3, 0),
        (Value::Effect(0, [0; 3]), 0, 0),
    ] {
        let v = m.read()?;
        let v = m.write(v, v.lighting(value, None)?.unwrap())?;
        assert_eq!(v.effect(), Some(value));
        assert_eq!(
            m.state.borrow().writes.last().unwrap(),
            &vec![6, 15, 2, 2, 0, effect, 0, rate, 0]
        );
    }
    let v = m.read()?;
    assert!(v.lighting(Value::Effect(2, [22, 1, 3]), None).is_err());
    assert!(v.brightness(50)?.is_none());
    assert!(v.brightness(49).is_err());
    for (level, raw) in [(0, 0), (25, 63), (50, 127), (75, 191), (100, 255)] {
        let v = m.read()?;
        let v = m.write(v, v.brightness(level)?.unwrap())?;
        assert_eq!(v.level(), Some(level));
        assert_eq!(
            m.state.borrow().writes.last().unwrap(),
            &vec![3, 15, 4, 2, 0, raw]
        );
    }
    for regions in [
        vec![4, 3, 3, 1, 1, 5, 3, 3, 1, 1],
        vec![4, 3, 2, 1, 1],
        vec![4, 1, 3, 1, 2],
        vec![8, 1, 3, 1, 1],
    ] {
        m.state.borrow_mut().regions = Some(regions);
        let v = m.read()?;
        assert!(v.level().is_none() && v.brightness(25).is_err());
    }
    assert_eq!(m.state.borrow().writes.len(), 9);
    Ok(())
}

#[test]
fn lighting_checks_selection_peer_arrival_behavior_prior_colors_and_approval() -> Result<()> {
    let mut m = Mock::new();
    let v = m.read()?;
    let make = || {
        v.lighting(Value::Effect(1, [0, 255, 0]), None)
            .unwrap()
            .unwrap()
    };
    assert!(
        make()
            .simulate(&mut m.session, Instant::now(), m.unit)
            .is_err()
    );
    for (extra, u) in [(0, Unit::new(PID, b"controller", 4)), (6, m.unit)] {
        let mut request = make();
        assert!(request.approve(v));
        assert!(
            request
                .simulate(
                    &mut m.session,
                    Instant::now() + Duration::from_secs(extra),
                    u
                )
                .is_err()
        );
    }
    m.state.borrow_mut().active = 1;
    assert!(m.write(v, make()).is_err());
    m.state.borrow_mut().active = 2;
    m.state.borrow_mut().serial = b'Z';
    assert!(m.write(v, make()).is_err());
    m.state.borrow_mut().serial = b'X';
    m.state.borrow_mut().led_mode = 1;
    assert!(m.write(v, make()).is_err());
    m.state.borrow_mut().led_mode = 0;
    m.state.borrow_mut().palette.as_mut().unwrap()[6] = 3;
    let newer = m.read()?;
    assert!(!make().approve(newer));
    assert!(m.write(v, make()).is_err());
    assert!(m.state.borrow().writes.is_empty());
    Ok(())
}

#[test]
fn one_attempt_uses_fresh_readback_even_when_ack_is_lost() -> Result<()> {
    for case in ["lost", "mismatch", "replaced"] {
        let mut m = Mock::new();
        let v = m.read()?;
        match case {
            "lost" => m.state.borrow_mut().lost_led = true,
            "mismatch" => m.state.borrow_mut().bad_readback = true,
            "replaced" => m.state.borrow_mut().replace_after = Some(1),
            _ => unreachable!(),
        }
        let request = v.lighting(Value::Effect(1, [0, 255, 0]), None)?.unwrap();
        let result = m.write(v, request);
        assert_eq!(result.is_ok(), case == "lost");
        assert_eq!(m.state.borrow().writes.len(), 1);
    }
    Ok(())
}

#[test]
fn controller_rgb_wire_rejects_other_models_wrong_slots_and_unknown_payloads() {
    let encode = |pid, body: &[u8]| {
        let mut packet = [0; 90];
        packet[5..5 + body.len()].copy_from_slice(body);
        packet[88] = packet[2..88].iter().fold(0, |c, x| c ^ x);
        wire::encode(layout(pid).unwrap(), 0, &packet)
    };
    for pid in [
        0xa45, 0xa4c, 0xa57, 0xa59, 0xa74, 0xa75, 0xa7c, 0xa7d, 0x1013, 0x1025, 0x1032,
    ] {
        for cmd in [
            &[1, 0, 0xd6][..],
            &[80, 15, 0x82, 2],
            &[5, 15, 0x82, 2, 0, 13, 0, 1],
            &[6, 15, 2, 2, 0, 13, 0, 1, 0],
            &[3, 15, 4, 2, 0, 63],
        ] {
            assert_eq!(encode(pid, cmd).is_ok(), pid == PID);
        }
    }
    for body in [
        &[1, 0, 0x56, 0][..],
        &[5, 15, 0x82, 2, 0, 13, 1, 1],
        &[80, 15, 0x82, 2, 4],
        &[6, 15, 2, 0, 0, 3],
        &[6, 15, 2, 5, 0, 3],
        &[6, 15, 2, 2, 0, 3, 0, 3],
        &[6, 15, 2, 2, 0, 1],
        &[6, 15, 2, 2, 0, 13, 8, 1, 0],
        &[9, 15, 2, 2, 0, 13, 0, 1, 0],
        &[9, 15, 2, 2, 0, 13, 0, 1, 1, 1, 2, 3, 4],
        &[3, 15, 4, 2, 0, 1],
        &[3, 15, 4, 2, 4, 63],
    ] {
        assert!(encode(PID, body).is_err(), "{body:?}");
    }
}
