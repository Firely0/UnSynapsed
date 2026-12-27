//! Local-only connections. The optional Umbriel query must reach the same
//! compositor process as the Wayland socket, even in a nested session.
use super::{Instant, Output, all_off};
use rustix::{
    event::{PollFd, PollFlags, poll},
    net::{self, AddressFamily, SocketAddrUnix, SocketFlags, SocketType, sockopt::socket_peercred},
    process::{Pid, geteuid},
};
use serde::Deserialize;
use std::{
    collections::BTreeMap,
    env, fs,
    io::{Read, Write},
    os::{
        fd::BorrowedFd,
        unix::{
            fs::{FileTypeExt, MetadataExt},
            net::UnixStream,
        },
    },
    path::{Path, PathBuf},
};

pub(super) struct Peer {
    pid: Pid,
    umbriel: PathBuf,
}

fn socket(path: &Path) -> Option<(UnixStream, Pid)> {
    let meta = fs::symlink_metadata(path).ok()?;
    if !meta.file_type().is_socket() || meta.uid() != geteuid().as_raw() {
        return None;
    }
    let fd = net::socket_with(
        AddressFamily::UNIX,
        SocketType::STREAM,
        SocketFlags::NONBLOCK | SocketFlags::CLOEXEC,
        None,
    )
    .ok()?;
    net::connect(&fd, &SocketAddrUnix::new(path).ok()?).ok()?;
    let peer = socket_peercred(&fd).ok()?;
    (peer.uid == geteuid()).then(|| (UnixStream::from(fd), peer.pid))
}

pub(super) fn readable(fd: BorrowedFd<'_>, until: Instant) -> Option<()> {
    let timeout = until
        .checked_duration_since(Instant::now())?
        .try_into()
        .ok()?;
    let mut fds = [PollFd::new(&fd, PollFlags::IN)];
    (poll(&mut fds, Some(&timeout)).ok()? == 1 && fds[0].revents().contains(PollFlags::IN))
        .then_some(())
}

impl Peer {
    pub(super) fn connect() -> Option<(UnixStream, Self)> {
        let root = PathBuf::from(env::var_os("XDG_RUNTIME_DIR")?);
        let display = root.join(env::var_os("WAYLAND_DISPLAY")?);
        if !root.is_absolute() || root.parent().is_none() || display.parent()? != root {
            return None;
        }
        let (stream, pid) = socket(&display)?;
        let umbriel = root.join(format!("umbriel-{}.sock", display.file_name()?.to_str()?));
        Some((stream, Self { pid, umbriel }))
    }

    pub(super) fn display_off(
        &self,
        outputs: &BTreeMap<u32, Output>,
        until: Instant,
    ) -> Option<bool> {
        // Umbriel keeps powered-off outputs in the layout. A disabled
        // connector is a different state, so never count it as a dark screen.
        if self.umbriel.exists() {
            let (mut stream, pid) = socket(&self.umbriel)?;
            if pid != self.pid {
                return None;
            }
            return umbriel(&mut stream, until);
        }
        drm(
            Path::new("/sys/class/drm"),
            outputs.values().map(|o| o.name.as_deref()),
        )
    }
}

// Umbriel's documented outputs request returns one newline-delimited object.
// Discard all other metadata. Never log or retain the compositor's reply.
pub(super) fn umbriel(stream: &mut UnixStream, until: Instant) -> Option<bool> {
    use std::os::fd::AsFd;
    #[derive(Deserialize)]
    struct Reply {
        ok: Vec<Monitor>,
    }
    #[derive(Deserialize)]
    struct Monitor {
        enabled: bool,
        powered: bool,
    }

    stream.write_all(b"{\"cmd\":\"outputs\"}\n").ok()?;
    let mut data = Vec::new();
    let mut buf = [0; 4096];
    while data.len() < 256 * 1024 {
        readable(stream.as_fd(), until)?;
        let n = stream.read(&mut buf).ok()?;
        if n == 0 {
            return None;
        }
        data.extend_from_slice(&buf[..n]);
        if buf[..n].contains(&b'\n') {
            let reply: Reply = serde_json::from_slice(&data).ok()?;
            return all_off(
                reply
                    .ok
                    .into_iter()
                    .filter(|m| m.enabled)
                    .map(|m| Some(!m.powered)),
            );
        }
    }
    None
}

// Last resort for desktops without a power protocol. Only match connected
// kernel connectors named by this compositor. Never guess from a blank
// desktop, a disconnected port or an unrelated GPU.
pub(super) fn drm<'a>(root: &Path, names: impl Iterator<Item = Option<&'a str>>) -> Option<bool> {
    let mut connectors = BTreeMap::new();
    for entry in fs::read_dir(root).ok()? {
        let entry = entry.ok()?;
        let name = entry.file_name().into_string().ok()?;
        let Some((card, port)) = name.split_once('-') else {
            continue;
        };
        if card
            .strip_prefix("card")
            .is_none_or(|n| n.parse::<u32>().is_err())
        {
            continue;
        }
        let path = entry.path();
        if fs::read_to_string(path.join("status"))
            .ok()
            .is_some_and(|s| s.trim() == "connected")
        {
            connectors
                .entry(port.to_owned())
                .and_modify(|p| *p = None)
                .or_insert(Some(path));
        }
    }
    all_off(names.map(|name| {
        let path = connectors.get(name?)?.as_ref()?;
        match fs::read_to_string(path.join("dpms")).ok()?.trim() {
            "On" => Some(false),
            "Standby" | "Suspend" | "Off" => Some(true),
            _ => None,
        }
    }))
}
