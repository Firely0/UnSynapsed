use super::*;
use crate::{catalog::PRODUCTS, link::Transport};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

#[derive(Default)]
struct State {
    values: [Cell<u8>; 3],
    writes: RefCell<Vec<(u8, u8)>>,
    lose: Cell<u8>,
    reject: Cell<Option<u8>>,
    bad_echo: Cell<bool>,
}
struct Mock {
    tx: u8,
    state: Rc<State>,
    response: [u8; 90],
}
impl Transport for Mock {
    fn send(&mut self, req: &[u8; 90]) -> Result<()> {
        if req[5..9] == [1, 2, 0xab, 0] {
            self.response = *req;
            self.response[0] = 2;
            return Ok(());
        }
        assert_eq!((req[1], req[5], req[6], req[8]), (self.tx, 2, 2, 2));
        let s = &self.state;
        let value = &s.values[match req[7] & 0x7f {
            0x28 => 0,
            0x44 => 1,
            0x45 => 2,
            _ => panic!("Unexpected command"),
        }];
        self.response = *req;
        if req[7] >= 0x80 {
            assert_eq!(req[9], 0);
            self.response[8] += u8::from(s.bad_echo.get());
            self.response[9] = value.get();
        } else {
            s.writes.borrow_mut().push((req[7], req[9]));
            value.set(req[9]);
        }
        self.response[0] = 2;
        self.response[88] = self.response[2..88].iter().fold(0, |a, b| a ^ b);
        Ok(())
    }
    fn recv(&mut self) -> Result<[u8; 90]> {
        if Some(self.response[7]) == self.state.reject.get() {
            self.state.reject.set(None);
            self.response[0] = 3;
        }
        if self.response[7] == self.state.lose.get() {
            self.state.lose.set(0);
            bail!("Lost ack")
        }
        Ok(self.response)
    }
}
fn device(pid: u16) -> (Link, Rc<State>) {
    let state = Rc::new(State::default());
    let tx = if pid == 0x2f5 { 0x80 } else { 0 };
    let io = Box::new(Mock {
        tx,
        state: state.clone(),
        response: [0; 90],
    });
    (Link { pid, io }, state)
}

#[test]
fn per_model_values_and_routes_match_the_saved_fields() -> Result<()> {
    let mut count = 0;
    for p in PRODUCTS.values() {
        if fields(p.pid).next().is_none() {
            continue;
        }
        count += 1;
        let (mut l, s) = device(p.pid);
        let raw = if matches!(p.pid, 0x2d0 | 0x2e6) {
            [10, 12, 14]
        } else {
            [3, 5, 8]
        };
        let mut profiles = Profiles::default();
        let available = crate::panels::for_tab(p.model, "Customize");
        for (panel, label) in fields(p.pid) {
            let field = available
                .iter()
                .find(|g| g.title == panel)
                .unwrap()
                .fields
                .iter()
                .find(|f| f.label == label)
                .unwrap();
            for choice in &field.options {
                profiles
                    .preferences
                    .entry(profiles.selected.clone())
                    .or_default()
                    .insert(
                        preference_key("Customize", panel, label),
                        Preference::Choice(choice.clone()),
                    );
            }
        }
        s.values[0].set(raw[0]);
        let options = project(p, &profiles);
        let plan = options.review(&mut l, 2)?;
        assert_eq!(
            plan.included().len(),
            if p.pid == joystick::PID { 3 } else { 1 }
        );
        assert!(s.writes.borrow().is_empty());
        plan.commit(&mut l, |_| Ok(()))?;
        assert_eq!(s.values[0].get(), raw[2]);
        let state = options.review(&mut l, 2)?;
        assert!(state.same_scope(&plan));
        let before = s.writes.borrow().len();
        state.commit(&mut l, |_| Ok(()))?;
        assert_eq!(s.writes.borrow().len(), before);
    }
    assert_eq!(count, 11);
    assert!(fields(0x2f6).next().is_none());
    Ok(())
}

fn options() -> Options {
    Options {
        settings: vec![
            (Setting::Bottom, "Responsive".into()),
            (Setting::Output, "Left Stick".into()),
            (Setting::Orientation, "Rotated".into()),
        ],
        ..Default::default()
    }
}

#[test]
fn orientation_refusal_is_preserved_when_the_profile_changes_before_restore() -> Result<()> {
    let (mut link, s) = device(joystick::PID);
    s.values[0].set(5);
    s.reject.set(Some(0x45));
    let plan = options().review(&mut link, 2)?;
    let error = plan
        .commit(&mut link, |_| {
            ensure!(
                s.reject.get().is_some(),
                "Device profiles changed. Review again"
            );
            Ok(())
        })
        .unwrap_err();
    assert_eq!(
        error
            .downcast_ref::<crate::link::DeviceStatus>()
            .and_then(|s| s.code_for(link.pid)),
        Some(3),
        "{error:#}"
    );
    assert!(
        format!("{error:#}").contains("Could not restore"),
        "{error:#}"
    );
    assert_eq!(*s.writes.borrow(), [(0x28, 3), (0x44, 1), (0x45, 1)]);
    Ok(())
}

#[test]
fn a_rejected_stick_orientation_is_not_ours_to_restore() -> Result<()> {
    let (mut l, s) = device(joystick::PID);
    s.values[0].set(5);
    s.reject.set(Some(0x45));
    let plan = options().review(&mut l, 2)?;
    assert!(plan.commit(&mut l, |_| Ok(())).is_err());
    assert_eq!(
        *s.writes.borrow(),
        [(0x28, 3), (0x44, 1), (0x45, 1), (0x44, 0), (0x28, 5)]
    );
    assert_eq!(s.values[2].get(), 1);
    Ok(())
}

#[test]
fn lost_ack_restores_only_changed_fields_in_reverse_order() -> Result<()> {
    let (mut l, s) = device(joystick::PID);
    s.values[0].set(5);
    s.lose.set(0x45);
    let plan = options().review(&mut l, 2)?;
    assert!(plan.commit(&mut l, |_| Ok(())).is_err());
    assert_eq!(
        *s.writes.borrow(),
        [
            (0x28, 3),
            (0x44, 1),
            (0x45, 1),
            (0x45, 0),
            (0x44, 0),
            (0x28, 5)
        ]
    );
    assert_eq!(options().review(&mut l, 2)?, plan);
    Ok(())
}

#[test]
fn refuses_invalid_values_mismatched_slots_wrong_models_and_drift() -> Result<()> {
    let (mut l, s) = device(joystick::PID);
    assert!(options().review(&mut l, 2).is_err());
    s.values[0].set(3);
    s.bad_echo.set(true);
    assert!(options().review(&mut l, 2).is_err());
    s.bad_echo.set(false);
    let plan = options().review(&mut l, 2)?;
    s.values[0].set(8);
    assert!(plan.commit(&mut l, |_| Ok(())).is_err());
    l.pid = 0x2cf;
    assert!(options().review(&mut l, 2).is_err());
    assert!(plan.commit(&mut l, |_| Ok(())).is_err());
    assert!(s.writes.borrow().is_empty());
    Ok(())
}
