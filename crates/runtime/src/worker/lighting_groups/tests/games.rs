//! Verify handoff and normal release on the shared mouse/dock link.
use super::*;
use crate::{
    chroma::{Kind, fixture},
    link::Transport,
    live_effects::LiveEffects,
};
use std::{cell::Cell, rc::Rc};

struct Wire(Box<dyn Transport>, Rc<Cell<usize>>);
impl Transport for Wire {
    fn send(&mut self, packet: &[u8; 90]) -> Result<()> {
        if packet[7] < 128 {
            self.1.set(self.1.get() + 1);
        }
        self.0.send(packet)
    }
    fn recv(&mut self) -> Result<[u8; 90]> {
        self.0.recv()
    }
}

fn active() -> Result<(Session, Rc<Cell<usize>>)> {
    let writes = Rc::new(Cell::new(0));
    let mut link = LiveEffects::lit_mock()?;
    link.io = Box::new(Wire(link.io, writes.clone()));
    let mut s = Session {
        link: Some(link),
        usb: vec![DOCK],
        arrivals: [(DOCK, Unit::new(DOCK, b"dock", 1))].into(),
        observed_slot: Some(1),
        ..Default::default()
    };
    s.reconcile_device_lighting();
    let link = s.link.as_mut().unwrap();
    for (out, target, kind) in [
        (Output::Mouse, Target::Mouse, Kind::Mouse),
        (Output::Dock, Target::Dock, Kind::Link),
    ] {
        let p = fixture(
            kind,
            serde_json::json!({"effect":"CHROMA_STATIC","param":{"color":0x123456}}),
        );
        s.live
            .game(link, target, 1, &p, s.games.begin(out, DOCK, p.owner))?;
    }
    s.live.tick(link, None, &s.lighting)?;
    assert!(writes.get() >= 2 && !s.live.has_ambient());
    writes.set(0);
    Ok((s, writes))
}

#[test]
fn normal_stop_restores_both_targets_and_a_lost_route_restores_neither() -> Result<()> {
    scenes::with_device_lighting(Default::default(), || -> Result<()> {
        for keep in [false, true] {
            let (mut s, writes) = active()?;
            s.retain_lighting(if keep { &[DOCK] } else { &[] });
            assert_eq!(s.live.has_sessions(), keep);
            s.pause_games()?;
            assert_eq!(writes.get() > 0, keep);
            for id in [DOCK_ZONE, route(DOCK).model.zones[0].0] {
                let (light, _) = s.link.as_mut().unwrap().read_light_raw(id, 0)?;
                assert_eq!(light.rgb, if keep { [4, 5, 6] } else { [0x56, 0x34, 0x12] });
            }
        }
        Ok(())
    })
}

#[test]
fn device_opt_out_applies_only_to_the_selected_physical_connection() -> Result<()> {
    for excluded in [DOCK, WIRED] {
        let policy = scenes::DeviceLighting::default();
        scenes::with_device_lighting(policy.clone(), || -> Result<()> {
            let (mut s, writes) = active()?;
            s.usb.push(WIRED);
            s.arrivals.insert(WIRED, Unit::new(WIRED, b"cable", 1));
            policy
                .update(&[s.arrivals[&excluded].folder()].into())
                .unwrap();
            s.reconcile_device_lighting();
            for pid in [WIRED, DOCK] {
                assert_eq!(s.device_lighting_allowed(pid), pid != excluded);
            }
            assert_eq!(s.live.has_sessions(), excluded != DOCK);
            s.pause_games()?;
            assert_eq!(writes.get() > 0, excluded != DOCK);
            Ok(())
        })?;
    }
    Ok(())
}

#[test]
fn a_replaced_arrival_cannot_receive_a_frame_or_rollback() -> Result<()> {
    scenes::with_device_lighting(Default::default(), || -> Result<()> {
        for tick in [false, true] {
            let (mut s, writes) = active()?;
            s.arrivals.insert(DOCK, Unit::new(DOCK, b"dock", 2));
            s.reconcile_device_lighting();
            if tick {
                assert!(
                    s.live
                        .tick(s.link.as_mut().unwrap(), None, &s.lighting)
                        .is_err()
                );
            }
            let error = s.pause_games().unwrap_err();
            assert!(error.to_string().contains("Lighting connection changed"));
            assert!(!s.games.active());
            s.pause_games()?;
            assert_eq!(writes.get(), 0);
            assert!(!s.live.has_sessions());
        }
        Ok(())
    })
}

#[cfg(windows)]
#[test]
fn committed_shutdown_restores_only_current_local_claims_and_retires_the_worker() -> Result<()> {
    for change in [
        "none",
        "arrival",
        "owner",
        "paired",
        "disabled",
        "revoked",
        "pairing or suspended",
        "timeout",
    ] {
        let policy = scenes::DeviceLighting::default();
        scenes::with_device_lighting(policy.clone(), || -> Result<()> {
            let (mut s, writes) = active()?;
            let mut deadline = Instant::now() + Duration::from_secs(10);
            match change {
                "arrival" => {
                    s.arrivals.insert(DOCK, Unit::new(DOCK, b"dock", 2));
                    s.reconcile_device_lighting();
                }
                "owner" | "paired" => {
                    let pid = if change == "owner" { DOCK } else { DONGLE };
                    s.owners.insert(pid, Owner::Windows);
                }
                "disabled" => {
                    policy.update(&[s.arrivals[&DOCK].folder()].into()).unwrap();
                }
                "revoked" => s.lighting_revoked.store(true, Ordering::Release),
                "timeout" => deadline = Instant::now(),
                _ => (),
            }
            let result =
                s.end_session_lighting(deadline, change == "pairing or suspended", &|_| ());
            if matches!(
                change,
                "timeout" | "arrival" | "pairing or suspended" | "revoked"
            ) {
                assert!(result.is_err(), "{change}");
            } else {
                result?;
            }
            assert_eq!(writes.get() != 0, change == "none", "{change}");
            for id in [DOCK_ZONE, route(DOCK).model.zones[0].0] {
                let (light, _) = s.link.as_mut().unwrap().read_light_raw(id, 0)?;
                assert_eq!(
                    light.rgb,
                    if change == "none" {
                        [4, 5, 6]
                    } else {
                        [0x56, 0x34, 0x12]
                    }
                );
            }
            assert!(s.lighting_disabled && !s.live.has_sessions() && !s.games.active());
            assert!(s.reset_lighting.is_empty());
            let pending = Arc::default();
            s.replace_lighting_permission(Arc::clone(&pending));
            assert!(pending.load(Ordering::Acquire) && s.lighting_disabled);
            assert!(s.lighting_request(|_| Ok(())).is_err());
            let reset = LightingRelease::Reset(DOCK, s.arrivals[&DOCK]);
            assert!(s.release_local_lighting(&reset, deadline, false).is_err());
            assert!(s.reset_lighting.is_empty());
            Ok(())
        })?;
    }
    Ok(())
}

#[cfg(windows)]
#[test]
fn losing_either_dedicated_owner_drops_the_shared_claim_without_a_restore() -> Result<()> {
    scenes::with_device_lighting(Default::default(), || -> Result<()> {
        for pid in [DOCK, DONGLE] {
            let (mut s, writes) = active()?;
            s.record_handoff(pid, &Ok(Owner::Windows));
            assert!(
                s.require_lighting_route(DOCK, route(DOCK).paired())
                    .is_err()
            );
            assert!(s.require_lighting_route(WIRED, None).is_ok());
            assert!(!s.live.has_sessions());
            s.pause_games()?;
            assert_eq!(writes.get(), 0);
        }
        Ok(())
    })
}

#[cfg(windows)]
#[test]
fn blocking_one_receiver_child_keeps_the_other_until_the_master_changes() {
    let (keyboard, mouse) = (0x025c, 0x00a8);
    let ids = [DOCK, keyboard, mouse, WIRED];
    let mut s = Session {
        radios: [(keyboard, DOCK), (mouse, DOCK)].into(),
        ..Default::default()
    };
    let blocked = [(keyboard, Owner::Windows)].into();
    assert_eq!(s.update_owners(&ids, blocked), [DOCK, mouse, WIRED]);
    assert!(s.require_lighting_route(mouse, None).is_ok());
    let blocked = [(DOCK, Owner::Windows), (keyboard, Owner::App)].into();
    assert_eq!(s.update_owners(&ids, blocked), [WIRED]);
    assert!(s.require_lighting_route(mouse, None).is_err());
}
