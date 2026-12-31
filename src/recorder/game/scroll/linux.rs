//! XI 2.1 delivers button detents even when the game grabs the pointer.
//! A separate connection does not change the toolkit's event selection.
use super::*;
use x11rb::{
    connection::Connection,
    protocol::{Event, xinput::*},
    rust_connection::RustConnection,
};
pub(super) struct Wheel {
    conn: RustConnection,
    window: Target,
}
impl Wheel {
    pub fn open(window: &Target) -> Result<Self> {
        let (conn, screen) = x11rb::connect(None)?;
        let version = conn.xinput_xi_query_version(2, 1)?.reply()?;
        ensure!(
            (version.major_version, version.minor_version) >= (2, 1),
            "Game wheel recording requires XInput 2.1."
        );
        let mask = EventMask {
            deviceid: 1,
            mask: vec![XIEventMask::RAW_BUTTON_PRESS],
        };
        conn.xinput_xi_select_events(conn.setup().roots[screen].root, &[mask])?
            .check()?;
        Ok(Self {
            conn,
            window: window.clone(),
        })
    }
    pub fn take(&mut self) -> Result<Vec<Pulse>> {
        let mut turns = Turns::default();
        ensure!(self.window.focused(), "The game window changed.");
        for _ in 0..1024 {
            let Some(event) = self.conn.poll_for_event()? else {
                break;
            };
            if let Event::XinputRawButtonPress(button) = event {
                match button.detail {
                    4 => turns.add(false, 1, 1, button.time),
                    5 => turns.add(false, -1, 1, button.time),
                    6 => turns.add(true, -1, 1, button.time),
                    7 => turns.add(true, 1, 1, button.time),
                    _ => {}
                }
            }
        }
        turns.take(None)
    }
}
