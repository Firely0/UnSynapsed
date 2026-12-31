//! Explicit Aether override. Each lamp has one connection and one owner.
//! A saved device alone never starts a connection or a lighting effect.
use super::scenes::{Show, Track};
use super::*;
use crate::studio::Timeline;
use std::{
    net::UdpSocket,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, RecvTimeoutError, Sender},
    },
    thread,
    time::{Duration, Instant},
};
mod frames;
mod lease;
pub mod live;
mod playback;
pub mod screen;
mod shortcuts;
#[cfg(any(test, feature = "test-support"))]
pub mod testing;
pub use super::scenes::compatible;
use frames::Canvas;
use lease::{Consent, Lease};
use playback::Player;
pub use shortcuts::{Instance, Shortcut, ShortcutPermit};
use unsynapsed_base::wake::Wake;

#[derive(Default, Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Options {
    pub bends: strip::Layout,
    pub display: bool,
    pub shutdown: bool,
    pub idle: bool,
    pub minutes: u8,
}
impl Options {
    fn off(self, a: crate::activity::Activity) -> bool {
        self.display && a.display_off == Some(true)
            || self.idle
                && a.idle.is_some_and(|d| {
                    d >= Duration::from_secs(60 * u64::from(self.minutes.clamp(1, 15)))
                })
    }
}

pub enum Action {
    Refresh,
    Set(Setting),
    Design(Options),
    Identify,
    Flash { segment: usize, expected: u8 },
    Play(Show),
    Screen(Box<screen::Target>),
    Shortcut(Box<Shortcut>),
    Quick,
}
pub enum Event {
    Ready(Controls, Option<Track>, &'static str),
    End(Result<()>),
}
pub struct Control {
    pub light: Light,
    pub controls: Option<Controls>,
    pub playing: Option<Track>,
    pub waiting: bool,
    generation: u64,
    instance: Instance,
    ready_since: Instant,
    options: Options,
    screen: Option<Arc<screen::Group>>,
    link: Arc<GameLink>,
    consent: Consent,
    // Power notifications only wake the worker. All decisions and device
    // work still run on its existing connection.
    task: Option<Sender<Option<Action>>>,
    receive: Receiver<Event>,
    join: Option<thread::JoinHandle<()>>,
}

impl Control {
    pub fn begin(
        light: Light,
        options: Options,
        repaint: impl Fn() + Send + 'static,
    ) -> Result<Self> {
        ensure!(
            light.saved() && room_lights::supports_stream(light.pid),
            "Choose a saved Aether light"
        );
        let (task, queue) = mpsc::channel();
        let (send, receive) = mpsc::channel();
        let consent = Consent::new(options);
        let approval = consent.clone();
        let wake = task.clone();
        let link = Arc::new(GameLink::default());
        let stream_link = link.clone();
        let join = thread::Builder::new()
            .name("room-light".into())
            .spawn(move || {
                let mut sender = |msg| {
                    let _ = send.send(msg);
                    repaint();
                };
                let wake = Wake::new(move || {
                    let _ = wake.send(None);
                });
                let result = Lease::open(approval, wake).and_then(|lease| {
                    drive(light, options, queue, lease, stream_link, &mut sender)
                });
                sender(Event::End(result));
            })?;
        Ok(Self {
            light,
            controls: None,
            playing: None,
            waiting: true,
            generation: shortcuts::generation(),
            instance: Instance::fresh(),
            ready_since: Instant::now(),
            screen: None,
            options,
            link,
            consent,
            task: Some(task),
            receive,
            join: Some(join),
        })
    }
    pub fn send(&mut self, a: Action) -> bool {
        if self.screen.is_some() {
            return false;
        }
        // A manual request to stop streaming or switch off color releases
        // the grant immediately, even while the lamp is acknowledging it.
        // Automatic idle/display suspension can still resume the same stream.
        let release = matches!(
            &a,
            Action::Quick
                | Action::Set(Setting::Power(false) | Setting::ColorMode(0) | Setting::Effect(..))
        );
        let design = match &a {
            Action::Design(options) => Some(*options),
            _ => None,
        };
        let shutdown = design.map(|o| o.shutdown);
        if shutdown == Some(false) {
            self.consent.set_shutdown(false);
        }
        if self.waiting || self.task.as_ref().is_none_or(|q| q.send(Some(a)).is_err()) {
            return false;
        }
        if shutdown == Some(true) {
            self.consent.set_shutdown(true);
        }
        if let Some(options) = design {
            self.options = options;
        }
        self.generation = shortcuts::generation();
        self.waiting = true;
        if release {
            self.link.follow(None);
        }
        true
    }
    pub fn stopping(&self) -> bool {
        self.task.is_none()
    }
    pub fn game_link(&self) -> Option<&GameLink> {
        let color = self
            .controls
            .as_ref()
            .is_some_and(|c| c.power == Some(true) && c.color_ready(self.light.pid));
        (!self.stopping()
            && self.screen.is_none()
            && self.playing.is_some()
            && ((!self.waiting && color) || self.link.enabled()))
        .then_some(&self.link)
    }
    pub fn stop(&mut self) {
        if let Some(group) = &self.screen {
            group.stop();
        }
        self.consent.stop();
        self.link.follow(None);
        self.task = None;
    }
    pub fn poll(&mut self) -> Option<Event> {
        let msg = match self.receive.try_recv() {
            Ok(e) => e,
            Err(mpsc::TryRecvError::Empty) => return None,
            Err(_) => Event::End(Err(anyhow::anyhow!(
                "The Wi-Fi controller stopped unexpectedly."
            ))),
        };
        if matches!(msg, Event::Ready(..)) {
            self.ready_since = Instant::now();
        }
        if matches!(msg, Event::End(_))
            && let Some(j) = self.join.take()
        {
            self.stop();
            let _ = j.join();
        }
        Some(msg)
    }
}
impl Drop for Control {
    fn drop(&mut self) {
        self.stop();
        // The normal exit path polls while restoring the device. Also wait
        // for release if the OS destroys the window without a close event.
        if let Some(j) = self.join.take() {
            let _ = j.join();
        }
    }
}

struct Output {
    light: Light,
    lease: Lease,
    channel: Session<TcpStream>,
    socket: UdpSocket,
    options: Options,
    link: Arc<GameLink>,
    suspended: Option<u8>,
}
impl Output {
    fn transmit(&self, frame: &[u8]) -> Result<()> {
        self.lease.check()?;
        ensure!(
            self.socket.send(frame)? == frame.len(),
            "Incomplete lighting frame"
        );
        Ok(())
    }
    fn check(&mut self) -> Result<device::Status> {
        self.channel.verify(self.light)?;
        self.channel.checked_mode(self.light.pid)
    }
    fn resume(&mut self) -> Result<()> {
        if let Some(kind) = self.suspended.take() {
            let s = self.check()?;
            if s.kind == kind && !s.power {
                self.channel.change_mode(s.owner, Some(true), Some(kind))?;
            }
        }
        Ok(())
    }
    fn reconcile(&mut self) -> Result<device::Status> {
        self.reconcile_with(crate::activity::sample)
    }
    fn reconcile_with(
        &mut self,
        sample: impl FnOnce() -> crate::activity::Activity,
    ) -> Result<device::Status> {
        let s = self.check()?;
        if self.light.pid != 0x316 {
            return Ok(s);
        }
        let sleep = (self.options.idle || self.options.display) && self.options.off(sample());
        if self.suspended.is_some() && (s.power || self.suspended != Some(s.kind)) {
            self.suspended = None;
        }
        if sleep && s.power {
            self.lease.check()?;
            self.suspended = Some(s.kind);
            return self.channel.change_mode(s.owner, Some(false), Some(s.kind));
        }
        if !sleep && self.suspended.is_some() {
            self.resume()?;
            return self.channel.checked_mode(self.light.pid);
        }
        Ok(s)
    }
    fn release(&mut self, shutdown: bool) -> Result<()> {
        if self.channel.owner.is_none() {
            return Ok(());
        }
        let owner = self.channel.owner;
        let resumed = if shutdown { Ok(()) } else { self.resume() };
        // Keep ordinary handback available after revocation. A shutdown
        // action needs separate consent after the final ownership read.
        let result = self
            .channel
            .end_override(self.light, self.suspended.take(), || {
                shutdown && self.lease.power_off(self.light.pid, self.options)
            });
        if result.is_err() && self.channel.interrupted() {
            // A timed-out SET may have succeeded. Check identity and ownership
            // on a fresh channel before deciding if a release is still needed.
            let mut s = connect(self.light.ip, false)?;
            s.owner = owner;
            s.release(self.light)?;
            if shutdown {
                // A fresh owner check can confirm release, not the outcome
                // of the unacknowledged power command. Never resend it.
                result?;
            }
        } else {
            result?;
        }
        resumed
    }
}

fn drive(
    light: Light,
    options: Options,
    queue: Receiver<Option<Action>>,
    lease: Lease,
    link: Arc<GameLink>,
    send: &mut impl FnMut(Event),
) -> Result<()> {
    if !lease.active() {
        return Ok(());
    }
    let channel = connect(light.ip, false)?;
    let socket = network::frames(light.ip, channel.tcp())?;
    if !lease.active() {
        return Ok(());
    }
    let mut out = Output {
        light,
        lease,
        channel,
        socket,
        options,
        link,
        suspended: None,
    };
    with_override(&mut out, |out| listen(out, queue, send))
}

fn with_override(out: &mut Output, run: impl FnOnce(&mut Output) -> Result<()>) -> Result<()> {
    let acquired = out.channel.acquire(out.light, || out.lease.check());
    let confirmed = acquired.is_ok();
    let outcome = acquired.and_then(|_| if out.lease.active() { run(out) } else { Ok(()) });
    let shutdown = confirmed && out.lease.power_off(out.light.pid, out.options);
    match (outcome, out.release(shutdown)) {
        (Ok(()), Ok(())) => Ok(()),
        (Err(e), Ok(())) => Err(e),
        (Ok(()), Err(e)) => Err(e.context("Could not verify the return to normal mode")),
        (Err(e), Err(r)) => {
            anyhow::bail!("{e:#}. Could not verify the return to normal mode. {r:#}")
        }
    }
}

fn confirm_mode(pid: u16, mode: device::Status, controls: &Controls) -> Result<()> {
    if let Some(warning) = controls.mode_warning(pid) {
        anyhow::bail!(warning);
    }
    // The settings reply is newer than the preflight. Never paint using
    // that earlier mode if the second reading disagrees.
    ensure!(
        controls.power == Some(mode.power) && controls.kind == Some(mode.kind),
        "The light did not confirm the override"
    );
    Ok(())
}

fn listen(
    out: &mut Output,
    queue: Receiver<Option<Action>>,
    send: &mut impl FnMut(Event),
) -> Result<()> {
    let mut player = Player::default();
    let mut last = Instant::now();
    let mut next = Instant::now();
    let mut mode = out.check()?;
    let first = out.channel.read(out.light.pid)?;
    confirm_mode(out.light.pid, mode, &first)?;
    send(Event::Ready(
        first,
        None,
        "UnSynapsed is controlling this light.",
    ));
    while out.lease.active() {
        let active = player.active() && mode.power && mode.kind != 0;
        let tick = if active {
            next.saturating_duration_since(Instant::now())
        } else {
            Duration::from_millis(120)
        };
        match queue.recv_timeout(tick) {
            Err(RecvTimeoutError::Disconnected) => break,
            Err(RecvTimeoutError::Timeout) => {}
            Ok(None) => continue,
            Ok(Some(job)) => {
                if !out.lease.active() {
                    break;
                }
                out.check()?;
                if !out.lease.active() {
                    break;
                }
                let msg = player.action(out, job)?;
                if !out.lease.active() {
                    break;
                }
                let Some(next_mode) = player.mode(out)? else {
                    break;
                };
                mode = next_mode;
                let controls = out.channel.read(out.light.pid)?;
                confirm_mode(out.light.pid, mode, &controls)?;
                if !out.lease.active() {
                    break;
                }
                player.confirm_controls(&controls)?;
                send(Event::Ready(controls, player.name(), msg));
                last = Instant::now();
            }
        }
        if !out.lease.active() {
            break;
        }
        if last.elapsed() >= Duration::from_secs(2) {
            let Some(next_mode) = player.mode(out)? else {
                break;
            };
            mode = next_mode;
            player.verify(out)?;
            last = Instant::now();
        }
        if player.finished(mode) {
            break;
        }
        if mode.power
            && mode.kind != 0
            && player.active()
            && Instant::now() >= next
            && out.lease.active()
        {
            next = Instant::now() + Duration::from_millis(40);
            player.render(out)?;
        }
    }
    Ok(())
}

#[test]
fn stale_mode_never_arms_a_new_stream_after_the_settings_read() {
    let mode = device::Status {
        owner: Some([1; 6]),
        power: true,
        kind: 1,
    };
    let mut c = Controls {
        power: Some(true),
        kind: Some(1),
        ..Default::default()
    };
    for pid in [0x30d, 0x310, 0x316, 0x317] {
        c.kind = Some(1);
        c.power = Some(true);
        assert!(confirm_mode(pid, mode, &c).is_ok());
        c.power = Some(false);
        assert!(confirm_mode(pid, mode, &c).is_err());
        c.power = Some(true);
        for kind in [None, Some(0), Some(2)] {
            c.kind = kind;
            assert!(confirm_mode(pid, mode, &c).is_err());
        }
    }
}

#[cfg(test)]
#[test]
fn resizing_a_playing_strip_stops_frames_and_returns_ownership() {
    run_strip_change(None);
}

#[test]
fn settings_readback_alone_stops_frames_on_changed_or_unknown_length() {
    for count in [48, 0] {
        run_strip_change(Some(count));
    }
}

#[cfg(test)]
fn run_strip_change(readback: Option<u8>) {
    use super::tests::{MAC, exchange, frame, variable};
    use std::io::Write;

    exchange(
        false,
        move |mut s| {
            let active = [3, 0, 1, 1, 10, 11, 12, 13, 14, 15];
            let mut reply = |class, op, data: &[u8]| {
                assert_eq!(frame(&s)[6..8], [class, op]);
                s.write_all(&variable(class, op, data)).unwrap();
            };
            for (class, op, data) in [
                (18, 0x8d, &[3, 16][..]),
                (18, 0x89, &MAC),
                (0, 0xca, &active[4..]),
                (0, 0x84, &[0, 0, 1, 1]),
                (0, 4, &[]),
                (0, 0x84, &active),
                (0, 0x84, &active),
                (15, 0x88, &[1, 26, 96]),
            ] {
                reply(class, op, data);
            }
            if let Some(n) = readback {
                reply(15, 0x84, &[0, 0, 200]);
                reply(0, 0x84, &active);
                reply(15, 0x88, &[1, 26, n]);
                reply(15, 0x81, &[]);
                reply(15, 0x82, &[]);
            } else {
                reply(15, 0x88, &[1, 26, 48]);
            }
            for (class, op, data) in [
                (18, 0x8d, &[3, 16][..]),
                (18, 0x89, &MAC),
                (0, 0x84, &active),
                (0, 4, &[]),
                (0, 0x84, &[0, 0, 1, 1]),
            ] {
                reply(class, op, data);
            }
        },
        |channel| {
            let sink = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
            let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
            socket.connect(sink.local_addr().unwrap()).unwrap();
            let mut out = Output {
                lease: Lease::simulated(Options::default()),
                channel,
                socket,
                light: Light {
                    pid: room_lights::STRIP,
                    ip: Ipv4Addr::LOCALHOST,
                    mac: MAC,
                },
                options: Options {
                    bends: strip::Layout::split(48, 2),
                    ..Default::default()
                },
                suspended: None,
                link: Arc::default(),
            };
            let err = with_override(&mut out, |out| {
                let mut player = Player::default();
                let play =
                    Action::Play(scenes::Scenes::default().play("Test", &Timeline::default())?);
                player.action(out, play)?;
                if readback.is_some() {
                    let controls = out.channel.read(out.light.pid)?;
                    assert_eq!(controls.strip, readback.filter(|n| *n != 0));
                    player.confirm_controls(&controls)?;
                } else {
                    player.verify(out)?;
                }
                player.render(out)
            })
            .unwrap_err();
            assert!(err.to_string().starts_with("Strip length changed"));
            assert!(out.channel.owner.is_none());
            let mut buf = [0; 320];
            sink.set_read_timeout(Some(Duration::from_secs(1))).unwrap();
            assert_eq!(sink.recv(&mut buf).unwrap(), 16 + 3 * 96);
            assert_eq!(buf[14 + 3 * 48..14 + 3 * 96], [0; 3 * 48]);
            sink.set_nonblocking(true).unwrap();
            assert_eq!(
                sink.recv(&mut buf).unwrap_err().kind(),
                std::io::ErrorKind::WouldBlock
            );
        },
    );
}

#[cfg(test)]
#[test]
fn only_the_running_color_stream_can_grant_or_keep_link() {
    use unsynapsed_engine::chroma::testing::{send, with_server};

    // Exercise the controller alone without a connection or a device worker.
    let (task, _queue) = mpsc::channel();
    let mut session = Control {
        light: Light {
            pid: 0x30f,
            ip: Ipv4Addr::LOCALHOST,
            mac: [1; 6],
        },
        controls: Some(Controls {
            power: Some(true),
            kind: Some(1),
            ..Default::default()
        }),
        playing: None,
        waiting: false,
        generation: shortcuts::generation(),
        instance: Instance::fresh(),
        ready_since: Instant::now(),
        screen: None,
        options: Default::default(),
        link: Arc::default(),
        consent: Consent::default(),
        task: Some(task),
        receive: mpsc::channel().1,
        join: None,
    };
    with_server(|feed, port| {
        send(port, "GET", "/razer/chromasdk", &serde_json::Value::Null);
        assert!(session.game_link().is_none());
        session.playing = scenes::Scenes::default()
            .play("Room", &Timeline::default())
            .unwrap()
            .track();
        for action in [
            Action::Quick,
            Action::Set(Setting::Power(false)),
            Action::Set(Setting::ColorMode(0)),
        ] {
            session.game_link().unwrap().follow(Some(feed));
            assert!(session.send(Action::Refresh));
            assert!(!session.send(Action::Quick));
            assert!(session.game_link().unwrap().enabled());
            session.waiting = false;
            assert!(session.send(action));
            assert!(!session.link.enabled() && session.game_link().is_none());
            session.waiting = false;
        }
        session.game_link().unwrap().follow(Some(feed));
        session.stop();
        assert!(!session.link.enabled() && session.game_link().is_none());
    });
}
