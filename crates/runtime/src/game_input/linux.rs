//! Native Wayland uses the selected USB inputs in the wayland module.
//! Pair keys under a local X server. The passive grabs are scoped to the
//! game window, never the root. The game's real key press is replayed as
//! soon as its paired release has been sent. No XTest or device grab.
use super::*;
use crate::game_keys::pointer::Button;
use crate::keycodes::code;
use anyhow::{Context, bail};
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
mod blackwidow;
pub(super) mod wayland;

pub(super) fn profile_shortcuts() -> bool {
    crate::foreground::LINUX_SESSION.wayland
}

pub(super) fn scan(usage: u8) -> Option<u8> {
    u8::try_from(code(usage)? + 8).ok()
}
fn key_pressed(keys: &[u8; 32], key: u8) -> bool {
    keys[usize::from(key) / 8] & (1 << (key % 8)) != 0
}
fn check_display(display: &str) -> Result<()> {
    ensure!(
        crate::foreground::x11::local_display(display),
        "Local key playback requires a local X11 session"
    );
    Ok(())
}
pub(super) fn preflight_pairs() -> Result<()> {
    // This check never opens a server connection or grabs a key.
    if crate::foreground::LINUX_SESSION.wayland {
        ensure!(
            crate::games::wayland::available(),
            "Wayland needs a compatible focus provider. On GNOME or KDE, enable UnSynapsed Focus."
        );
        return Ok(());
    }
    check_display(&std::env::var("DISPLAY").unwrap_or_default())
}
struct WindowKeys {
    target: Target,
    window: Window,
    root: Window,
    conn: RustConnection,
    pairs: State,
    failed_swap: Option<u8>,
    switches: BTreeMap<u8, u8>,
    macro_keys: blackwidow::Keys,
    buttons: BTreeMap<u8, u8>,
    chord: BTreeMap<u8, bool>,
}
impl WindowKeys {
    fn new(target: &Target, config: &Config) -> Result<Self> {
        let display = std::env::var("DISPLAY").unwrap_or_default();
        check_display(&display)?;
        let (conn, idx) = x11rb::connect(Some(&format!("unix/{display}")))?;
        let window = Window::try_from(target.window)?;
        let root = conn.setup().roots[idx].root;
        ensure!(
            window != root && window != 0 && target.focused(),
            "Select the game window"
        );
        let mut buttons = BTreeMap::new();
        let mut mask = EventMask::FOCUS_CHANGE | EventMask::STRUCTURE_NOTIFY;
        for &u in config.sources() {
            if let Some(id) = Button::x_button(u) {
                buttons.insert(id, u);
            } else {
                mask |= EventMask::KEY_RELEASE;
            }
        }
        // The new connection only observes releases on this X window.
        // They go directly to the game and can restore a still-held key.
        conn.change_window_attributes(window, &ChangeWindowAttributesAux::new().event_mask(mask))?
            .check()?;
        for &button in buttons.keys() {
            conn.grab_button(
                false,
                window,
                EventMask::BUTTON_PRESS | EventMask::BUTTON_RELEASE | EventMask::POINTER_MOTION,
                GrabMode::SYNC,
                GrabMode::ASYNC,
                0u32,
                0u32,
                button.into(),
                ModMask::ANY,
            )?
            .check()
            .context("This mouse button is already in use by the game")?;
        }
        let macro_keys = blackwidow::Keys::open(config.legacy_macros())?;
        let mut switches = BTreeMap::new();
        for &usage in config.sources().filter(|&&k| !Button::source(k)) {
            if macro_keys.handles(usage) {
                // hid-razer already removed these from X11. Do not also
                // take F13–F17 from an unrelated keyboard in this window.
                continue;
            }
            let key = scan(usage).context("Unsupported X11 key")?;
            ensure!(
                switches.insert(key, usage).is_none(),
                "These keys share a keycode on this desktop"
            );
            // Any modifier includes Shift, Caps lock, etc. Replay preserves
            // the original modifiers and delivers unaltered events normally.
            conn.grab_key(
                false,
                window,
                ModMask::ANY,
                key,
                GrabMode::ASYNC,
                GrabMode::SYNC,
            )?
            .check()
            .context("A paired key is already in use in this game")?;
        }
        let mut pairs = State::open(config, target)?;
        if !switches.is_empty() {
            let pressed = conn.query_keymap()?.reply()?.keys;
            pairs.inherited.extend(
                switches
                    .iter()
                    .filter_map(|(&key, &usage)| key_pressed(&pressed, key).then_some(usage)),
            );
        }
        Ok(Self {
            target: target.clone(),
            window,
            root,
            conn,
            pairs,
            failed_swap: None,
            switches,
            macro_keys,
            buttons,
            chord: BTreeMap::new(),
        })
    }
    fn edge(&self, mut e: KeyPressEvent, usage: u8, pressed: bool) -> Result<()> {
        e.detail = scan(usage).context("Unsupported X11 key")?;
        e.response_type = if pressed {
            KEY_PRESS_EVENT
        } else {
            KEY_RELEASE_EVENT
        };
        let mask = if pressed {
            EventMask::KEY_PRESS
        } else {
            EventMask::KEY_RELEASE
        };
        e.event = self.window;
        self.conn.send_event(false, self.window, mask, e)?;
        Ok(())
    }
    fn event(&mut self, event: Event) -> Result<bool> {
        match event {
            Event::ButtonPress(e) if e.response_type == BUTTON_PRESS_EVENT => {
                let consume = self
                    .buttons
                    .get(&e.detail)
                    .is_some_and(|&u| self.pairs.button(u, true) == Change::Consume);
                // X can only start a passive grab on the *first* button.
                // Keep that grab for the chord to catch e.g. Hypershift +
                // right click. Forward motion and unrelated buttons unchanged.
                if self.chord.is_empty() {
                    if consume {
                        self.conn.allow_events(Allow::ASYNC_POINTER, e.time)?;
                        self.chord.insert(e.detail, true);
                    } else {
                        if let Some(&u) = self.buttons.get(&e.detail) {
                            self.pairs.button(u, false);
                        }
                        self.conn.allow_events(Allow::REPLAY_POINTER, e.time)?;
                    }
                } else {
                    self.chord.insert(e.detail, consume);
                    if !consume {
                        self.conn
                            .send_event(false, self.window, EventMask::BUTTON_PRESS, e)?;
                    }
                }
                self.conn.flush()?;
            }
            Event::ButtonRelease(e) if e.response_type == BUTTON_RELEASE_EVENT => {
                if let Some(consumed) = self.chord.remove(&e.detail) {
                    if let Some(&u) = self.buttons.get(&e.detail) {
                        self.pairs.button(u, false);
                    }
                    if !consumed {
                        self.conn
                            .send_event(false, self.window, EventMask::BUTTON_RELEASE, e)?;
                        self.conn.flush()?;
                    }
                }
            }
            Event::MotionNotify(e)
                if e.response_type == MOTION_NOTIFY_EVENT && !self.chord.is_empty() =>
            {
                self.conn.send_event(
                    false,
                    self.window,
                    EventMask::POINTER_MOTION | EventMask::BUTTON_MOTION,
                    e,
                )?;
                self.conn.flush()?;
            }
            Event::KeyPress(e) if e.response_type == KEY_PRESS_EVENT => {
                let mut replay = true;
                if let Some(&usage) = self.switches.get(&e.detail) {
                    match self.pairs.change(usage, true) {
                        Change::Swap { up, .. } => {
                            self.failed_swap = Some(up);
                            self.edge(e, up, false)?;
                        }
                        Change::Consume => replay = false,
                        Change::Pass => {}
                    }
                }
                if replay {
                    self.conn.allow_events(Allow::REPLAY_KEYBOARD, e.time)?;
                } else {
                    self.conn.ungrab_keyboard(e.time)?;
                }
                self.conn.flush()?;
                self.failed_swap = None;
            }
            Event::KeyRelease(e) if e.response_type == KEY_RELEASE_EVENT => {
                if let Some(&usage) = self.switches.get(&e.detail) {
                    // Core X11 auto-repeat can deliver a release/press
                    // pair while the selected key is still physically down.
                    let held = key_pressed(&self.conn.query_keymap()?.reply()?.keys, e.detail);
                    if !held && let Change::Swap { down, .. } = self.pairs.change(usage, false) {
                        self.edge(e, down, true)?;
                        self.conn.flush()?;
                    }
                }
            }
            Event::FocusOut(e) if e.mode == NotifyMode::NORMAL => return Ok(false),
            Event::DestroyNotify(e) if e.window == self.window => {
                // Never address a destroyed window, even if its XID is reused.
                self.window = 0;
                return Ok(false);
            }
            Event::UnmapNotify(_) => return Ok(false),
            Event::Error(_) => bail!("X11 stopped key playback for this window"),
            _ => {}
        }
        Ok(true)
    }
    fn run(mut self, rx: mpsc::Receiver<()>) -> Result<()> {
        let result = self.listen(rx);
        self.release().and(result)
    }
    fn listen(&mut self, rx: mpsc::Receiver<()>) -> Result<()> {
        let mut heartbeat = Instant::now();
        let mut check = Instant::now();
        'poll: loop {
            while let Some(event) = self.conn.poll_for_event()? {
                if !self.event(event)? {
                    break 'poll;
                }
            }
            if !self.macro_keys.drain(&self.target, &mut self.pairs)? {
                break;
            }
            if check.elapsed() >= Duration::from_millis(60) {
                if !self.target.focused() || !self.pairs.routing.healthy() {
                    break;
                }
                check = Instant::now();
            }
            match rx.recv_timeout(Duration::from_millis(2)) {
                Ok(()) => heartbeat = Instant::now(),
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
                Err(mpsc::RecvTimeoutError::Timeout)
                    if heartbeat.elapsed() > Duration::from_secs(4) =>
                {
                    break;
                }
                _ => {}
            }
        }
        Ok(())
    }
}
// A secondary button can be forwarded while another button owns the grab.
// If focus changes mid-chord, the real release may go to a different window.
fn pending_button_releases(
    chord: &BTreeMap<u8, bool>,
    window: Window,
    pointer: QueryPointerReply,
) -> impl Iterator<Item = ButtonReleaseEvent> {
    // X11 reports state immediately before each release. The physical
    // buttons may already be up by the time we query the pointer.
    let bit = |detail: u8| match detail {
        1..=5 => u16::from(KeyButMask::BUTTON1) << (detail - 1),
        _ => 0, // Extended buttons have no bit in the core protocol.
    };
    let mut mask = u16::from(pointer.mask);
    for (&detail, &consumed) in chord {
        if consumed {
            mask &= !bit(detail);
        } else {
            mask |= bit(detail);
        }
    }
    chord.iter().filter_map(move |(&detail, &consumed)| {
        if consumed {
            return None;
        }
        let state = KeyButMask::from(mask);
        mask &= !bit(detail);
        Some(ButtonReleaseEvent {
            response_type: BUTTON_RELEASE_EVENT,
            detail,
            root: pointer.root,
            event: window,
            same_screen: pointer.same_screen,
            state,
            root_x: pointer.root_x,
            root_y: pointer.root_y,
            event_x: pointer.win_x,
            event_y: pointer.win_y,
            ..Default::default()
        })
    })
}
impl WindowKeys {
    fn release(&mut self) -> Result<()> {
        let window = std::mem::take(&mut self.window);
        if window == 0 {
            return self.pairs.routing.finish();
        }
        let root = self.root;
        let mut result = Ok(());
        if self.chord.values().any(|&consumed| !consumed) {
            let pointer = self
                .conn
                .query_pointer(window)
                .ok()
                .and_then(|request| request.reply().ok())
                .unwrap_or(QueryPointerReply {
                    root,
                    same_screen: true,
                    ..Default::default()
                });
            for event in pending_button_releases(&self.chord, window, pointer) {
                let send = || -> Result<()> {
                    self.conn
                        .send_event(false, window, EventMask::BUTTON_RELEASE, event)?
                        .check()?;
                    Ok(())
                };
                result = result.and(send());
            }
        }
        let _ = self.conn.ungrab_keyboard(0u32);
        if !self.buttons.is_empty() {
            let _ = self.conn.ungrab_pointer(0u32);
            for &b in self.buttons.keys() {
                let _ = self.conn.ungrab_button(b.into(), window, ModMask::ANY);
            }
        }
        for &k in self.switches.keys() {
            let _ = self.conn.ungrab_key(k, window, ModMask::ANY);
        }
        // Wait for the X server to process each final release before
        // dropping the connection. Surface failures to the session owner.
        let output = self.pairs.finish_output(self.failed_swap.take(), |usage| {
            let event = KeyReleaseEvent {
                response_type: KEY_RELEASE_EVENT,
                detail: scan(usage).context("Unsupported X11 key")?,
                event: window,
                root,
                same_screen: true,
                ..Default::default()
            };
            self.conn
                .send_event(false, window, EventMask::KEY_RELEASE, event)?
                .check()?;
            Ok(())
        });
        // A release just forwarded by listen() can still be pending when
        // there were no additional held pairs to release above.
        self.conn.get_input_focus()?.reply()?;
        result.and(output)
    }
}
impl Drop for WindowKeys {
    fn drop(&mut self) {
        let _ = self.release();
    }
}
pub(super) struct Guard {
    pub(super) filter: Option<wayland::Filter>,
    driver_enabled: bool,
    ping: Option<mpsc::SyncSender<()>>,
    thread: Option<thread::JoinHandle<Result<()>>>,
}
#[cfg(test)]
pub(super) fn finished_guard() -> Guard {
    Guard {
        driver_enabled: false,
        filter: None,
        ping: None,
        thread: None,
    }
}
#[cfg(test)]
pub(super) fn declining_guard() -> Guard {
    // Exercise the real release and join path without an X11 connection.
    let (tx, rx) = mpsc::sync_channel(1);
    Guard {
        driver_enabled: false,
        filter: None,
        ping: Some(tx),
        thread: Some(thread::spawn(move || {
            while rx.recv().is_ok() {}
            bail!("declined release")
        })),
    }
}
impl Guard {
    pub(super) fn legacy_macros_enabled(&self) -> bool {
        self.driver_enabled
    }
    pub(super) fn start(target: &Target, config: &Config) -> Result<Self> {
        if crate::foreground::LINUX_SESSION.wayland {
            let owner = wayland::Mappings::open(target, config)?;
            return Self::launch(owner.native_macros(), Some(owner.filter()), move |rx| {
                owner.run(rx)
            });
        }
        let owner = WindowKeys::new(target, config)?;
        Self::launch(owner.macro_keys.driver_enabled, None, move |rx| {
            owner.run(rx)
        })
    }
    fn launch(
        driver_enabled: bool,
        filter: Option<wayland::Filter>,
        run: impl FnOnce(mpsc::Receiver<()>) -> Result<()> + Send + 'static,
    ) -> Result<Self> {
        let (ping, rx) = mpsc::sync_channel(1);
        let handle = thread::Builder::new()
            .name("game pair keys".into())
            .spawn(crate::catalog::units::scoped(move || run(rx)))?;
        Ok(Self {
            driver_enabled,
            filter,
            ping: Some(ping),
            thread: Some(handle),
        })
    }
    pub(super) fn finish(&mut self) -> Result<()> {
        self.ping.take();
        if let Some(t) = self.thread.take() {
            t.join()
                .map_err(|_| anyhow::anyhow!("Linux key playback stopped"))??;
        }
        Ok(())
    }
    pub(super) fn running(&mut self) -> Result<bool> {
        if let Some(t) = &self.thread
            && !t.is_finished()
        {
            if let Some(p) = &self.ping {
                let _ = p.try_send(());
            }
            return Ok(true);
        }
        self.finish()?;
        Ok(false)
    }
}
impl Drop for Guard {
    fn drop(&mut self) {
        let _ = self.finish();
    }
}

#[test]
fn inherited_key_state_is_limited_to_the_requested_keycode() {
    for selected in 0..=u8::MAX {
        let mut keys = [0; 32];
        keys[usize::from(selected) / 8] = 1 << (selected % 8);
        for key in 0..=u8::MAX {
            assert_eq!(key_pressed(&keys, key), key == selected);
        }
    }
}

#[test]
fn pair_preflight_requires_the_same_local_session_as_focus_tracking() {
    for name in ["", "host:0", "localhost:10", ":not-a-display"] {
        assert!(check_display(name).is_err());
    }
    // A valid DISPLAY can also belong to XWayland.
    assert_eq!(
        check_display(":0").is_ok(),
        !crate::foreground::LINUX_SESSION.wayland
    );
}

#[test]
fn cancellation_releases_only_outstanding_forwarded_buttons_to_the_game() {
    let mut chord = BTreeMap::from([(4, true), (1, false), (2, false), (3, false), (8, false)]);
    chord.remove(&2);
    let modifiers = KeyButMask::SHIFT | KeyButMask::CONTROL;
    let pointer = QueryPointerReply {
        root: 9,
        win_x: 43,
        win_y: 72,
        mask: modifiers | KeyButMask::BUTTON1 | KeyButMask::BUTTON4,
        ..Default::default()
    };
    let events = pending_button_releases(&chord, 42, pointer)
        .map(|e| {
            assert_eq!(e.response_type, BUTTON_RELEASE_EVENT);
            assert_eq!((e.root, e.event, e.event_x, e.event_y), (9, 42, 43, 72));
            (e.detail, e.state)
        })
        .collect::<Vec<_>>();
    assert_eq!(
        events,
        [
            (1, modifiers | KeyButMask::BUTTON1 | KeyButMask::BUTTON3),
            (3, modifiers | KeyButMask::BUTTON3),
            (8, modifiers),
        ]
    );
}
