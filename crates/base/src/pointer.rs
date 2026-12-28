//! Translate local pointer events using one playback origin. Never wrap a
//! negative monitor coordinate or clamp an out-of-bounds target into a click.
use anyhow::{Context, Result, ensure};
#[derive(Clone, Copy, Debug)]
pub struct Geometry {
    pub screen: [i32; 2],
    #[cfg(target_os = "linux")]
    pub origin: [i32; 2],
    pub window: [i32; 4],
    pub cursor: [i32; 2],
}
impl Geometry {
    fn position(self, x: i64, y: i64) -> Result<(u16, u16)> {
        let [w, h] = self.screen.map(i64::from);
        ensure!(
            (0..w).contains(&x) && (0..h).contains(&y),
            "Position is outside the primary display."
        );
        let scale = |p: i64, size: i64| ((p * 65535 + (size - 1) / 2) / (size - 1).max(1)) as u16;
        Ok((scale(x, w), scale(y, h)))
    }
    pub fn offset(self, x: i32, y: i32) -> Result<(u16, u16)> {
        self.position(
            i64::from(self.cursor[0]) + i64::from(x),
            i64::from(self.cursor[1]) + i64::from(y),
        )
    }
    pub fn foreground(self, x: u16, y: u16) -> Result<(u16, u16)> {
        let [left, top, w, h] = self.window.map(i64::from);
        ensure!(w > 0 && h > 0, "The foreground window is unavailable.");
        self.position(
            left + (i64::from(x) * (w - 1) + 32767) / 65535,
            top + (i64::from(y) * (h - 1) + 32767) / 65535,
        )
    }
}
pub fn current() -> Result<Geometry> {
    platform().context("No local desktop or active window is available for pointer playback.")
}
#[cfg(windows)]
fn platform() -> Option<Geometry> {
    use windows_sys::Win32::{
        Foundation::{POINT, RECT},
        UI::WindowsAndMessaging::*,
    };
    // SAFETY: Win32 writes into live local structures. No handles are retained.
    unsafe {
        let mut r = RECT::default();
        let mut p = POINT::default();
        let window = GetForegroundWindow();
        if window.is_null() || GetWindowRect(window, &mut r) == 0 || GetCursorPos(&mut p) == 0 {
            return None;
        }
        Some(Geometry {
            screen: [GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)],
            cursor: [p.x, p.y],
            window: [r.left, r.top, r.right - r.left, r.bottom - r.top],
        })
    }
}
#[cfg(target_os = "linux")]
type Provider = fn() -> Option<Geometry>;
#[cfg(target_os = "linux")]
static PROVIDER: std::sync::OnceLock<Provider> = std::sync::OnceLock::new();
#[cfg(target_os = "linux")]
pub fn install_wayland(provider: Provider) {
    let _ = PROVIDER.set(provider);
}
#[cfg(target_os = "linux")]
fn platform() -> Option<Geometry> {
    if crate::foreground::LINUX_SESSION.wayland {
        return PROVIDER.get()?();
    }
    use x11rb::protocol::xproto::*;
    crate::foreground::x11::query(|d| {
        let pointer = d.conn.query_pointer(d.root)?.reply()?;
        let root = d.conn.get_geometry(d.root)?.reply()?;
        let atom = d
            .conn
            .intern_atom(true, b"_NET_ACTIVE_WINDOW")?
            .reply()?
            .atom;
        if atom == 0 {
            return Ok(None);
        }
        let w = d
            .conn
            .get_property(false, d.root, atom, AtomEnum::WINDOW, 0, 1)?
            .reply()?;
        let Some(win) = w.value32().and_then(|mut v| v.next()).filter(|id| *id != 0) else {
            return Ok(None);
        };
        let bounds = d.conn.get_geometry(win)?.reply()?;
        let origin = d.conn.translate_coordinates(win, d.root, 0, 0)?.reply()?;
        Ok(Some(Geometry {
            origin: [0; 2],
            screen: [root.width.into(), root.height.into()],
            cursor: [pointer.root_x.into(), pointer.root_y.into()],
            window: [
                origin.dst_x.into(),
                origin.dst_y.into(),
                bounds.width.into(),
                bounds.height.into(),
            ],
        }))
    })
}
#[cfg(target_os = "macos")]
fn platform() -> Option<Geometry> {
    use objc2_core_graphics::{CGDisplayBounds, CGEvent, CGMainDisplayID};
    let bounds = CGDisplayBounds(CGMainDisplayID());
    let event = CGEvent::new(None)?;
    let p = CGEvent::location(Some(&event));
    Some(Geometry {
        screen: [bounds.size.width as i32, bounds.size.height as i32],
        window: crate::foreground::macos::focused_bounds()?,
        cursor: [p.x.round() as i32, p.y.round() as i32],
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn foreground_and_start_point_are_distinct_and_bounded() {
        let g = Geometry {
            #[cfg(target_os = "linux")]
            origin: [0; 2],
            screen: [1001, 501],
            window: [100, 50, 501, 251],
            cursor: [400, 200],
        };
        assert_eq!(g.offset(100, 50).unwrap(), (32768, 32768));
        assert_eq!(g.foreground(0, 0).unwrap(), g.offset(-300, -150).unwrap());
        assert_eq!(
            g.foreground(65535, 65535).unwrap(),
            g.offset(200, 100).unwrap()
        );
        assert!(g.offset(i32::MAX, 0).is_err());
        assert!(g.offset(-401, 0).is_err());
    }
}
