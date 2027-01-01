//! A Carbon press and a playback worker may ask about the same AX window
//! on different threads. Keep one comparable window and issue a fresh token
//! whenever the observed focus changes, even within the same application.

// AXError.h. Only an explicitly missing window permits mouse-only fallback.
const ATTRIBUTE_UNSUPPORTED: i32 = -25205;
const NOT_IMPLEMENTED: i32 = -25208;
const NO_VALUE: i32 = -25212;

pub(super) fn fullscreen(value: Result<bool, i32>) -> Option<bool> {
    match value {
        Ok(full) => Some(full),
        // Ordinary windows need not export AXFullScreen. A failed query,
        // however, must not end Gaming Mode or revert Smart Polling.
        Err(ATTRIBUTE_UNSUPPORTED | NOT_IMPLEMENTED | NO_VALUE) => Some(false),
        Err(_) => None,
    }
}

pub(super) fn bounds(rect: [f64; 4]) -> Option<[i32; 4]> {
    let rect = crate::pointer::mac_coordinates(rect)?;
    (rect[2] > 0 && rect[3] > 0).then_some(rect)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Focus {
    Window(u64),
    MouseApp(i32),
}

impl Focus {
    pub fn window(self) -> Option<u64> {
        match self {
            Self::Window(window) => Some(window),
            Self::MouseApp(_) => None,
        }
    }

    pub fn mouse_app(self) -> Option<i32> {
        match self {
            Self::MouseApp(pid) => Some(pid),
            Self::Window(_) => None,
        }
    }
}

pub(super) struct Identity<W> {
    last: Option<(i32, W)>,
    token: u32,
}

impl<W: PartialEq> Identity<W> {
    pub(super) const fn new() -> Self {
        Self {
            last: None,
            token: 0,
        }
    }

    pub(super) fn observe(&mut self, sample: Option<(i32, Result<W, i32>)>) -> Option<Focus> {
        // Losing the focus query invalidates the old token. A timeout,
        // denied permission or malformed reply is not a windowless app.
        let previous = self.last.take();
        let (pid, result) = sample.filter(|(pid, _)| *pid > 0)?;
        let window = match result {
            Ok(window) => window,
            // kAXErrorAttributeUnsupported and kAXErrorNoValue for
            // AXFocusedWindow only. Never give this target to a macro.
            Err(ATTRIBUTE_UNSUPPORTED | NO_VALUE) => return Some(Focus::MouseApp(pid)),
            Err(_) => return None,
        };
        if !previous.is_some_and(|(p, prior)| p == pid && prior == window) {
            self.token = self.token.checked_add(1)?;
        }
        self.last = Some((pid, window));
        // The application lookup and selected game input use the high word.
        Some(Focus::Window(
            (u64::from(pid as u32) << 32) | u64::from(self.token),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_fullscreen_support_differs_from_a_failed_focus_query() {
        for full in [true, false] {
            assert_eq!(fullscreen(Ok(full)), Some(full));
        }
        for unsupported in [-25205, -25208, -25212] {
            assert_eq!(fullscreen(Err(unsupported)), Some(false));
        }
        for failed in [-25204, -25211, -25202, -25200] {
            assert_eq!(fullscreen(Err(failed)), None);
        }
    }

    #[test]
    fn ax_geometry_preserves_negative_origins_and_rejects_invalid_values() {
        let valid = [-50.5, 30.25, 1280.0, 910.0];
        assert_eq!(bounds(valid), Some([-50, 30, 1280, 910]));
        for i in 0..4 {
            for invalid in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, 1e20] {
                let mut rect = valid;
                rect[i] = invalid;
                assert_eq!(bounds(rect), None);
            }
        }
        assert_eq!(bounds([0.0, 0.0, 0.0, 1.0]), None);
        assert_eq!(bounds([0.0, 0.0, 1.0, -1.0]), None);
    }

    #[test]
    fn ax_window_identity_uses_equality_even_with_colliding_hashes() {
        // Separate AX references can denote the same window. Conversely
        // two different windows in the same process can share a CFHash.
        #[derive(PartialEq)]
        struct Window {
            hash: u32,
            id: u32,
        }
        let mut state = Identity::new();
        let query = |pid, id| Some((pid, Ok(Window { hash: 7, id })));
        let first = state.observe(query(42, 1));
        assert_eq!(state.observe(query(42, 1)), first);
        assert!(matches!(first, Some(Focus::Window(w)) if w >> 32 == 42));
        let second = state.observe(query(42, 2));
        assert_ne!(second, first);
        assert_ne!(state.observe(query(42, 1)), first);
        assert_ne!(state.observe(query(43, 1)), first);
    }

    #[test]
    fn ax_mouse_fallback_requires_an_explicitly_missing_window() {
        let mut state = Identity::new();
        let query = Some((42, Ok(9)));
        let first = state.observe(query);
        assert!(first.and_then(Focus::window).is_some());
        assert!(first.and_then(Focus::mouse_app).is_none());
        for error in [-25204, -25211, -25200, -25208] {
            assert_eq!(state.observe(Some((42, Err(error)))), None);
        }
        assert_ne!(state.observe(query), first);
        assert_eq!(state.observe(None), None);
        assert_eq!(state.observe(Some((0, Err(-25212)))), None);
        for error in [-25212, -25205] {
            let focus = state.observe(Some((42, Err(error))));
            assert_eq!(focus.and_then(Focus::mouse_app), Some(42));
            assert_eq!(focus.and_then(Focus::window), None);
        }
        assert!(matches!(state.observe(query), Some(Focus::Window(_))));
        state.token = u32::MAX;
        assert_eq!(state.observe(Some((42, Ok(10)))), None);
        assert_eq!(state.observe(query), None);
    }
}
