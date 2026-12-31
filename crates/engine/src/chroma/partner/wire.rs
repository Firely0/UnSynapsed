//! A single native TCP conversation. No HTTP upgrades, endpoints to fetch,
//! credential headers or routing data. One bounded request and exact reply.
#[cfg(test)]
mod tests;
use super::{End, Offer};
use crate::studio::Rgb;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{
    io::{ErrorKind, Read, Write},
    net::{Ipv4Addr, TcpStream},
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

const LIMIT: usize = 1024;
const REPLY: Duration = Duration::from_secs(1);

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Greeting {
    bridge: String,
    zones: Vec<String>,
    rate: u8,
    exclusive: bool,
    restore: bool,
}

fn label(value: &str) -> bool {
    (1..=32).contains(&value.len())
        && value.as_bytes()[0].is_ascii_alphanumeric()
        && !value.ends_with(' ')
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b" _-".contains(&b))
}

impl Greeting {
    fn offer(self) -> Option<Offer> {
        if !self.exclusive
            || !self.restore
            || !(1..=30).contains(&self.rate)
            || !label(&self.bridge)
            || !(1..=5).contains(&self.zones.len())
            || self.zones.iter().enumerate().any(|(i, z)| {
                !label(z)
                    || self.zones[..i]
                        .iter()
                        .any(|other| other.eq_ignore_ascii_case(z))
            })
        {
            return None;
        }
        Some(Offer {
            bridge: self.bridge,
            zones: self.zones,
            rate: self.rate,
        })
    }
}

#[derive(Serialize)]
#[serde(tag = "op", rename_all = "lowercase")]
pub(super) enum Op<'a> {
    Pair {
        code: &'a str,
        channels: u8,
        lease_ms: u16,
    },
    Wait,
    Review {
        channels: &'a [u8],
        rate: u8,
    },
    Idle,
    Frame {
        rgb: &'a [Option<Rgb>],
    },
    Hold,
    Restore,
    End,
}

#[derive(Serialize)]
struct Out<'a> {
    seq: u32,
    #[serde(flatten)]
    op: Op<'a>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Receipt {
    seq: u32,
    ack: Ack,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Ack {
    Waiting,
    Ready,
    Idle,
    Applied,
    Owned,
    Restored,
    Ended,
    Conflict,
    Unknown,
}

pub(super) struct Peer {
    socket: TcpStream,
    seq: u32,
}

pub(super) struct Pending {
    due: Instant,
    expected: Ack,
}

impl Peer {
    pub(super) fn accept(socket: TcpStream) -> Option<(Self, Offer)> {
        if socket.peer_addr().ok()?.ip() != Ipv4Addr::LOCALHOST
            || socket.local_addr().ok()?.ip() != Ipv4Addr::LOCALHOST
        {
            return None;
        }
        socket.set_nodelay(true).ok()?;
        let mut peer = Self { socket, seq: 0 };
        let hello: Greeting = peer.read(Instant::now() + REPLY, b"USL1 ")?;
        Some((peer, hello.offer()?))
    }

    // Keep the same deadline across fragments. Immediately return the
    // socket to nonblocking mode for the next preflight and write.
    fn read<T: DeserializeOwned>(&mut self, due: Instant, prefix: &[u8]) -> Option<T> {
        self.socket.set_nonblocking(false).ok()?;
        let mut line = [0u8; LIMIT];
        let mut used = 0;
        while used < LIMIT {
            let left = due.checked_duration_since(Instant::now())?;
            self.socket.set_read_timeout(Some(left)).ok()?;
            let size = self.socket.read(&mut line[used..]).ok()?;
            if size == 0 || Instant::now() >= due {
                return None;
            }
            used += size;
            if line[..used].contains(&b'\n') {
                self.socket.set_nonblocking(true).ok()?;
                let text = line[..used].strip_prefix(prefix)?.strip_suffix(b"\n")?;
                if !text.iter().all(|b| b.is_ascii_graphic() || *b == b' ') {
                    return None;
                }
                return serde_json::from_slice(text).ok();
            }
        }
        None
    }

    // Called under the authorization locks. Never wait on the companion.
    // One partial or stalled write invalidates the entire exchange.
    pub(super) fn issue(&mut self, op: Op<'_>) -> Result<Pending, End> {
        let expected = match &op {
            Op::Pair { .. } | Op::Wait => Ack::Waiting,
            Op::Review { .. } => Ack::Ready,
            Op::Idle => Ack::Idle,
            Op::Frame { .. } => Ack::Applied,
            Op::Hold => Ack::Owned,
            Op::Restore => Ack::Restored,
            Op::End => Ack::Ended,
        };
        if !matches!(self.socket.peek(&mut [0u8]), Err(e) if e.kind() == ErrorKind::WouldBlock) {
            return Err(End::Disconnected);
        }
        self.seq = self.seq.checked_add(1).ok_or(End::Disconnected)?;
        let mut line = Zeroizing::new(
            serde_json::to_vec(&Out { seq: self.seq, op }).map_err(|_| End::Disconnected)?,
        );
        line.push(b'\n');
        let due = Instant::now() + REPLY;
        if line.len() > LIMIT || self.socket.write(&line).ok() != Some(line.len()) {
            return Err(End::Disconnected);
        }
        Ok(Pending { due, expected })
    }

    pub(super) fn receipt(&mut self, pending: Pending) -> Result<Ack, End> {
        let reply: Receipt = self.read(pending.due, b"").ok_or(End::Disconnected)?;
        if reply.seq != self.seq {
            return Err(End::Disconnected);
        }
        match reply.ack {
            Ack::Conflict => Err(End::Conflict),
            Ack::Unknown => Err(End::Unconfirmed),
            Ack::Waiting if pending.expected == Ack::Ready => Ok(Ack::Waiting),
            ack if pending.expected == ack => Ok(ack),
            _ => Err(End::Disconnected),
        }
    }
}
