//! Offer only an approved text block. No SelectionRead, clipboard history,
//! or text sent as key sequences (in particular no synthesized Return).
//! https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.Clipboard.html
use super::*;
use std::{io::Write, os::fd::OwnedFd};

pub(super) const CLIP: &str = "org.freedesktop.portal.Clipboard";
pub(super) const FORMATS: [&str; 3] = ["text/plain;charset=utf-8", "text/plain", "UTF8_STRING"];
pub(super) const DENIED: &str = "Approve clipboard access for text shortcuts.";

#[derive(Clone)]
pub(super) struct Text {
    state: std::sync::Weak<State>,
    window: u64,
    value: Arc<str>,
}
impl Text {
    pub(super) fn active(&self) -> bool {
        self.state.upgrade().is_some_and(|s| s.playable())
            && crate::foreground::shortcut_window() == Some(self.window)
    }
    pub(super) fn accepts(&self, format: &str) -> bool {
        FORMATS.contains(&format)
    }
}

#[derive(Clone)]
pub(super) struct Offer {
    current: Arc<Mutex<Option<Text>>>,
    native: Option<native::Session>,
    transfers: Arc<tokio::sync::Semaphore>,
}

impl Default for Offer {
    fn default() -> Self {
        Self {
            current: Arc::default(),
            native: None,
            transfers: Arc::new(tokio::sync::Semaphore::new(8)),
        }
    }
}

impl Offer {
    pub(super) async fn request(portal: &Portal, remote: &Path) -> bool {
        portal
            .bus
            .call_method(
                Some(portal.owner.as_str()),
                ROOT,
                Some(CLIP),
                "RequestClipboard",
                &(remote, Options::new()),
            )
            .await
            .is_ok()
    }

    pub(super) fn native(session: native::Session) -> Self {
        Self {
            native: Some(session),
            ..Self::default()
        }
    }
    pub(super) fn available(&self) -> bool {
        self.native.as_ref().is_none_or(native::Session::text)
    }
    fn content(&self, format: &str) -> Option<Text> {
        self.current
            .lock()
            .ok()?
            .as_ref()
            .filter(|t| t.accepts(format))
            .cloned()
    }

    pub(super) fn signal(&self, message: &Message, access: &Access) -> Result<()> {
        let hdr = message.header();
        if hdr.interface().is_none_or(|s| s != CLIP)
            || hdr.path().is_none_or(|p| p != ROOT)
            || !access.active()
        {
            return Ok(());
        }
        let Some("SelectionTransfer") = hdr.member().map(|m| m.as_str()) else {
            return Ok(());
        };
        let (path, format, serial): (Path, String, u32) = message.body().deserialize()?;
        let Transport::Desktop(wire) = &access.transport else {
            return Ok(());
        };
        if path != wire.remote {
            return Ok(());
        }
        let Ok(permit) = self.transfers.clone().try_acquire_owned() else {
            // A stuck clipboard consumer cannot grow our worker queue.
            return Ok(());
        };
        let content = self.content(&format);
        let wire = wire.clone();
        let access = access.clone();
        // Keep draining key releases and session revocations even if the
        // destination is slow. Bound the transfers and their lifetimes.
        tokio::spawn(async move {
            let _permit = permit;
            let sent = if let Some(body) = content {
                transfer(&access, serial, body).await.is_ok()
            } else {
                false
            };
            let _ = wire
                .bus
                .call_method(
                    Some(wire.owner.as_str()),
                    ROOT,
                    Some(CLIP),
                    "SelectionWriteDone",
                    &(&wire.remote, serial, sent),
                )
                .await;
        });
        Ok(())
    }
}

async fn transfer(access: &Access, serial: u32, text: Text) -> Result<()> {
    ensure!(text.active(), DENIED);
    let wire = access.wire()?;
    let reply = wire
        .bus
        .call_method(
            Some(wire.owner.as_str()),
            ROOT,
            Some(CLIP),
            "SelectionWrite",
            &(&wire.remote, serial),
        )
        .await?;
    let raw: zbus::zvariant::OwnedFd = reply.body().deserialize()?;
    ensure!(access.active(), DENIED);
    text.send(OwnedFd::from(raw)).await
}
impl Text {
    pub(super) async fn send(&self, fd: OwnedFd) -> Result<()> {
        tokio::time::timeout(
            Duration::from_secs(1),
            write_text(fd, &self.value, || self.active()),
        )
        .await?
    }
}
async fn write_text(fd: OwnedFd, body: &str, active: impl Fn() -> bool) -> Result<()> {
    use std::os::fd::AsRawFd;
    let pipe = std::fs::File::from(fd);
    // Never follow an arbitrary regular file or block the event loop when
    // a clipboard consumer stops reading.
    use std::os::unix::fs::FileTypeExt;
    ensure!(pipe.metadata()?.file_type().is_fifo());
    let raw = pipe.as_raw_fd();
    // SAFETY: raw borrows the live file. Neither command consumes the fd.
    let flags = unsafe { libc::fcntl(raw, libc::F_GETFL) };
    ensure!(
        flags >= 0 && unsafe { libc::fcntl(raw, libc::F_SETFL, flags | libc::O_NONBLOCK) } >= 0
    );
    use tokio::io::{Interest, unix::AsyncFd};
    // SAFETY: this nonblocking pipe is exclusively owned by AsyncFd until dropped.
    let pipe = unsafe { AsyncFd::register_with_interest(pipe, Interest::WRITABLE)? };
    let mut rest = body.as_bytes();
    while !rest.is_empty() {
        let n = pipe
            .async_io(Interest::WRITABLE, |mut fd| {
                if !active() {
                    return Err(std::io::ErrorKind::PermissionDenied.into());
                }
                fd.write(rest)
            })
            .await?;
        ensure!(n > 0, DENIED);
        rest = &rest[n..];
    }
    Ok(())
}

impl Access {
    pub(crate) fn check_text(&self) -> Result<()> {
        ensure!(
            self.has_window(),
            "This action needs a window-aware desktop."
        );
        self.check(true)?;
        ensure!(
            self.clipboard.as_ref().is_some_and(Offer::available),
            DENIED
        );
        Ok(())
    }

    pub(crate) fn offer(&self, text: &str) -> Result<()> {
        self.check_text()?;
        let offer = self.clipboard.as_ref().context(DENIED)?;
        let text = Text {
            state: self.state.clone(),
            window: self.window.context(DENIED)?,
            value: Arc::from(text),
        };
        if let Some(session) = &offer.native {
            session.offer(text)?;
            return self.check_text();
        }
        let options = Options::from([("mime_types", Value::from(FORMATS.to_vec()))]);
        let wire = self.wire()?;
        let bus = zbus::blocking::Connection::from(wire.bus.clone());
        {
            let mut current = offer.current.lock().unwrap();
            *current = Some(text);
        }
        if let Err(error) = bus.call_method(
            Some(wire.owner.as_str()),
            ROOT,
            Some(CLIP),
            "SetSelection",
            &(&wire.remote, options),
        ) {
            offer.current.lock().unwrap().take();
            return Err(error).context("Could not set the clipboard");
        }
        self.check_text()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn no_bytes_for_unknown_clipboard_types_or_before_the_first_offer() {
        let offer = Offer::default();
        assert!(offer.content("text/plain").is_none());
        let sample = "a\nб 🐱";
        *offer.current.lock().unwrap() = Some(Text {
            state: Default::default(),
            window: 1,
            value: sample.into(),
        });
        let t = offer.content("text/plain;charset=utf-8").unwrap();
        assert_eq!(&*t.value, sample);
        assert!(!t.active());
        assert!(offer.content("text/html").is_none());
        assert!(offer.content("application/octet-stream").is_none());
    }

    #[test]
    fn writes_utf8_across_short_pipe_writes_and_refuses_a_revoked_transfer() -> Result<()> {
        use std::io::Read;
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        for allowed in [true, false] {
            let sample = "a\nб 🐱".repeat(16000);
            let (mut read, writer) = std::io::pipe()?;
            let task = std::thread::spawn(move || {
                let mut received = String::new();
                read.read_to_string(&mut received).unwrap();
                received
            });
            let result = rt.block_on(async {
                tokio::time::timeout(
                    Duration::from_secs(3),
                    write_text(writer.into(), &sample, || allowed),
                )
                .await
            })?;
            let received = task.join().unwrap();
            assert_eq!(result.is_ok(), allowed);
            if allowed {
                assert_eq!(received, sample);
            } else {
                assert!(received.is_empty());
            }
        }
        Ok(())
    }
}
