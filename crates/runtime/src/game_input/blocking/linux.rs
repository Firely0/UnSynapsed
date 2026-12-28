//! Wayland uses the approved Razer connection. On local X11, ask
//! for just the named shortcuts. A single conflict
//! cancels the entire set. Closing this private connection releases all
//! registrations, including a passive grab already in flight.
use super::Keys;
use anyhow::{Context, Result, bail, ensure};
use std::{
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};
use x11rb::{
    connection::Connection,
    protocol::{Event, xproto::*},
    rust_connection::RustConnection,
};
fn connect(keys: Keys) -> Result<RustConnection> {
    let display = std::env::var("DISPLAY").unwrap_or_default();
    ensure!(
        crate::foreground::x11::local_display(&display),
        "Local shortcut blocking requires an X11 session."
    );
    let (conn, screen) = x11rb::connect(Some(&format!("unix/{display}")))?;
    let root = conn.setup().roots[screen].root;
    if keys.sleep {
        // Resolve XF86XK_Sleep from the current X keyboard map. Power,
        // suspend and hibernate are separate symbols and aren't registered.
        let start = conn.setup().min_keycode;
        let count = conn
            .setup()
            .max_keycode
            .checked_sub(start)
            .and_then(|n| n.checked_add(1))
            .context("Invalid X keyboard range")?;
        let map = conn.get_keyboard_mapping(start, count)?.reply()?;
        ensure!(map.keysyms_per_keycode > 0, "No keyboard mapping");
        let mut found = false;
        for (pos, syms) in map
            .keysyms
            .chunks_exact(usize::from(map.keysyms_per_keycode))
            .enumerate()
        {
            if syms.first() == Some(&0x1008_ff2f) && pos < usize::from(count) {
                let code = start + pos as u8;
                conn.grab_key(
                    false,
                    root,
                    ModMask::ANY,
                    code,
                    GrabMode::ASYNC,
                    GrabMode::SYNC,
                )?
                .check()
                .context("The desktop owns the Sleep shortcut. Deselect it and try again.")?;
                found = true;
            }
        }
        ensure!(found, "This desktop does not expose a Sleep key.");
    }
    for (on, usage, alt, name) in [
        (keys.meta, 0xe3, false, "Left Super"),
        (keys.meta, 0xe7, false, "Right Super"),
        (keys.menu, 0x65, false, "Menu"),
        (keys.tab, 0x2b, true, "Alt + Tab"),
        (keys.close, 0x3d, true, "Alt + F4"),
        (keys.space, 0x2c, true, "Alt + Space"),
    ] {
        if !on {
            continue;
        }
        let key = super::super::linux::scan(usage).context("No X key for this shortcut")?;
        let register = |mask| -> Result<()> {
            conn.grab_key(false,root,mask,key,GrabMode::ASYNC,GrabMode::SYNC)?.check().with_context(||format!("{name} is reserved by the desktop or another app. Deselect it and try again."))?;
            Ok(())
        };
        if alt {
            for locks in [
                ModMask::default(),
                ModMask::LOCK,
                ModMask::M2,
                ModMask::LOCK | ModMask::M2,
            ] {
                register(ModMask::M1 | locks)?;
                register(ModMask::M1 | locks | ModMask::SHIFT)?;
            }
        } else {
            register(ModMask::ANY)?;
        }
    }
    conn.flush()?;
    Ok(conn)
}
pub(super) struct Guard {
    ping: Option<mpsc::SyncSender<()>>,
    handle: Option<thread::JoinHandle<Result<()>>>,
}
impl Guard {
    pub(super) fn start(
        keys: Keys,
        pid: u16,
        unit: Option<crate::catalog::units::Unit>,
    ) -> Result<Self> {
        if crate::foreground::LINUX_SESSION.wayland {
            let unit = unit.filter(|u| !u.bluetooth && u.pid == pid).context(
                "Connect the device and read the active profile to start shortcut blocking.",
            )?;
            return Self::wayland(keys, unit);
        }
        let conn = connect(keys)?;
        let (tx, rx) = mpsc::sync_channel(1);
        let handle = thread::Builder::new()
            .name("gaming-shortcuts".into())
            .spawn(crate::catalog::units::scoped(move || -> Result<()> {
                let mut seen = Instant::now();
                while seen.elapsed() < Duration::from_secs(4) {
                    match rx.try_recv() {
                        Ok(()) => seen = Instant::now(),
                        Err(mpsc::TryRecvError::Disconnected) => break,
                        Err(mpsc::TryRecvError::Empty) => {}
                    }
                    match conn.poll_for_event()? {
                        Some(Event::KeyPress(k)) => {
                            // Discard the activating press only. Thaw immediately so
                            // an unrelated key pressed while holding it goes through.
                            conn.ungrab_keyboard(k.time)?;
                            conn.flush()?;
                        }
                        Some(Event::Error(_)) => bail!("The desktop cancelled a gaming shortcut."),
                        Some(_) => {}
                        None => thread::park_timeout(Duration::from_millis(4)),
                    }
                }
                Ok(())
            }))?;
        Ok(Self {
            ping: Some(tx),
            handle: Some(handle),
        })
    }
    fn wayland(keys: Keys, unit: crate::catalog::units::Unit) -> Result<Self> {
        use super::super::linux::wayland::Mask;
        use crate::catalog::onboard::local::physical::{Inputs, Route, Switch};
        let requested = Mask::sources(keys).map(|k| (k, unit.pid)).collect();
        let inputs = Inputs::prepare(&requested, &[])?;
        ensure!(inputs.matches(unit), "Input device changed");
        let (tx, rx) = mpsc::sync_channel(1);
        let handle = thread::Builder::new()
            .name("gaming shortcuts".into())
            .spawn(crate::catalog::units::scoped(move || {
                let mut seen = Instant::now();
                let mut mask = Mask::new(keys);
                inputs.while_unlocked(
                    || match rx.try_recv() {
                        Ok(()) => {
                            seen = Instant::now();
                            true
                        }
                        Err(mpsc::TryRecvError::Disconnected) => false,
                        Err(mpsc::TryRecvError::Empty) => seen.elapsed() < Duration::from_secs(4),
                    },
                    |event| match event {
                        Switch::Key(u, down) if mask.blocked(u, down) => Route::Consume,
                        _ => Route::Pass,
                    },
                )
            }))?;
        Ok(Self {
            ping: Some(tx),
            handle: Some(handle),
        })
    }
    pub(super) fn stop(&mut self) -> Result<()> {
        self.ping.take();
        if let Some(h) = self.handle.take() {
            h.thread().unpark();
            h.join()
                .map_err(|_| anyhow::anyhow!("Shortcut blocking stopped"))??;
        }
        Ok(())
    }
    pub(super) fn check(&mut self) -> Result<()> {
        if self.handle.as_ref().is_none_or(|h| h.is_finished()) {
            self.stop()?;
            bail!("Shortcut blocking timed out.");
        }
        if let Some(tx) = &self.ping {
            let _ = tx.try_send(());
        }
        Ok(())
    }
}
impl Drop for Guard {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}
