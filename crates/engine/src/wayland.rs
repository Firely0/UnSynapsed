//! A dedicated Wayland queue with interruptible reads. A compositor that
//! stops replying must never strand the tray worker or an input session.
pub(crate) mod portal;
use anyhow::{Context as _, Result, ensure};
use std::{
    fs, io,
    os::{
        fd::AsFd as _,
        unix::fs::{FileTypeExt, MetadataExt},
    },
    path::{Path, PathBuf},
};
use tokio::{io::Interest, net::UnixStream};
use wayland_client::{Connection, Dispatch, EventQueue, QueueHandle, protocol::wl_registry};

pub(crate) struct Queue<D> {
    pub state: D,
    pub bus: Connection,
    pub queue: EventQueue<D>,
    fd: UnixStream,
}

impl<D: Dispatch<wl_registry::WlRegistry, ()> + 'static> Queue<D> {
    pub fn open(socket: UnixStream, state: D) -> Result<Self> {
        let bus = Connection::from_socket(socket.as_fd().try_clone_to_owned()?.into())?;
        let queue = bus.new_event_queue();
        let fd = socket;
        bus.display().get_registry(&queue.handle(), ());
        Ok(Self {
            state,
            bus,
            queue,
            fd,
        })
    }

    pub fn handle(&self) -> QueueHandle<D> {
        self.queue.handle()
    }

    pub async fn dispatch(&mut self) -> Result<()> {
        self.queue.flush()?;
        if self.queue.dispatch_pending(&mut self.state)? != 0 {
            return Ok(());
        }
        loop {
            let Some(read) = self.queue.prepare_read() else {
                self.queue.dispatch_pending(&mut self.state)?;
                return Ok(());
            };
            self.fd.readable().await?;
            // libwayland reads through a duplicate of the stream. Let Tokio
            // clear readiness only when the shared socket is actually drained.
            let result = self.fd.try_io(Interest::READABLE, || {
                // The Rust backend also returns Ok(0) for a drained
                // socket. Keep Tokio's cached readiness only on progress.
                // Otherwise an idle display can starve timers and input.
                match read.read() {
                    Ok(0) => Err(io::ErrorKind::WouldBlock.into()),
                    Ok(n) => Ok(n),
                    Err(wayland_client::backend::WaylandError::Io(e)) => Err(e),
                    Err(other) => Err(io::Error::other(other)),
                }
            });
            if let Err(e) = result {
                if e.kind() == io::ErrorKind::WouldBlock {
                    continue;
                }
                return Err(e).context("Reading compositor events");
            }
            self.queue.dispatch_pending(&mut self.state)?;
            return Ok(());
        }
    }
}

pub(crate) fn display() -> Option<PathBuf> {
    let root = PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR")?);
    let target = root.join(std::env::var_os("WAYLAND_DISPLAY")?);
    (root.is_absolute()
        && root.parent().is_some()
        && target.starts_with(&root)
        && !target
            .components()
            .any(|c| c == std::path::Component::ParentDir))
    .then_some(target)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct Peer {
    pub uid: u32,
    pub pid: i32,
}
impl Peer {
    pub(crate) async fn connect(self, path: &Path) -> Result<UnixStream> {
        let (stream, actual) = connect(path).await?;
        ensure!(actual == self);
        Ok(stream)
    }
}

pub(crate) async fn connect(path: &Path) -> Result<(UnixStream, Peer)> {
    // SAFETY: geteuid has no arguments or memory preconditions.
    let uid = unsafe { libc::geteuid() };
    let meta = fs::symlink_metadata(path)?;
    ensure!(meta.file_type().is_socket() && meta.uid() == uid);
    let stream = UnixStream::connect(path).await?;
    let cred = stream.peer_cred()?;
    let pid = cred.pid().context("No compositor PID")?;
    ensure!(cred.uid() == uid && pid > 0);
    Ok((stream, Peer { uid, pid }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    use wayland_client::{delegate_noop, protocol::wl_callback};
    struct Probe;
    delegate_noop!(Probe: ignore wl_registry::WlRegistry);
    delegate_noop!(Probe: ignore wl_callback::WlCallback);

    #[test]
    fn idle_display_waits_after_a_read_and_can_be_interrupted() -> Result<()> {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?
            .block_on(async {
                let (client, server) = UnixStream::pair()?;
                let mut q = Queue::open(client, Probe)?;
                let wait = Duration::from_secs(2);
                // wl_display=1, registry=2, first sync callback=3. Simulate
                // exactly one callback, then leave the compositor connected.
                q.bus.display().sync(&q.handle(), ());
                let message = [3u32, 12 << 16, 7].map(u32::to_ne_bytes).concat();
                server.writable().await?;
                assert_eq!(server.try_write(&message)?, message.len());
                tokio::time::timeout(wait, q.dispatch()).await??;
                assert!(
                    tokio::time::timeout(Duration::from_millis(20), q.dispatch())
                        .await
                        .is_err()
                );
                drop(server);
                assert!(tokio::time::timeout(wait, q.dispatch()).await?.is_err());
                Ok(())
            })
    }
}
