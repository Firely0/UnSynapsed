//! Hyprland handles a socket-1 batch synchronously. Use a single request
//! for window, monitor and cursor, only while an input lease needs them.
//! Parse JSON values, never split the reply on text inside a window title.
use super::{Snapshot, View};
use anyhow::{Result, ensure};
use serde::Deserialize;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::UnixStream,
};

const FOCUS: &[u8] = b"j/activewindow";
const GEOMETRY: &[u8] = b"[[BATCH]]j/activewindow;j/monitors;j/cursorpos";
const LIMIT: u64 = 1024 * 1024;

pub(super) async fn query(mut socket: UnixStream, pointer: bool) -> Result<Snapshot> {
    socket
        .write_all(if pointer { GEOMETRY } else { FOCUS })
        .await?;
    let mut bytes = Vec::new();
    socket.take(LIMIT).read_to_end(&mut bytes).await?;
    ensure!(bytes.len() < LIMIT as usize);
    decode(&bytes, pointer)
}

#[derive(Deserialize)]
struct Window {
    address: Option<String>,
    fullscreen: Option<Mode>,
    mapped: Option<bool>,
    hidden: Option<bool>,
    pid: Option<i32>,
    monitor: Option<i32>,
    at: Option<[i32; 2]>,
    size: Option<[i32; 2]>,
}
#[derive(Deserialize)]
#[serde(untagged)]
enum Mode {
    Legacy(bool),
    Mode(u8),
}
impl Mode {
    fn full(self) -> Option<bool> {
        match self {
            Self::Legacy(full) => Some(full),
            // The internal state is a bit mask. Maximized is 1. A client
            // may deliberately see a different state in fullscreenClient.
            Self::Mode(n @ 0..=3) => Some(n & 2 != 0),
            _ => None,
        }
    }
}

#[derive(Deserialize)]
struct Monitor {
    id: i32,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    scale: f64,
    transform: u8,
    focused: bool,
    #[serde(rename = "dpmsStatus")]
    enabled: bool,
    #[serde(rename = "mirrorOf")]
    mirror: String,
}
#[derive(Deserialize)]
struct Point {
    x: i32,
    y: i32,
}

fn address(s: &str) -> Option<u64> {
    if s.len() > 16 || !s.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    u64::from_str_radix(s, 16).ok().filter(|n| *n != 0)
}

// Socket 2 reports bare hexadecimal addresses, unlike j/activewindow.
// Don't let text following an event name (e.g. a title) become an event.
pub(super) fn focus_changed(bytes: &[u8], active: Option<View>) -> bool {
    let kind = bytes.split(|&b| b == b'>').next().unwrap_or_default();
    match kind {
        b"closewindow" | b"minimize" | b"minimized" => {
            let event_id = bytes[kind.len()..]
                .strip_prefix(b">>")
                .and_then(|arg| arg.split(|&b| b == b',').next())
                .and_then(|arg| std::str::from_utf8(arg).ok())
                .and_then(|s| address(s.strip_prefix("0x").unwrap_or(s)));
            event_id
                .zip(active.and_then(|v| v.id))
                .is_none_or(|(a, b)| a == b)
        }
        b"activewindow" | b"activewindowv2" | b"focusedmon" | b"focusedmonv2" | b"workspace"
        | b"workspacev2" | b"fullscreen" | b"activespecial" | b"activespecialv2"
        | b"lockgroups" => true,
        _ => false,
    }
}

fn decode(reply: &[u8], pointer: bool) -> Result<Snapshot> {
    let mut d = serde_json::Deserializer::from_slice(reply);
    let window = Window::deserialize(&mut d)?;
    let view = window
        .pid
        .filter(|pid| *pid > 0 && window.mapped == Some(true) && window.hidden == Some(false))
        .map(|pid| View {
            pid,
            id: window
                .address
                .as_deref()
                .and_then(|s| s.strip_prefix("0x"))
                .and_then(address),
            fullscreen: window.fullscreen.and_then(Mode::full),
        });
    if !pointer {
        d.end()?;
        return Ok((view, None));
    }
    let position = (|| {
        view?.id?;
        let displays = Vec::<Monitor>::deserialize(&mut d).ok()?;
        let cursor = Point::deserialize(&mut d).ok()?;
        d.end().ok()?;
        let mut active = displays.iter().filter(|m| m.focused);
        let m = active.next()?;
        if active.next().is_some()
            || m.id != window.monitor?
            || !m.enabled
            || m.transform > 7
            || m.mirror != "none"
            || !(0.25..=8.).contains(&m.scale)
        {
            return None;
        }
        let logical = |n: i32| {
            let size = f64::from(n) / m.scale;
            ((1.0..=131072.0).contains(&size) && (size - size.round()).abs() < 1e-6)
                .then(|| size.round() as i32)
        };
        let mut size = [logical(m.width)?, logical(m.height)?];
        if m.transform & 1 != 0 {
            size.swap(0, 1);
        }
        let [x, y] = window.at?;
        let [w, h] = window.size?;
        Some([m.x, m.y, size[0], size[1], x, y, w, h, cursor.x, cursor.y])
    })();
    Ok((view, position))
}

#[cfg(test)]
mod tests {
    use super::*;
    const WINDOW: &str = r#"{"mapped":true,"hidden":false,"pid":42,"address":"0xc","monitor":1,"at":[-1000,180],"size":[520,790],"title":"\n\n\n{}"}"#;
    const MONITOR: &str = r#"{"id":1,"focused":true,"x":-1080,"y":0,"width":3840,"height":2160,"scale":2.0,"transform":1,"dpmsStatus":true,"mirrorOf":"none"}"#;
    #[test]
    fn unrelated_close_and_minimize_do_not_cancel_input() {
        let view = Some(View {
            pid: 4,
            id: Some(15),
            fullscreen: Some(false),
        });
        let changed = |s: &str| focus_changed(s.as_bytes(), view);
        assert!(!changed("closewindow>>10"));
        assert!(!changed("minimized>>0x10,1"));
        assert!(!changed("windowtitlev2>>f,closewindow>>f"));
        for s in [
            "activewindowv2>>f",
            "fullscreen>>0",
            "closewindow>>0",
            "closewindow>>",
            "closewindow>>f",
            "minimized>>0xf,1",
            "closewindow>>garbage",
            "focusedmonv2>>monitor,1",
        ] {
            assert!(changed(s), "{s}");
        }
        assert!(focus_changed(b"closewindow>>10", None));
    }

    #[test]
    fn position_requires_one_matching_display_and_complete_reply() {
        let batch =
            |display: &str| format!("{WINDOW}\n\n\n[{display}]\n\n\n{{\"x\":-800,\"y\":340}}");
        let reply = batch(MONITOR);
        let (view, p) = decode(reply.as_bytes(), true).unwrap();
        assert_eq!(view.unwrap().id, Some(12));
        assert_eq!(
            p.unwrap(),
            [-1080, 0, 1080, 1920, -1000, 180, 520, 790, -800, 340]
        );
        assert!(decode(reply.as_bytes(), false).is_err());
        for incomplete in [
            batch(&format!("{MONITOR},{MONITOR}")),
            batch(""),
            reply.replace("\"id\":1", "\"id\":2"),
            reply.replace("\"scale\":2.0", "\"scale\":1.37"),
            reply.replace("\"none\"", "\"eDP-1\""),
            format!("{reply}{{}}"),
            WINDOW.to_owned(),
        ] {
            assert_eq!(decode(incomplete.as_bytes(), true).unwrap(), (view, None));
        }
    }
}
