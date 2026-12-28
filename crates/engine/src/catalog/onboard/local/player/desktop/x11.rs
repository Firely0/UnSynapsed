//! Explicit desktop shortcuts use the same local display as their registered
//! accelerator. They must never create a seat-wide virtual input device.
use super::*;
use x11rb::{
    connection::Connection,
    protocol::{xproto::*, xtest::ConnectionExt as _},
    rust_connection::RustConnection,
};

pub(super) struct Desktop {
    conn: RustConnection,
    root: Window,
    button6: Option<u8>,
    game: Option<(Window, Vec<u8>)>,
}
impl Desktop {
    pub(super) fn open() -> Result<Self> {
        let display = std::env::var("DISPLAY").unwrap_or_default();
        ensure!(
            foreground::x11::local_display(&display),
            "Choose a local X11 desktop to use desktop shortcuts."
        );
        let (conn, n) = x11rb::connect(Some(&format!("unix/{display}")))?;
        let root = conn.setup().roots[n].root;
        conn.xtest_get_version(2, 2)?
            .reply()
            .context("This X11 server does not support desktop playback")?;
        Ok(Self {
            conn,
            root,
            button6: None,
            game: None,
        })
    }
    pub(super) fn prepare_button6(&mut self) -> Result<()> {
        let mapping = self.conn.get_pointer_mapping()?.reply()?.map;
        self.button6 =
            Some(output::x11_button6(&mapping).context(
                "This X11 desktop has no pointer mapping for button 10 (Mouse Button 6).",
            )?);
        Ok(())
    }
    pub(super) fn game(mut self, window: u64, muted: &[u8]) -> Result<Self> {
        let window = Window::try_from(window)?;
        ensure!(window != 0 && window != self.root, "Choose a game first");
        self.game = Some((window, muted.to_vec()));
        Ok(self)
    }
    // XTest would hit the game's own passive grab again. Send a key that
    // doubles as its own output directly to the selected game, once.
    fn grabbed(&self, window: Window, k: u8, down: bool) -> Result<()> {
        let detail = u8::try_from(crate::keycodes::code(k).context("Unmapped key")? + 8)?;
        let position = self.conn.query_pointer(window)?.reply()?;
        let event = KeyPressEvent {
            detail,
            response_type: if down {
                KEY_PRESS_EVENT
            } else {
                KEY_RELEASE_EVENT
            },
            root: self.root,
            event: window,
            same_screen: position.same_screen,
            state: position.mask,
            root_x: position.root_x,
            root_y: position.root_y,
            event_x: position.win_x,
            event_y: position.win_y,
            ..Default::default()
        };
        self.conn
            .send_event(
                false,
                window,
                if down {
                    EventMask::KEY_PRESS
                } else {
                    EventMask::KEY_RELEASE
                },
                event,
            )?
            .check()?;
        Ok(())
    }
    fn mapped_button(&self, window: Window, detail: u8, down: bool) -> Result<()> {
        let position = self.conn.query_pointer(window)?.reply()?;
        let event = ButtonPressEvent {
            detail,
            response_type: if down {
                BUTTON_PRESS_EVENT
            } else {
                BUTTON_RELEASE_EVENT
            },
            root: self.root,
            event: window,
            same_screen: position.same_screen,
            state: position.mask,
            root_x: position.root_x,
            root_y: position.root_y,
            event_x: position.win_x,
            event_y: position.win_y,
            ..Default::default()
        };
        self.conn
            .send_event(
                false,
                window,
                if down {
                    EventMask::BUTTON_PRESS
                } else {
                    EventMask::BUTTON_RELEASE
                },
                event,
            )?
            .check()?;
        Ok(())
    }
    fn input(&self, kind: u8, detail: u8, x: i16, y: i16) -> Result<()> {
        self.conn
            .xtest_fake_input(kind, detail, 0, self.root, x, y, 0)?
            .check()?;
        Ok(())
    }
    pub(super) fn keyboard(&self, code: Option<u16>, pressed: bool) -> Result<()> {
        let key = code
            .and_then(|c| u8::try_from(c + 8).ok())
            .context("This shortcut key has no X11 mapping")?;
        ensure!(
            (self.conn.setup().min_keycode..=self.conn.setup().max_keycode).contains(&key),
            "X11 key unavailable"
        );
        self.input(
            if pressed {
                KEY_PRESS_EVENT
            } else {
                KEY_RELEASE_EVENT
            },
            key,
            0,
            0,
        )
    }
}
impl Sink for Desktop {
    fn send(&mut self, key: Key, down: bool) -> Result<()> {
        match key {
            Key::Pad(_) => anyhow::bail!("Controller output unavailable in macros"),
            Key::Keyboard(k) => {
                if let Some((window, muted)) = &self.game
                    && muted.contains(&k)
                {
                    self.grabbed(*window, k, down)
                } else {
                    self.keyboard(crate::keycodes::code(k), down)
                }
            }
            Key::Media(k) => self.keyboard(crate::keycodes::media_code(k), down),
            Key::Cursor(x, y) => {
                let r = self.conn.get_geometry(self.root)?.reply()?;
                let axis = |pos: u16, size: u16| {
                    i16::try_from(
                        (u32::from(pos) * u32::from(size.saturating_sub(1)) + 32767) / 65535,
                    )
                };
                self.input(
                    MOTION_NOTIFY_EVENT,
                    0,
                    axis(x, r.width)?,
                    axis(y, r.height)?,
                )
            }
            Key::Mouse(b) => {
                let id = match b {
                    1 => 1,
                    2 => 3,
                    3 => 2,
                    4 => 8,
                    5 => 9,
                    6 => self.button6.context("Mouse Button 6 was not configured.")?,
                    9 => 4,
                    10 => 5,
                    104 => 6,
                    105 => 7,
                    _ => bail!("Unknown mouse control"),
                };
                if let Some((window, muted)) = &self.game
                    && muted
                        .iter()
                        .any(|&u| crate::game_keys::pointer::Button::x_button(u) == Some(id))
                {
                    self.mapped_button(*window, id, down)?;
                    if down && key.pulse() {
                        self.mapped_button(*window, id, false)?;
                    }
                    return Ok(());
                }
                self.input(
                    if down {
                        BUTTON_PRESS_EVENT
                    } else {
                        BUTTON_RELEASE_EVENT
                    },
                    id,
                    0,
                    0,
                )?;
                if down && key.pulse() {
                    self.input(BUTTON_RELEASE_EVENT, id, 0, 0)?;
                }
                Ok(())
            }
        }
    }
}
