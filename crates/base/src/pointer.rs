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

/// File conversion needs only the X11 root dimensions. It must still work
/// when the desktop has no active window or the pointer is on another screen.
#[cfg(target_os = "linux")]
pub fn screen_size() -> Option<[i32; 2]> {
    use x11rb::protocol::xproto::ConnectionExt;
    crate::foreground::x11::query(|d| {
        let root = d.conn.get_geometry(d.root)?.reply()?;
        Ok(Some([root.width.into(), root.height.into()]))
    })
}

// A float-to-integer cast would turn NaN into a real position at the edge
// of the screen. Validate the whole sample before converting any part of it.
#[cfg(any(target_os = "macos", test))]
pub(crate) fn mac_coordinates<const N: usize>(values: [f64; N]) -> Option<[i32; N]> {
    let range = f64::from(i32::MIN)..=f64::from(i32::MAX);
    values
        .iter()
        .all(|v| range.contains(v))
        .then(|| values.map(|v| v as i32))
}

/// Display dimensions are available independently of Accessibility access.
#[cfg(target_os = "macos")]
pub fn screen_size() -> Option<[i32; 2]> {
    use objc2_core_graphics::{CGDisplayBounds, CGMainDisplayID};
    let bounds = CGDisplayBounds(CGMainDisplayID());
    let size = mac_coordinates([bounds.size.width, bounds.size.height])?;
    size.iter().all(|n| *n > 0).then_some(size)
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

#[cfg(any(target_os = "linux", test))]
fn x11_point(root: u32, source: u32, same_screen: bool, x: i16, y: i16) -> Option<[i32; 2]> {
    (same_screen && root == source).then_some([x.into(), y.into()])
}

#[cfg(target_os = "linux")]
fn platform() -> Option<Geometry> {
    if crate::foreground::LINUX_SESSION.wayland {
        return PROVIDER.get()?();
    }
    use x11rb::protocol::xproto::*;
    crate::foreground::x11::query(|d| {
        let pointer = d.conn.query_pointer(d.root)?.reply()?;
        let Some(cursor) = x11_point(
            d.root,
            pointer.root,
            pointer.same_screen,
            pointer.root_x,
            pointer.root_y,
        ) else {
            return Ok(None);
        };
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
        let Some([left, top]) = x11_point(
            d.root,
            bounds.root,
            origin.same_screen,
            origin.dst_x,
            origin.dst_y,
        ) else {
            return Ok(None);
        };
        Ok(Some(Geometry {
            origin: [0; 2],
            screen: [root.width.into(), root.height.into()],
            cursor,
            window: [left, top, bounds.width.into(), bounds.height.into()],
        }))
    })
}
#[cfg(target_os = "macos")]
fn platform() -> Option<Geometry> {
    use objc2_core_graphics::CGEvent;
    let event = CGEvent::new(None)?;
    let p = CGEvent::location(Some(&event));
    Some(Geometry {
        screen: screen_size()?,
        window: crate::foreground::macos::focused_bounds()?,
        cursor: mac_coordinates([p.x.round(), p.y.round()])?,
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mac_samples_reject_invalid_points_instead_of_moving_to_an_edge() {
        assert_eq!(
            mac_coordinates([-1.5, 100.0].map(f64::round)),
            Some([-2, 100])
        );
        assert_eq!(mac_coordinates([-1.5, 100.0]), Some([-1, 100]));
        for invalid in [
            f64::NAN,
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::from(i32::MAX) + 1.0,
        ] {
            assert_eq!(mac_coordinates([invalid, 2.0]), None);
            assert_eq!(mac_coordinates([1.0, invalid]), None);
        }
    }

    #[test]
    fn x11_coordinates_must_belong_to_the_playback_screen() {
        assert_eq!(x11_point(7, 7, true, -5, 42), Some([-5, 42]));
        assert_eq!(x11_point(7, 8, true, 5, 42), None);
        assert_eq!(x11_point(7, 7, false, 5, 42), None);
        assert_eq!(x11_point(7, 8, false, 5, 42), None);
    }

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
