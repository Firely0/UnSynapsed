use super::*;
use crate::{
    catalog::scenes::{AmbientBatch, AmbientDisplay},
    studio::{ambient::Rate, quick::Area},
    wifi::tests::{MAC, exchange, frame, variable},
};
use std::io::{Read, Write};
use unsynapsed_engine::desktop::End;

fn request() -> Request {
    Request {
        display: AmbientDisplay::Default,
        region: [20, 10, 90, 80],
        spatial: true,
        rate: Rate::FIVE,
        tuning: Default::default(),
    }
}
use crate::wifi::room::testing::fixture;
fn dequeue(q: &Receiver<Option<Action>>) -> Box<Target> {
    let Some(Action::Screen(t)) = q.try_recv().unwrap() else {
        panic!()
    };
    t
}
fn solid(s: &mut Sampler, i: usize) -> Result<Option<Vec<Rgb>>> {
    s.sample_fixture(
        i,
        &mut AmbientBatch::solid(0, Area(request().region), [17, 49, 71]),
    )
}
fn not_ready(_: &mut Sampler, _: usize) -> Result<Option<Vec<Rgb>>> {
    panic!("sampled without a grant")
}
fn no_frame(_: &[u8]) -> Result<()> {
    panic!("sent a frame")
}

#[test]
fn every_target_must_confirm_before_the_first_sample_or_game_frame() -> Result<()> {
    let (mut a, aq) = fixture(0x317, 2);
    let (mut b, bq) = fixture(0x310, 3);
    let tickets = [a.stream_ticket().unwrap(), b.stream_ticket().unwrap()];
    start(request(), vec![(&mut a, tickets[0]), (&mut b, tickets[1])])?;
    for c in [&mut a, &mut b] {
        assert_eq!(
            c.screen(),
            Some(Status {
                request: request(),
                streaming: false,
                stopping: false
            })
        );
        assert!(c.stream_ticket().is_none() && c.game_link().is_none());
        c.waiting = false;
        assert!(!c.send(Action::Refresh));
    }
    let lease = Lease::simulated(a.options);
    let mut ta = dequeue(&aq);
    let mut tb = dequeue(&bq);
    ta.confirm(a.controls.as_ref().unwrap())?;
    ta.confirm(a.controls.as_ref().unwrap())?;
    ta.render_with(&lease, not_ready, no_frame)?;
    tb.confirm(b.controls.as_ref().unwrap())?;
    ta.render_with(&lease, |_, _| Ok(None), no_frame)?;
    assert!(!a.screen().unwrap().streaming);
    let mut sent = 0;
    // Stop a different member between the standing bars. The second packet
    // and all subsequent samples must be suppressed immediately.
    ta.render_with(&lease, solid, |bytes| {
        sent += 1;
        assert_eq!(bytes[8], 16);
        assert_eq!(bytes[14..17], [17, 49, 71]);
        b.stop();
        Ok(())
    })?;
    assert_eq!(sent, 1);
    assert!(a.screen().unwrap().stopping);
    tb.render_with(&lease, not_ready, no_frame)?;
    assert!(ta.group.sampler.lock().unwrap().is_none());
    Ok(())
}

#[test]
fn duplicate_routes_stale_tickets_and_ineligible_lights_are_never_queued() {
    let (mut a, aq) = fixture(0x30e, 4);
    let (mut b, bq) = fixture(0x30e, 5);
    let old = a.stream_ticket().unwrap();
    let next = b.stream_ticket().unwrap();
    assert!(a.send(Action::Refresh));
    assert!(matches!(aq.try_recv(), Ok(Some(Action::Refresh))));
    assert!(a.stream_ticket().is_none());
    a.waiting = false;
    assert!(start(request(), vec![(&mut a, old), (&mut b, next)]).is_err());
    let fresh = a.stream_ticket().unwrap();
    assert_ne!(fresh, old);
    let saved = b.light;
    b.light.ip = a.light.ip;
    assert!(start(request(), vec![(&mut a, fresh), (&mut b, next)]).is_err());
    b.light = saved;
    b.light.mac = a.light.mac;
    assert!(start(request(), vec![(&mut a, fresh), (&mut b, next)]).is_err());
    b.light = saved;
    for kind in [None, Some(0), Some(3)] {
        b.controls.as_mut().unwrap().kind = kind;
        assert!(b.stream_ticket().is_none());
    }
    b.controls.as_mut().unwrap().kind = Some(1);
    b.controls.as_mut().unwrap().chroma = Some(0);
    assert!(b.stream_ticket().is_none());
    assert!(start(request(), vec![(&mut a, fresh), (&mut b, next)]).is_err());
    assert!(fixture(0x30c, 6).0.stream_ticket().is_none());
    assert!(aq.try_recv().is_err() && bq.try_recv().is_err());
}

#[test]
fn screen_delivery_uses_only_physical_runs_and_keeps_the_tail_dark() -> Result<()> {
    for (pid, n) in [
        (0x30d, 80),
        (0x30e, 1),
        (0x30f, 1),
        (0x310, 48),
        (0x316, 40),
        (0x317, 60),
    ] {
        let (mut c, q) = fixture(pid, 7);
        let token = c.stream_ticket().unwrap();
        start(request(), vec![(&mut c, token)])?;
        let mut target = dequeue(&q);
        target.confirm(c.controls.as_ref().unwrap())?;
        let mut count = 0;
        target.render_with(&Lease::simulated(c.options), solid, |b| {
            for pixel in b[14..b.len() - 2].chunks_exact(3) {
                assert_eq!(pixel, if count < n { [17, 49, 71] } else { [0; 3] });
                count += 1;
            }
            Ok(())
        })?;
        assert_eq!(count, if pid == 0x310 { 96 } else { n });
        assert!(c.screen().unwrap().streaming);
        drop(target);
        assert!(c.screen().unwrap().stopping);
    }
    Ok(())
}

#[test]
fn denial_resize_shutdown_and_lock_never_publish_a_cached_color_or_resume() -> Result<()> {
    for case in 0..5 {
        let (mut a, aq) = fixture(0x310, 2);
        let (mut b, bq) = fixture(0x316, 3);
        let tickets = [a.stream_ticket().unwrap(), b.stream_ticket().unwrap()];
        start(request(), vec![(&mut a, tickets[0]), (&mut b, tickets[1])])?;
        let lease = Lease::simulated(a.options);
        let mut ta = dequeue(&aq);
        let mut tb = dequeue(&bq);
        tb.confirm(b.controls.as_ref().unwrap())?;
        if case == 0 {
            a.controls.as_mut().unwrap().strip = Some(48);
            assert!(ta.confirm(a.controls.as_ref().unwrap()).is_err());
            drop(ta);
        } else {
            ta.confirm(a.controls.as_ref().unwrap())?;
            let result = ta.render_with(
                &lease,
                |s, i| {
                    match case {
                        1 => anyhow::bail!("display disconnected"),
                        2 => lease.interrupt(End::Inactive),
                        3 => lease.interrupt(End::Shutdown),
                        _ => b.stop(),
                    }
                    solid(s, i)
                },
                no_frame,
            );
            assert_eq!(result.is_err(), case == 1);
        }
        assert!(b.screen().unwrap().stopping);
        tb.render_with(&Lease::simulated(b.options), not_ready, no_frame)?;
    }
    Ok(())
}

#[test]
fn a_failed_queue_closes_the_whole_share_before_the_first_read() {
    let (mut a, aq) = fixture(0x30d, 2);
    let (mut b, bq) = fixture(0x30f, 3);
    let tickets = [a.stream_ticket().unwrap(), b.stream_ticket().unwrap()];
    drop(bq);
    assert!(start(request(), vec![(&mut a, tickets[0]), (&mut b, tickets[1])]).is_err());
    assert!(a.screen().unwrap().stopping);
    let target = dequeue(&aq);
    assert!(target.group.sampler.lock().unwrap().is_none());
}

#[test]
fn a_denied_screen_request_exits_through_the_verified_override_release() {
    exchange(
        false,
        |mut tcp| {
            let owner = [3, 0, 1, 1, 10, 11, 12, 13, 14, 15];
            let normal = [0, 0, 1, 1];
            let mut reply = |class, op, payload: &[u8]| {
                let packet = frame(&tcp);
                assert_eq!(packet[6..8], [class, op]);
                tcp.write_all(&variable(class, op, payload)).unwrap();
            };
            for phase in 0..3 {
                reply(18, 0x8d, &[3, 15]);
                reply(18, 0x89, &MAC);
                if phase == 0 {
                    reply(0, 0xca, &owner[4..]);
                    reply(0, 0x84, &normal);
                    reply(0, 4, &[]);
                }
                reply(0, 0x84, &owner);
            }
            reply(0, 4, &[]);
            reply(0, 0x84, &normal);
            assert_eq!(tcp.read(&mut [0]).unwrap(), 0);
        },
        |channel| {
            let (mut c, q) = fixture(0x30f, MAC[5]);
            let id = c.stream_ticket().unwrap();
            start(request(), vec![(&mut c, id)]).unwrap();
            let sink = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
            let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
            socket.connect(sink.local_addr().unwrap()).unwrap();
            let mut out = Output {
                light: c.light,
                lease: Lease::simulated(c.options),
                channel,
                socket,
                options: c.options,
                link: Arc::default(),
                suspended: None,
            };
            let result = with_override(&mut out, |out| {
                let mut player = Player::default();
                player.action(out, Action::Screen(dequeue(&q)))?;
                assert!(player.mode(out)?.is_some());
                player.confirm_controls(c.controls.as_ref().unwrap())?;
                player.render(out)
            });
            assert!(
                result
                    .unwrap_err()
                    .to_string()
                    .contains("Could not read the selected screen region")
            );
            assert!(out.channel.owner.is_none() && c.screen().unwrap().stopping);
            sink.set_nonblocking(true).unwrap();
            assert_eq!(
                sink.recv(&mut [0; 64]).unwrap_err().kind(),
                std::io::ErrorKind::WouldBlock
            );
        },
    );
}
