//! Two otherwise identical banks on one real command path, with failures
//! introduced only after the first confirmed automatic change.
use super::*;
use std::cell::Cell;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Default)]
enum Fault {
    #[default]
    None,
    Snapshot,
    EmptyBank(u8),
    Profile,
    Mode,
    Rate,
    ChangedRate,
    Replaced,
    Driver,
    NoAck,
    ReplacedAfterSet,
}
struct Port {
    base: Box<dyn Transport>,
    fault: Rc<Cell<Fault>>,
    snapshot: bool,
    read_rate: bool,
}
impl Transport for Port {
    fn send(&mut self, data: &[u8; 90]) -> Result<()> {
        let fault = self.fault.get();
        if fault == Fault::None {
            self.snapshot = false;
            self.read_rate = false;
        }
        if data[6..8] == [4, 0x85] {
            self.snapshot = true;
            if fault == Fault::Snapshot {
                anyhow::bail!("Simulated DPI failure")
            }
        }
        self.base.send(data)?;
        if data[6..8] == [0, 0x40] {
            if fault == Fault::NoAck {
                anyhow::bail!("Simulated lost acknowledgement")
            }
            if fault == Fault::ReplacedAfterSet {
                self.fault.set(Fault::Replaced);
            }
        }
        Ok(())
    }
    fn recv(&mut self) -> Result<[u8; 90]> {
        let mut r = self.base.recv()?;
        match (&r[6..8], self.fault.get()) {
            ([5, 0x88], Fault::EmptyBank(fill)) if r[10] == 0 => r[13..29].fill(fill),
            ([5, 0x88], Fault::Profile) if self.snapshot => {
                anyhow::bail!("Simulated header failure")
            }
            ([0, 0x84], Fault::Mode) if self.snapshot => anyhow::bail!("Simulated mode failure"),
            ([0, 0xc0], Fault::Rate) if self.snapshot => anyhow::bail!("Simulated rate failure"),
            ([0, 0xc0], Fault::ChangedRate) if r[8] == 0 => {
                if self.read_rate {
                    r[9] = 4;
                }
                self.read_rate = true;
            }
            ([5, 0x88], Fault::Replaced) if r[10] == 0 => r[13] ^= 0x11,
            ([0, 0x84], Fault::Driver) => r[8] = 3,
            _ => return Ok(r),
        }
        r[88] = r[2..88].iter().fold(0, |a, b| a ^ b);
        Ok(r)
    }
}

struct Active {
    session: Session,
    fault: Rc<Cell<Fault>>,
    writes: Writes,
    key: Slot,
}

impl Active {
    fn with_override() -> Result<Self> {
        let mut link = two_slot_mouse(Rc::new(Cell::new(2)), false);
        let key = link.mouse_key(2)?;
        let fault = Rc::new(Cell::new(Fault::None));
        link.io = Box::new(Port {
            base: link.io,
            fault: fault.clone(),
            snapshot: false,
            read_rate: false,
        });
        let (mut session, writes) = recording_session(link);
        // Arm from an ordinary editor gesture. Exercise the low battery
        // path without observing the system's foreground application.
        let profile = Profile {
            low: 25,
            eco: true,
            eco_hz: 125,
            hz: 1000,
            ..Default::default()
        };
        session.dispatch(Job::Edit(
            DOCK,
            EditTarget::Live(key.clone()),
            Area::Power,
            Box::new(profile),
            Fields {
                cap: true,
                ..Default::default()
            },
        ))?;
        assert!(session.policy.is_some());
        session.power = (Some(10), crate::catalog::Charge::Known(false));
        session.last_power = Some(Instant::now());
        assert!(
            matches!(session.tick(),Some(Reply::Tick(_,_,Some(PollingReading::Live(rate)),_)) if rate.hz==125)
        );
        assert_eq!(writes.borrow().as_slice(), [[0, 0x40]]);
        writes.borrow_mut().clear();
        session.power = (Some(80), crate::catalog::Charge::Known(false));
        Ok(Self {
            session,
            fault,
            writes,
            key,
        })
    }
    fn reselect(&mut self) -> Result<profiles::Switched> {
        self.session.switch_profile(profiles::Switch {
            overlay: None,
            pid: DOCK,
            target: self.key.clone(),
            from: Some(self.key.clone()),
            mouse: true,
            temporary: false,
            resume_only: true,
            rule: Some(Box::new(Profile {
                hz: 1000,
                ..Default::default()
            })),
        })
    }
}

#[test]
fn matching_names_do_not_authorize_a_rule_for_an_erased_profile() -> Result<()> {
    for blank in [0, u8::MAX] {
        let mut link = two_slot_mouse(Rc::new(Cell::new(2)), false);
        link.io = Box::new(Port {
            base: link.io,
            fault: Rc::new(Cell::new(Fault::EmptyBank(blank))),
            snapshot: false,
            read_rate: false,
        });
        let (mut session, writes) = recording_session(link);
        assert_eq!(
            session.observed_key.as_ref().unwrap().identity,
            Some([blank; 16])
        );
        let profile = Profile {
            low: 25,
            eco: true,
            eco_hz: 125,
            hz: 1000,
            ..Default::default()
        };
        assert!(
            session
                .dispatch(Job::Edit(
                    DOCK,
                    EditTarget::Live(session.observed_key.clone().unwrap()),
                    Area::Power,
                    Box::new(profile),
                    Fields {
                        cap: true,
                        ..Default::default()
                    }
                ))
                .is_err()
        );
        assert!(session.policy.is_none());
        assert!(writes.borrow().is_empty());
    }
    Ok(())
}

#[test]
fn failed_same_slot_preparation_keeps_only_the_original_recovery() -> Result<()> {
    for fault in [
        Fault::Snapshot,
        Fault::Profile,
        Fault::Mode,
        Fault::Rate,
        Fault::ChangedRate,
    ] {
        let mut active = Active::with_override()?;
        active.fault.set(fault);
        assert!(active.reselect().is_err(), "{fault:?}");
        assert!(active.writes.borrow().is_empty());
        assert!(active.session.policy.is_some(), "{fault:?}");
        active.fault.set(Fault::None);
        active.session.restore_rate()?;
        assert_eq!(active.writes.borrow().as_slice(), [[0, 0x40]]);
        assert_eq!(active.session.link.as_mut().unwrap().polling()?.hz, 1000);
    }
    Ok(())
}

#[test]
fn a_same_number_replacement_or_mode_change_gets_no_tick_or_exit_write() -> Result<()> {
    for fault in [Fault::Replaced, Fault::Driver] {
        for quit in [false, true] {
            let mut active = Active::with_override()?;
            active.fault.set(fault);
            if quit {
                assert!(active.session.restore_rate().is_err());
            } else {
                assert!(matches!(active.session.tick(), Some(Reply::RateStopped(_))));
            }
            assert!(active.session.policy.is_none());
            assert!(active.writes.borrow().is_empty());
        }
    }
    Ok(())
}

#[test]
fn lost_or_misdirected_rate_confirmation_never_rearms_the_old_rule() -> Result<()> {
    for fault in [Fault::NoAck, Fault::ReplacedAfterSet] {
        let mut active = Active::with_override()?;
        active.fault.set(fault);
        match active.reselect() {
            Ok(selected) => assert!(selected.warning.is_some()),
            Err(e) => assert_eq!(fault, Fault::ReplacedAfterSet, "{e:#}"),
        }
        assert!(active.session.policy.is_none());
        active.session.restore_rate()?;
        assert_eq!(active.writes.borrow().as_slice(), [[0, 0x40]]);
    }
    Ok(())
}

#[test]
fn a_refresh_cannot_attach_the_previous_rate_rule_to_a_replaced_mouse_bank() -> Result<()> {
    for fault in [Fault::Replaced, Fault::Profile] {
        let mut a = Active::with_override()?;
        a.fault.set(fault);
        // The active number did not change. An ordinary key scan already
        // reads the profile header along with the rest of its snapshot.
        let result = a.session.dispatch(Job::ReadKeys(DOCK, BTreeMap::new()));
        assert!(result.is_err(), "{fault:?} was reported as a valid panel");
        assert!(a.session.observed_slot.is_none() && a.session.observed_key.is_none());
        assert!(a.session.policy.is_none() && a.session.local_profile.is_none());
        a.fault.set(Fault::Replaced);
        let Some(Reply::SlotChanged(next)) = a.session.tick() else {
            panic!("expected a fresh view of the replaced bank");
        };
        assert_eq!(next.slot, 2);
        assert_ne!(next.active_key().unwrap(), a.key);
        assert!(a.writes.borrow().is_empty());
    }
    Ok(())
}

#[test]
fn a_game_switch_needs_two_identifiable_banks_before_any_slot_write() -> Result<()> {
    use crate::simulation::with_control_links;
    for pid in [DOCK, 0x00a7, 0x028d] {
        for blank in [0, u8::MAX] {
            for (source, target) in [(2, 1), (1, 2)] {
                let active = Rc::new(Cell::new(source));
                let writes = Writes::default();
                let link = || Link {
                    pid,
                    io: Box::new(RecordWrites(
                        Box::new(Port {
                            base: two_slot_mouse(active.clone(), false).io,
                            fault: Rc::new(Cell::new(Fault::EmptyBank(blank))),
                            snapshot: false,
                            read_rate: false,
                        }),
                        writes.clone(),
                    )),
                };
                let mouse = pid == DOCK;
                let mut worker = Session {
                    link: mouse.then(link),
                    observed_slot: Some(source),
                    ..Default::default()
                };
                let slots = with_control_links((!mouse).then(link).into_iter().collect(), || {
                    worker.read_slots(pid)
                })?;
                assert_eq!(slots[1].identity, Some([blank; 16]));
                // A legacy link might store only a number and label. The
                // active key may not have reached the UI before dispatch.
                let mut ticket = profiles::Switch {
                    overlay: None,
                    pid,
                    mouse,
                    target: slots[target - 1].clone(),
                    from: None,
                    rule: None,
                    temporary: true,
                    resume_only: false,
                };
                ticket.target.identity = None;
                let mut switch = |request, opens| {
                    let links = (0..if mouse { 0 } else { opens }).map(|_| link());
                    with_control_links(links.collect(), || worker.switch_profile(request))
                };
                let result = switch(ticket.clone(), 1);
                assert!(
                    writes.borrow().is_empty(),
                    "{pid:04x} {source} → {target}: {:?}",
                    writes.borrow()
                );
                assert!(result.is_err());
                assert_eq!(active.get(), source);
                // A deliberate selection can still move off an erased bank.
                ticket.temporary = false;
                switch(ticket, 2)?;
                assert_eq!(usize::from(active.get()), target);
                assert_eq!(*writes.borrow(), [[5, 4]]);
            }
        }
    }
    Ok(())
}

#[test]
fn an_erased_named_bank_cannot_receive_reconnect_writes() -> Result<()> {
    for blank in [0, u8::MAX] {
        let mut link = two_slot_mouse(Rc::new(Cell::new(2)), false);
        link.io = Box::new(Port {
            base: link.io,
            fault: Rc::new(Cell::new(Fault::EmptyBank(blank))),
            snapshot: false,
            read_rate: false,
        });
        let (mut session, writes) = recording_session(link);
        let key = session.observed_key.clone().unwrap();
        assert_eq!(key.identity, Some([blank; 16]));
        let mut p = Box::<Profile>::default();
        p.maps.insert(65, Binding::new(ActionKind::Disabled));
        let buttons = session.dispatch(Job::RestoreKeys(DOCK, key.clone(), p, vec![]));
        let settings = session.dispatch(Job::Edit(
            DOCK,
            EditTarget::Stored(key),
            Area::Power,
            Box::new(Profile {
                low: 20,
                ..Default::default()
            }),
            Fields {
                low: true,
                restoring: true,
                ..Default::default()
            },
        ));
        assert!(
            writes.borrow().is_empty(),
            "unexpected reconnect writes: {:?}",
            *writes.borrow()
        );
        assert!(buttons.is_err() && settings.is_err());
    }
    Ok(())
}
