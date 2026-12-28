//! The portal identifies a native app by its desktop file. Registration
//! belongs to this peer and must precede the first portal method on it.
//! https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.host.portal.Registry.html
use std::collections::HashMap;
use zbus::{Connection, Error, zvariant::Value};

pub const APP_ID: &str = "io.github.remesis.UnSynapsed";
pub(crate) const SETUP: &str = "This desktop needs an app ID. Go to Settings > Devices > Wayland, add the portal entry and retry.";

pub(crate) async fn register(bus: &Connection) -> bool {
    // Older portals lack Registry. Sandboxed apps and some desktop
    // launchers already have an ID. Let the portal use its own identity
    // in those cases. Neither path grants access to any resource.
    let options = HashMap::<&str, Value<'_>>::new();
    bus.call_method(
        Some("org.freedesktop.portal.Desktop"),
        "/org/freedesktop/portal/desktop",
        Some("org.freedesktop.host.portal.Registry"),
        "Register",
        &(APP_ID, options),
    )
    .await
    .is_ok()
}

pub(crate) fn missing(error: &Error) -> bool {
    matches!(error, Error::MethodError(name, Some(detail), _)
        if name.as_str() == "org.freedesktop.portal.Error.NotAllowed"
            && detail.trim().trim_end_matches('.').eq_ignore_ascii_case("An app ID is required"))
}

// org.freedesktop.portal.Request.Response reserves 1 for user cancellation.
// A backend that cannot start a stream can return 2 even after approval.
// https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.Request.html
pub(crate) const FAILED: &str = "The desktop portal could not start this feature.";
pub(crate) const TIMED_OUT: &str = "The desktop portal did not respond in time. Try again.";

pub(crate) fn response(code: u32) -> Result<(), &'static str> {
    match code {
        0 => Ok(()),
        1 => Err("Desktop permission denied or cancelled."),
        _ => Err(FAILED),
    }
}
