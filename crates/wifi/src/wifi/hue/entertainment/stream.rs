use super::{Area, Bridge};
use crate::studio::{Timeline, layout::Layout};
use crate::wifi::{
    GameLink,
    scenes::{Show, Track},
};
use anyhow::{Context, Result, bail, ensure};
use dtls::{cipher_suite::CipherSuiteId, config::Config, conn::DTLSConn};
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU8, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use tokio::time::timeout;
use unsynapsed_engine::chroma::Frame;
use zeroize::Zeroizing;

fn config(app: &str, client: Arc<Zeroizing<[u8; 16]>>) -> Config {
    Config {
        psk: Some(Arc::new(move |_| {
            let value = client.as_slice().to_vec();
            Box::pin(async move { Ok(value) })
        })),
        psk_identity_hint: Some(app.as_bytes().to_vec()),
        cipher_suites: vec![CipherSuiteId::Tls_Psk_With_Aes_128_Gcm_Sha256],
        ..Default::default()
    }
}

#[derive(Default)]
struct State {
    stop: AtomicBool,
    active: AtomicBool,
    level: AtomicU8,
    link: GameLink,
    effect: Mutex<Option<Show>>,
    playing: Mutex<Option<Track>>,
}
pub struct Session {
    task: Option<JoinHandle<Result<()>>>,
    state: Arc<State>,
}
impl Session {
    pub fn begin(b: Bridge, area: Area, show: Show, level: u8) -> Result<Self> {
        ensure!(
            level <= 100 && show.fits(None) && Area::supports(show.timeline()),
            "Choose a compatible Hue scene"
        );
        ensure!(
            b.can_stream(),
            "Pair this bridge again to enable Entertainment"
        );
        area.available(&area)?;
        show.check_meter()?;
        let state = Arc::new(State {
            level: level.into(),
            ..Default::default()
        });
        let s = state.clone();
        let task = thread::Builder::new()
            .name("Hue area".into())
            .spawn(move || run(&b, &area, show, s))?;
        Ok(Self {
            task: Some(task),
            state,
        })
    }
    pub fn active(&self) -> bool {
        self.state.active.load(Ordering::Acquire) && !self.stopping()
    }
    pub fn stopping(&self) -> bool {
        self.state.stopped()
    }
    pub fn game_link(&self) -> Option<&GameLink> {
        (self.active() && !self.stopping()).then_some(&self.state.link)
    }
    pub fn stop(&self) {
        self.state.stop.store(true, Ordering::Release);
        self.state.link.follow(None);
    }
    pub fn level(&self, value: u8) {
        self.state.level.store(value.min(100), Ordering::Relaxed);
    }
    pub fn playing(&self) -> Option<Track> {
        let playing = self.state.playing.lock().ok()?;
        if self.active() { playing.clone() } else { None }
    }
    pub fn effect(&self, show: Show) -> Result<()> {
        ensure!(
            show.fits(None) && Area::supports(show.timeline()),
            "Choose a compatible Hue scene"
        );
        ensure!(!self.stopping(), "Hue stream stopped");
        show.check_meter()?;
        *self
            .state
            .effect
            .lock()
            .map_err(|_| anyhow::anyhow!("Hue stream stopped"))? = Some(show);
        Ok(())
    }
    pub fn take_finished(slot: &mut Option<Self>) -> Option<Result<()>> {
        if !slot.as_ref()?.task.as_ref()?.is_finished() {
            return None;
        }
        let mut session = slot.take()?;
        Some(
            session
                .task
                .take()?
                .join()
                .unwrap_or_else(|_| Err(anyhow::anyhow!("Hue stream stopped unexpectedly"))),
        )
    }
}
impl Drop for Session {
    fn drop(&mut self) {
        self.stop();
    }
}
impl State {
    fn stopped(&self) -> bool {
        self.stop.load(Ordering::Acquire)
    }
}
fn run(b: &Bridge, area: &Area, show: Show, state: Arc<State>) -> Result<()> {
    if state.stopped() {
        return Ok(());
    }
    let meter = show.meter()?;
    let app = b.application()?;
    let key = b
        .client
        .as_ref()
        .context("Pair the bridge for streaming")?
        .clone();
    let socket = crate::wifi::network::hue_socket(b.ip())?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    area.available(&b.current(area)?)?;
    if state.stopped() {
        return Ok(());
    }
    show.check_meter()?;
    if state.stopped() {
        return Ok(());
    }
    let stream = || {
        runtime.block_on(async {
            if state.stopped() {
                return Ok(());
            }
            let socket = tokio::net::UdpSocket::from_std(socket)?;
            let connection = timeout(
                Duration::from_secs(6),
                DTLSConn::new(Arc::new(socket), config(&app, key), true, None),
            )
            .await
            .context("Hue did not start streaming in time")?
            .map_err(|_| {
                anyhow::anyhow!(
                    "Hue could not start an authenticated stream. Reconnect or pair again."
                )
            })?;
            let sent = play(&connection, b, area, &app, &state, show, meter).await;
            let _ = timeout(Duration::from_secs(1), connection.close()).await;
            sent
        })
    };
    let release = |confirmed| {
        state.active.store(false, Ordering::Release);
        area.release(&b.current(area)?, &app, confirmed, || {
            area.confirm_action(b.submit_action(area, false)?)
        })
    };
    after_start(area, b.submit_action(area, true), stream, release)
}

// An unsubmitted or refused Start cannot own an area, even if another
// instance uses the same application ID. A lost reply still requires a
// guarded release. Never retry Start or open DTLS on failure.
fn after_start(
    area: &Area,
    submitted: Result<impl std::io::Read + std::io::Write>,
    stream: impl FnOnce() -> Result<()>,
    release: impl FnOnce(bool) -> Result<()>,
) -> Result<()> {
    let start = area.confirm_action(submitted?);
    if start
        .as_ref()
        .is_err_and(|error| error.is::<super::super::Refused>())
    {
        return start;
    }
    let confirmed = start.is_ok();
    let outcome = start.and_then(|()| stream());
    let release = release(confirmed);
    match (outcome, release) {
        (Err(err), Err(other)) => bail!("{err:#}. {other:#}"),
        (result, other) => result.and(other),
    }
}
struct AreaWatch {
    checked: Instant,
    pending: Option<tokio::task::JoinHandle<Result<Area>>>,
}

impl AreaWatch {
    fn refresh(&mut self, bridge: &Bridge, area: &Area) {
        if self.pending.is_none() && self.checked.elapsed() >= Duration::from_secs(3) {
            let bridge = bridge.clone();
            let area = area.clone();
            self.pending = Some(tokio::task::spawn_blocking(move || bridge.current(&area)));
        }
    }

    // A completed check must take effect before the next datagram, even
    // when its result arrived during audio capture or frame rendering.
    async fn ready(&mut self, area: &Area, app: &str, state: &State) -> Result<bool> {
        if self
            .pending
            .as_ref()
            .is_some_and(tokio::task::JoinHandle::is_finished)
        {
            let current = self
                .pending
                .take()
                .unwrap()
                .await
                .context("Hue state check stopped")??;
            ensure!(
                current.owns(app) && area.same_layout(&current),
                "The active Hue controller or area has changed."
            );
            self.checked = Instant::now();
        }
        Ok(!state.stopped())
    }
}

async fn play(
    connection: &DTLSConn,
    b: &Bridge,
    area: &Area,
    app: &str,
    state: &State,
    mut show: Show,
    mut meter: Option<crate::meter::Meter>,
) -> Result<()> {
    if state.stopped() {
        return Ok(());
    }
    let current = b.current(area)?;
    ensure!(
        current.owns(app) && area.same_layout(&current),
        "The bridge did not confirm this area for UnSynapsed."
    );
    let mut watch = AreaWatch {
        checked: Instant::now(),
        pending: None,
    };
    let layout = area.layout();
    let mut packet = Vec::with_capacity(52 + 7 * area.points.len());
    let mut seq = 0u8;
    let mut start = Instant::now();
    let mut changed = true;
    let mut tick = tokio::time::interval(Duration::from_millis(40));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    while !state.stopped() {
        tick.tick().await;
        if state.stopped() {
            break;
        }
        watch.refresh(b, area);
        let queued = state
            .effect
            .lock()
            .map_err(|_| anyhow::anyhow!("Hue stream stopped"))?
            .take();
        if let Some(next) = queued {
            meter = next.meter()?;
            show = next;
            start = Instant::now();
            changed = true;
        }
        let t = show.timeline();
        let peak = meter
            .as_mut()
            .map(crate::meter::Meter::frame)
            .transpose()?
            .unwrap_or_default();
        let ms = show.time(start, Instant::now());
        let level = state.level.load(Ordering::Relaxed);
        let game = state.link.frame();
        frame(
            &mut packet,
            area,
            &layout,
            t,
            game.as_deref(),
            (ms, seq, level, peak),
        )?;
        if let Some(meter) = &meter {
            meter.check_network_frame()?;
        }
        if !watch.ready(area, app, state).await? {
            break;
        }
        let len = connection
            .write(&packet, Some(Duration::from_millis(650)))
            .await
            .map_err(|_| anyhow::anyhow!("The Hue stream was interrupted"))?;
        ensure!(len == packet.len(), "Hue frame was incomplete");
        if !watch.ready(area, app, state).await? {
            break;
        }
        if changed {
            *state
                .playing
                .lock()
                .map_err(|_| anyhow::anyhow!("Hue stream stopped"))? = show.track();
            changed = false;
        }
        state.active.store(true, Ordering::Release);
        seq = seq.wrapping_add(1);
    }
    Ok(())
}

fn frame(
    packet: &mut Vec<u8>,
    area: &Area,
    layout: &Layout,
    t: &Timeline,
    game: Option<&Frame>,
    (ms, seq, level, peak): (u32, u8, u8, impl Into<crate::meter::Signal> + Copy),
) -> Result<()> {
    packet.clear();
    packet.extend_from_slice(b"HueStream");
    packet.extend_from_slice(&[2, 0, seq, 0, 0, 0, 0]);
    packet.extend_from_slice(area.id.as_bytes());
    for (index, cell) in layout.cells.iter().enumerate() {
        let color = match game {
            Some(frame) => frame.cell(layout, cell, index),
            None => t.pixel(ms, 0, layout, cell, peak)?,
        };
        packet.push(cell.id as u8);
        for c in color {
            let scaled =
                (u32::from(c) * 257 * u32::from(level) * u32::from(t.level) + 5000) / 10000;
            packet.extend_from_slice(&(scaled as u16).to_be_bytes());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::{Resource, area};
    use super::*;
    use crate::studio::{Kind, Layer};
    const AREA_ID: &str = "1d6bfe4d-2100-4aaa-b3fe-fab000000003";
    const APP_ID: &str = "c23000d3-120b-4fd1-8dbc-2aa000000010";

    fn room() -> Resource {
        serde_json::from_value(serde_json::json!({
            "id":AREA_ID, "metadata":{"name":"Office"},
            "type":"entertainment_configuration","status":"inactive",
            "channels":[{"channel_id":11,"position":{"x":0.0,"y":1.0,"z":0.0}},
                        {"channel_id":3,"position":{"x":-1.0,"y":-1.0}}]
        }))
        .unwrap()
    }
    #[test]
    fn check_owner_geometry_and_identity_before_control() {
        let a = area(room(), [1; 32]).unwrap();
        assert_eq!(a.points, [(3, [0, 4096]), (11, [2048, 0])]);
        a.available(&a).unwrap();
        assert!(a.available(&area(room(), [2; 32]).unwrap()).is_err());
        let mut b = room();
        b.channels[1].position.x = 0.75;
        assert!(a.available(&area(b, [1; 32]).unwrap()).is_err());
        let mut c = room();
        c.status = "active".into();
        c.active_streamer = Some(super::super::Changed {
            rid: APP_ID.into(),
            rtype: "auth_v1".into(),
        });
        let c = area(c, [1; 32]).unwrap();
        assert!(a.available(&c).is_err());
        assert!(c.owns(APP_ID) && !c.owns(AREA_ID) && !a.owns(APP_ID));
        let mut d = room();
        d.channels[0].channel_id = 3;
        assert!(area(d, [1; 32]).is_err());
        let mut e = room();
        e.channels[0].position.z = 1.2;
        assert!(area(e, [1; 32]).is_err());
    }

    #[test]
    fn only_a_submitted_and_possibly_accepted_start_checks_for_release() -> Result<()> {
        use std::io::Cursor;
        let selected = area(room(), [1; 32])?;
        let response = |body: &str| {
            format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            )
        };
        let success = response(&format!(
            r#"{{"errors":[],"data":[{{"rid":"{AREA_ID}","rtype":"entertainment_configuration"}}]}}"#
        ));
        for (wire, release) in [
            (None, None),
            (Some("HTTP/1.1 403 Forbidden\r\n\r\n".into()), None),
            (Some("HTTP/1.1 409 Conflict\r\n\r\n".into()), None),
            (Some(response(r#"{"errors":[{}],"data":[]}"#)), None),
            (Some(String::new()), Some(false)),
            (Some(response("{")), Some(false)),
            (Some(success), Some(true)),
        ] {
            let submitted = wire
                .map(|s| Cursor::new(s.into_bytes()))
                .context("Start was not sent");
            let mut streamed = false;
            let mut released = None;
            let result = after_start(
                &selected,
                submitted,
                || {
                    streamed = true;
                    Ok(())
                },
                |confirmed| {
                    released = Some(confirmed);
                    Ok(())
                },
            );
            assert_eq!(streamed, release == Some(true));
            assert_eq!(result.is_ok(), streamed);
            assert_eq!(released, release);
        }
        Ok(())
    }

    #[test]
    fn lost_start_acknowledgement_only_releases_the_same_area_and_owner() -> Result<()> {
        let selected = area(room(), [1; 32])?;
        let no_stop = || panic!("unexpected Stop");
        selected.release(&selected, APP_ID, false, no_stop)?;
        let mut fresh = selected.clone();
        fresh.busy = true;
        assert!(selected.release(&fresh, APP_ID, false, no_stop).is_err());
        fresh.owner = Some(AREA_ID.into());
        assert!(selected.release(&fresh, APP_ID, false, no_stop).is_err());
        fresh.owner = Some(APP_ID.into());
        let mut stops = 0;
        selected.release(&fresh, APP_ID, false, || {
            stops += 1;
            Ok(())
        })?;
        assert_eq!(stops, 1);
        fresh.points.clear();
        assert!(selected.release(&fresh, APP_ID, false, no_stop).is_err());
        // A confirmed stream can still release its own area after a layout
        // change, and a lost Stop must remain visible to the caller.
        let error = selected
            .release(&fresh, APP_ID, true, || bail!("lost Stop"))
            .unwrap_err();
        assert_eq!(error.to_string(), "The Hue Bridge did not confirm Stop");
        Ok(())
    }

    #[test]
    fn spectrum_follows_entertainment_positions_and_keeps_channel_ids() -> Result<()> {
        use crate::meter::{Mode, Signal};
        let a = area(room(), [1; 32])?;
        let t = Timeline {
            level: 100,
            layers: vec![Layer::new(Kind::Audio, 4000)],
            ..Default::default()
        };
        let mut packet = vec![];
        for low in [true, false] {
            let bars = std::array::from_fn(|i| if (i < 8) == low { 60 } else { 0 });
            let signal = Signal::synthetic(Mode::Spectrum, 1., bars);
            frame(&mut packet, &a, &a.layout(), &t, None, (0, 0, 100, signal))?;
            assert_eq!(packet.len(), 66);
            assert_eq!((packet[52], packet[59]), (3, 11));
            assert_eq!(packet[53..59] != [0; 6], low);
            assert_eq!(packet[60..66] == [0; 6], low);
        }
        Ok(())
    }

    #[test]
    fn room_scene_honors_masks_channels_geometry_and_both_brightness_controls() {
        let a = area(room(), [1; 32]).unwrap();
        let mut t = Timeline {
            layers: vec![Layer::new(Kind::Wave, 4000)],
            level: 50,
            ..Default::default()
        };
        assert!(Area::supports(&t));
        let mut packet = vec![99; 300];
        frame(&mut packet, &a, &a.layout(), &t, None, (950, 255, 50, 0.)).unwrap();
        assert_eq!(&packet[..16], b"HueStream\x02\x00\xff\x00\x00\x00\x00");
        assert_eq!(&packet[16..52], AREA_ID.as_bytes());
        assert_eq!(packet.len(), 66);
        assert_eq!((packet[52], packet[59]), (3, 11));
        assert_ne!(packet[53..59], packet[60..66]);
        t.layers[0].kind = Kind::Static;
        t.layers[0].stops =
            std::collections::BTreeMap::from([(0, [255, 0, 0]), (1000, [255, 0, 0])]);
        frame(&mut packet, &a, &a.layout(), &t, None, (0, 0, 50, 0.)).unwrap();
        assert_eq!(
            &packet[52..],
            &[3, 64, 0, 0, 0, 0, 0, 11, 64, 0, 0, 0, 0, 0]
        );
        t.layers[0].mask.insert(1);
        assert!(!Area::supports(&t));
        t.layers[0].mask.clear();
        t.layers[0].kind = Kind::Battery;
        assert!(!Area::supports(&t));
    }

    #[test]
    fn a_ready_area_check_or_stop_cancels_the_frame_before_send_and_publish() -> Result<()> {
        let rt = tokio::runtime::Builder::new_current_thread().build()?;
        rt.block_on(async {
            let state = State::default();
            let selected = area(room(), [1; 32])?;
            let active = Area {
                owner: Some(APP_ID.into()),
                busy: true,
                ..selected.clone()
            };
            let mut watch = AreaWatch {
                checked: Instant::now(),
                pending: None,
            };
            for case in 0..4 {
                let mut current = active.clone();
                match case {
                    1 => current.owner = Some(AREA_ID.into()),
                    2 => current.points[0].1[0] += 1,
                    3 => state.stop.store(true, Ordering::Release),
                    _ => {}
                }
                let next = tokio::spawn(async move { Ok(current) });
                while !next.is_finished() {
                    tokio::task::yield_now().await;
                }
                watch.pending = Some(next);
                let ready = watch.ready(&selected, APP_ID, &state).await;
                match case {
                    0 => assert!(ready?),
                    3 => assert!(!ready?),
                    _ => assert!(ready.is_err()),
                }
                assert!(watch.pending.is_none());
            }
            Ok(())
        })
    }

    #[test]
    fn an_area_can_grant_link_only_while_live_and_releases_it_on_stop() {
        use unsynapsed_engine::chroma::testing::{send, with_server};
        let session = Session {
            task: None,
            state: Arc::new(State {
                level: 100.into(),
                ..Default::default()
            }),
        };
        assert!(session.game_link().is_none());
        with_server(|feed, port| {
            send(port, "GET", "/razer/chromasdk", &serde_json::Value::Null);
            session.state.active.store(true, Ordering::Release);
            let grant = session.game_link().unwrap();
            assert!(!grant.enabled());
            grant.follow(Some(feed));
            assert!(grant.enabled());
            session.stop();
            assert!(!session.active() && session.playing().is_none());
            assert!(!grant.enabled() && session.game_link().is_none());
        });
    }

    #[test]
    fn game_link_uses_area_positions_and_preserves_the_fallback_and_dimmers() {
        let a = area(room(), [1; 32]).unwrap();
        let t = Timeline {
            level: 50,
            ..Default::default()
        };
        let game = unsynapsed_engine::chroma::fixture(
            unsynapsed_engine::chroma::Kind::Link,
            serde_json::json!({"effect":"CHROMA_CUSTOM","param":[255,0x00ff00,0,0xff0000,0]}),
        );
        let mut packet = Vec::new();
        let sample = (120, 8, 50, 0.);
        frame(&mut packet, &a, &a.layout(), &t, None, sample).unwrap();
        let fallback = packet.clone();
        frame(&mut packet, &a, &a.layout(), &t, Some(&game.frame), sample).unwrap();
        assert_eq!(&packet[..52], &fallback[..52]);
        assert_eq!(
            &packet[52..],
            &[3, 0, 0, 64, 0, 0, 0, 11, 0, 0, 0, 0, 64, 0]
        );
        frame(&mut packet, &a, &a.layout(), &t, None, sample).unwrap();
        assert_eq!(packet, fallback);
    }

    #[test]
    fn authenticated_hue_frames_on_loopback() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            timeout(Duration::from_secs(10), async {
                let udp = || tokio::net::UdpSocket::bind("127.0.0.1:0");
                let (s, c) = (udp().await?, udp().await?);
                s.connect(c.local_addr()?).await?;
                c.connect(s.local_addr()?).await?;
                let key = Arc::new(Zeroizing::new([22; 16]));
                let server = config("bridge", key.clone());
                let listener = tokio::spawn(async move {
                    let conn = DTLSConn::new(Arc::new(s), server, false, None).await?;
                    let mut data = vec![0; 256];
                    let n = conn.read(&mut data, None).await?;
                    data.truncate(n);
                    Ok::<_, anyhow::Error>((data, conn.connection_state().await.identity_hint))
                });
                let client = DTLSConn::new(Arc::new(c), config(APP_ID, key), true, None).await?;
                let a = area(room(), [1; 32])?;
                let mut packet = vec![];
                frame(
                    &mut packet,
                    &a,
                    &a.layout(),
                    &Timeline::default(),
                    None,
                    (1, 2, 3, 0.),
                )?;
                client.write(&packet, None).await?;
                let (got, identity) = listener.await??;
                assert_eq!(identity, APP_ID.as_bytes());
                assert_eq!(got, packet);
                Ok::<_, anyhow::Error>(())
            })
            .await
            .unwrap()
            .unwrap();
        });
    }
}
