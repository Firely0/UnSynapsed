//! Only this worker touches the companion socket. Hold permissions across
//! a single nonblocking write, release all locks before reading a receipt.
use super::{
    super::{Kind, State},
    Control, End, Feed, LIVE, Shared, Stage,
    wire::{Ack, Op, Peer, Pending},
};
use crate::studio::Rgb;
use ring::rand::{SecureRandom, SystemRandom};
use std::{
    io::ErrorKind,
    net::{Ipv4Addr, TcpListener},
    sync::Arc,
    thread,
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

const PING: Duration = Duration::from_millis(200);
const LEASE: Duration = Duration::from_secs(2);

pub(super) struct Worker {
    feed: Feed,
    generation: u64,
    shared: Shared,
    lease: Option<Arc<()>>,
}

impl Worker {
    pub(super) fn new(feed: Feed, generation: u64, shared: Shared, lease: Arc<()>) -> Self {
        Self {
            feed,
            generation,
            shared,
            lease: Some(lease),
        }
    }

    fn finish(&mut self, error: Option<End>) {
        let mut control = self.shared.lock().unwrap_or_else(|e| e.into_inner());
        let reason = error.or(control.stop).unwrap_or(End::Stopped);
        self.lease.take();
        control.stage = Stage::Ended(reason);
        control.code = None;
        control.offer = None;
        control.channels.clear();
    }

    pub(super) fn serve<D: Fn() -> bool>(mut self, desktop: impl FnOnce() -> Option<D>) {
        let result = desktop()
            .ok_or(End::Desktop)
            .and_then(|live| self.stream(&live));
        self.finish(result.err());
    }

    fn access<T>(
        &self,
        desktop: &impl Fn() -> bool,
        action: impl FnOnce(&mut Control, &mut State, Instant) -> T,
    ) -> T {
        let unlocked = desktop();
        let mut game = self.feed.state();
        let mut control = self.shared.lock().unwrap_or_else(|e| e.into_inner());
        let now = Instant::now();
        control.check(now, game.listening && game.generation == self.generation);
        if !unlocked {
            control.stop(End::Desktop);
        }
        action(&mut control, &mut game, now)
    }

    fn stopped(&self, desktop: &impl Fn() -> bool) -> bool {
        self.access(desktop, |c, _, _| c.stop.is_some())
    }

    fn stream(&self, desktop: &impl Fn() -> bool) -> Result<(), End> {
        if self.stopped(desktop) {
            return Ok(());
        }
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).map_err(|_| End::Unavailable)?;
        listener
            .set_nonblocking(true)
            .map_err(|_| End::Unavailable)?;
        let port = listener.local_addr().map_err(|_| End::Unavailable)?.port();
        self.access(desktop, |c, _, _| {
            if c.stop.is_none() {
                c.stage = Stage::Connecting(port);
            }
        });
        let socket = loop {
            if self.stopped(desktop) {
                return Ok(());
            }
            match listener.accept() {
                Ok((socket, _)) => break socket,
                Err(e) if e.kind() == ErrorKind::WouldBlock => {
                    thread::park_timeout(Duration::from_millis(80));
                }
                Err(_) => return Err(End::Unavailable),
            }
        };
        // No replacement, reconnect or second enrollee on this port.
        drop(listener);
        let (mut peer, offer) = Peer::accept(socket).ok_or(End::Rejected)?;
        let mut bytes = [0; 8];
        SystemRandom::new()
            .fill(&mut bytes)
            .map_err(|_| End::Unavailable)?;
        let code = Zeroizing::new(format!("{:08}", u64::from_be_bytes(bytes) % 100_000_000));
        let pending = self.access(desktop, |c, _, _| {
            if let Some(stop) = c.stop {
                return Err(stop);
            }
            peer.issue(Op::Pair {
                code: &code,
                channels: 5,
                lease_ms: LEASE.as_millis() as u16,
            })
        })?;
        peer.receipt(pending)?;
        let mut playback = Playback::new(offer.rate, Instant::now());
        self.access(desktop, |c, _, _| {
            if c.stop.is_none() {
                c.offer = Some(Arc::new(offer));
                c.code = Some(code);
                c.stage = Stage::Code;
            }
        });
        loop {
            let request = self.access(desktop, |c, game, now| {
                playback.next(c, game, &mut peer, now)
            });
            match request.map_err(|e| playback.failure(e))? {
                Step::Wait(delay) => thread::park_timeout(delay),
                Step::Issued(pending) => {
                    let ack = peer.receipt(pending).map_err(|e| playback.failure(e))?;
                    let received = Instant::now();
                    if ack == Ack::Ended {
                        return Ok(());
                    }
                    self.access(desktop, |c, _, _| playback.accept(c, ack, received));
                }
            }
        }
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        if self.lease.is_some() {
            self.finish(Some(End::Unconfirmed));
        }
    }
}

enum Step {
    Wait(Duration),
    Issued(Pending),
}

struct Playback {
    rate: u8,
    period: Duration,
    // Also set during a possible write. A lost receipt leaves the result
    // unknown, so close the socket without blindly replaying the frame.
    sent: Option<Vec<Option<Rgb>>>,
    last_reply: Instant,
    next_frame: Instant,
}

impl Playback {
    fn new(rate: u8, now: Instant) -> Self {
        Self {
            rate,
            period: Duration::from_nanos(1_000_000_000u64.div_ceil(rate.into())),
            sent: None,
            last_reply: now,
            next_frame: now,
        }
    }

    fn failure(&self, error: End) -> End {
        if self.sent.is_some() && error != End::Conflict {
            End::Unconfirmed
        } else {
            error
        }
    }

    fn next(
        &mut self,
        c: &mut Control,
        game: &mut State,
        peer: &mut Peer,
        now: Instant,
    ) -> Result<Step, End> {
        let elapsed = now.saturating_duration_since(self.last_reply);
        if elapsed >= LEASE {
            return Err(End::Disconnected);
        }
        let mut delay = PING.saturating_sub(elapsed);
        if c.stage.enabled() {
            // Compose the latest permitted frame at dispatch. A queued
            // frame, model override or lower-priority game cannot leak.
            let snapshot = game.snapshot();
            if let Some(rgb) = snapshot
                .get(Kind::Link)
                .and_then(|p| p.frame.link_channels())
            {
                let mapped: Vec<_> = c
                    .channels
                    .iter()
                    .map(|&n| n.checked_sub(1).map(|i| rgb[usize::from(i)]))
                    .collect();
                if self.sent.as_ref() != Some(&mapped) && now >= self.next_frame {
                    self.sent = Some(mapped);
                    c.restored = false;
                    return peer
                        .issue(Op::Frame {
                            rgb: self.sent.as_deref().unwrap(),
                        })
                        .map(Step::Issued);
                }
            } else if self.sent.is_some() {
                c.stage = Stage::Restoring;
                return peer.issue(Op::Restore).map(Step::Issued);
            }
            let next = self
                .next_frame
                .checked_duration_since(now)
                .filter(|d| !d.is_zero())
                .unwrap_or(self.period);
            delay = delay.min(next).min(Duration::from_millis(60));
        } else if self.sent.is_some() {
            return peer.issue(Op::Restore).map(Step::Issued);
        }
        if c.stop.is_some() {
            return peer.issue(Op::End).map(Step::Issued);
        }
        if c.stage == Stage::Pausing {
            c.stage = Stage::Paused;
        }
        if !delay.is_zero() {
            return Ok(Step::Wait(delay));
        }
        let op = match c.stage {
            Stage::Code | Stage::Review => Op::Wait,
            Stage::Approval => Op::Review {
                channels: &c.channels,
                rate: self.rate,
            },
            _ if self.sent.is_some() => Op::Hold,
            _ => Op::Idle,
        };
        peer.issue(op).map(Step::Issued)
    }

    fn accept(&mut self, c: &mut Control, ack: Ack, now: Instant) {
        self.last_reply = now;
        match ack {
            Ack::Ready if c.stage == Stage::Approval => {
                c.stage = Stage::Ready;
                c.expires = now + LIVE;
            }
            Ack::Applied => {
                // Start the interval after receipt, including a slow but
                // valid acknowledgment. No backlog or jitter catch-up.
                self.next_frame = now + self.period;
                if c.stage.enabled() {
                    c.stage = Stage::Active;
                }
            }
            Ack::Restored => {
                self.sent = None;
                c.restored = true;
                if c.stage == Stage::Restoring {
                    c.stage = Stage::Ready;
                }
            }
            _ => {}
        }
    }
}
