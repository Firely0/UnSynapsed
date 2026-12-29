use super::*;
use crate::link::Transport;
use std::{cell::RefCell, rc::Rc};

type Reports = Rc<RefCell<Vec<[u8; 90]>>>;
struct Sender(Reports, usize);
impl Transport for Sender {
    fn send(&mut self, b: &[u8; 90]) -> Result<()> {
        ensure!(self.0.borrow().len() < self.1, "Cable removed");
        self.0.borrow_mut().push(*b);
        Ok(())
    }
    fn recv(&mut self) -> Result<[u8; 90]> {
        panic!("no response for direct frames")
    }
}
fn capture(n: usize) -> (Link, Reports) {
    let rows = Reports::default();
    (
        Link {
            pid: PID,
            io: Box::new(Sender(rows.clone(), n)),
        },
        rows,
    )
}
#[test]
fn adjacent_visual_rows_share_one_packet_and_commit_follows_the_last_row() -> Result<()> {
    let (mut l, r) = capture(5);
    let mut a = Animation {
        brightness: 50,
        ..Default::default()
    };
    for i in 0..64 {
        a.frames[0].pixels[i / 8][i % 8] = [(i * 2) as u8, 245, 0];
    }
    a.show(0, &mut l)?;
    let reports = r.borrow();
    assert_eq!(reports.len(), 5);
    for (i, b) in reports.iter().enumerate() {
        assert_eq!(b[1], 0x3f);
        assert_eq!(b[88], b[2..88].iter().fold(0, |x, y| x ^ y));
        assert_eq!(b[89], 0);
        if i == 4 {
            assert_eq!(b[5..11], [12, 15, 2, 0, 0, 8]);
            assert_eq!(b[11..88], [0; 77]);
        } else {
            assert_eq!(b[5..13], [53, 15, 3, 0, 0, i as u8, 0, 15]);
            for j in 0..16 {
                assert_eq!(b[13 + j * 3..16 + j * 3], [(16 * i + j) as u8, 123, 0]);
            }
        }
    }
    Ok(())
}
#[test]
fn playback_stops_on_failure_and_an_incomplete_picture_never_activates() -> Result<()> {
    let (mut link, rows) = capture(7);
    link.pid += 1;
    let mut clip = Animation::default();
    assert!(clip.show(0, &mut link).is_err());
    link.pid = PID;
    clip.frames.push(Frame::default());
    let mut screen = Display::default();
    assert!(screen.start(clip, link, Instant::now)?);
    let due = screen.deadline().unwrap();
    screen.tick(due - Duration::from_millis(1))?;
    assert_eq!(rows.borrow().len(), 5);
    assert!(screen.tick(due).is_err());
    assert!(screen.deadline().is_none());
    assert_eq!(rows.borrow().len(), 7);
    assert_eq!(rows.borrow().last().unwrap()[7], 3);
    screen.tick(due + Duration::from_secs(30))?;
    Ok(())
}
// Script both ends of the initial transfer. The fake transport still
// waits between rows, and a busy runner can delay any of those waits.
fn start_animation(d: &mut Display, clip: Animation, link: Link, write_ms: u64) -> Result<Instant> {
    let start = Instant::now() + Duration::from_secs(60);
    let mut times = [start, start + Duration::from_millis(write_ms)].into_iter();
    assert!(d.start(clip, link, || times.next().unwrap())?);
    Ok(start)
}

#[test]
fn game_columns_only_during_a_granted_stream_and_resume_the_clip() -> Result<()> {
    use crate::chroma::testing::{registration, send, with_server};
    use serde_json::{Value, json};

    let (link, rows) = capture(30);
    let mut clip = Animation {
        brightness: 50,
        ..Default::default()
    };
    clip.frames.push(Frame {
        pixels: [[[246, 88, 2]; 8]; 8],
        ..Default::default()
    });
    let mut d = Display::default();
    assert!(d.grant().upgrade().is_none());
    start_animation(&mut d, clip, link, 21)?;
    let grant = d.grant();
    with_server(|feed, discovery| {
        let response = send(
            discovery,
            "POST",
            "/razer/chromasdk",
            &registration("Test", "game"),
        );
        let port = response["sessionid"].as_u64().unwrap() as u16;
        let put = || {
            assert_eq!(
                send(
                    port,
                    "PUT",
                    "/chromasdk/chromalink",
                    &json!({
                        "effect":"CHROMA_CUSTOM","param":[0x00002a,0x008000,0,0x640000,0x060606]
                    })
                )["result"],
                0
            )
        };
        put();
        let first = d.deadline().unwrap();
        d.tick(first).unwrap();
        assert!(!d.showing_game());
        let normal = rows.borrow()[5];
        assert_eq!(normal[13..16], [123, 44, 1]);
        grant.upgrade().unwrap().follow(Some(feed));
        assert_eq!(d.deadline(), Some(first + SAMPLE));
        d.tick(first + SAMPLE).unwrap();
        assert!(d.showing_game());
        let expected = [[0, 64, 0], [21, 0, 0], [0, 0, 50], [3, 3, 3]];
        for report in &rows.borrow()[10..14] {
            for i in 0..16 {
                assert_eq!(report[13 + i * 3..16 + i * 3], expected[(i % 8) / 2]);
            }
        }
        // Repeated samples of a static game do not consume HID traffic.
        d.tick(first + 2 * SAMPLE).unwrap();
        assert_eq!(rows.borrow().len(), 15);
        grant.upgrade().unwrap().follow(None);
        d.tick(first + 3 * SAMPLE).unwrap();
        assert_eq!(rows.borrow()[15], normal);
        grant.upgrade().unwrap().follow(Some(feed));
        d.tick(first + 4 * SAMPLE).unwrap();
        assert!(d.showing_game());
        assert_eq!(rows.borrow().len(), 25);
        assert_eq!(
            send(port, "DELETE", "/chromasdk", &Value::Null)["result"],
            0
        );
    });
    // Stopping between polls restores the local frame now in the loop.
    d.stop()?;
    assert_eq!(rows.borrow()[25], rows.borrow()[0]);
    assert!(grant.upgrade().is_none());
    assert!(d.deadline().is_none());
    Ok(())
}

#[test]
fn emote_checking_an_idle_link_does_not_skip_short_local_frames() -> Result<()> {
    use crate::chroma::testing::with_server;
    let (link, rows) = capture(15);
    let mut d = Display::default();
    let clip = Animation {
        frames: vec![
            Frame {
                ms: 75,
                ..Default::default()
            };
            2
        ],
        brightness: 100,
    };
    let start = start_animation(&mut d, clip, link, 21)?;
    with_server(|feed, _| {
        d.grant().upgrade().unwrap().follow(Some(feed));
        let poll = d.deadline().unwrap();
        assert_eq!(poll, start + SAMPLE);
        d.tick(poll).unwrap();
        assert_eq!(rows.borrow().len(), 5);
        assert_eq!(d.deadline(), Some(start + Duration::from_millis(75)));
        d.tick(poll + Duration::from_millis(25)).unwrap();
        assert_eq!(rows.borrow().len(), 10);
        d.tick(poll + Duration::from_millis(100)).unwrap();
        assert_eq!(rows.borrow().len(), 15);
    });
    assert!(d.set(None)?.upgrade().is_none());
    assert!(d.deadline().is_none());
    Ok(())
}

#[test]
fn emote_following_a_game_respects_the_end_of_a_slow_first_transfer() -> Result<()> {
    let (link, rows) = capture(10);
    let mut d = Display::default();
    let clip = Animation {
        frames: vec![
            Frame {
                ms: 75,
                ..Default::default()
            };
            2
        ],
        brightness: 100,
    };
    let start = start_animation(&mut d, clip, link, 92)?;
    crate::chroma::testing::with_server(|feed, _| {
        d.grant().upgrade().unwrap().follow(Some(feed));
        let ready = start + Duration::from_millis(97);
        assert_eq!(d.deadline(), Some(ready));
        d.tick(ready - Duration::from_millis(1)).unwrap();
        assert_eq!(rows.borrow().len(), 5);
        d.tick(ready).unwrap();
        assert_eq!(rows.borrow().len(), 10);
        assert_eq!(d.deadline(), Some(ready + SAMPLE));
    });
    d.stop()
}
#[test]
fn png_gif_profile_roundtrips_and_export_is_non_destructive() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut clip = Animation::default();
    clip.frames[0].pixels[0][7] = [14, 174, 255];
    let first = clip.export(tmp.path())?;
    let copy = clip.export(tmp.path())?;
    assert_ne!(first, copy);
    assert_eq!(Animation::open(&first)?, clip);
    clip.frames.push(Frame {
        ms: 380,
        ..Default::default()
    });
    let file = clip.export(tmp.path())?;
    assert_eq!(Animation::open(&file)?, clip);
    let saved = serde_json::to_vec(&clip)?;
    assert_eq!(clip, serde_json::from_slice::<Animation>(&saved)?);
    assert!(clip.validate(0x50).is_err());
    clip.frames[1].ms = 0;
    assert!(clip.validate(PID).is_err());
    clip.frames.clear();
    assert!(clip.validate(PID).is_err());
    assert!(clip.export(tmp.path()).is_err());
    Ok(())
}

#[test]
fn lighting_handoff_prevents_activating_an_incomplete_or_uncommitted_picture() {
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };
    struct Handoff(Reports, Arc<AtomicBool>, usize);
    impl Transport for Handoff {
        fn send(&mut self, data: &[u8; 90]) -> Result<()> {
            self.0.borrow_mut().push(*data);
            if self.0.borrow().len() == self.2 {
                self.1.store(true, Ordering::Release);
            }
            Ok(())
        }
        fn recv(&mut self) -> Result<[u8; 90]> {
            unreachable!()
        }
    }
    for after in [1, 4, 6, 9] {
        let reports = Reports::default();
        let blocked = Arc::<AtomicBool>::default();
        let link = Link {
            pid: PID,
            io: Box::new(Handoff(reports.clone(), blocked.clone(), after)),
        };
        let mut clip = Animation::default();
        clip.frames.push(Frame::default());
        let mut screen = Display::default();
        let result = crate::catalog::scenes::with_management(&blocked, || {
            screen.start(clip, link, Instant::now)?;
            screen.tick(screen.deadline().unwrap())
        });
        assert_eq!(reports.borrow().len(), after);
        assert!(result.is_err() && screen.deadline().is_none());
    }
}
