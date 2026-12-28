//! Read focus, fullscreen flags and per-pointer preferences.
//! Never match, log or persist titles, app IDs or command lines.
use super::*;
use anyhow::bail;
use serde::{Deserialize, de::IgnoredAny};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWriteExt, BufReader};

const MAX_TREE: usize = 4 * 1024 * 1024;
const MAX_LINE: u64 = 1024 * 1024;
type Events = BufReader<UnixStream>;

// sway-ipc(7) uses native byte order, including on big-endian machines.
async fn sway_request(socket: &mut UnixStream, kind: u32, payload: &[u8]) -> Result<()> {
    let mut frame = b"i3-ipc".to_vec();
    frame.extend_from_slice(&(payload.len() as u32).to_ne_bytes());
    frame.extend_from_slice(&kind.to_ne_bytes());
    frame.extend_from_slice(payload);
    socket.write_all(&frame).await?;
    Ok(())
}
async fn sway_frame(socket: &mut (impl AsyncRead + Unpin)) -> Result<(u32, Vec<u8>)> {
    let mut header = [0; 14];
    socket.read_exact(&mut header).await?;
    ensure!(&header[..6] == b"i3-ipc");
    let size = u32::from_ne_bytes(header[6..10].try_into()?) as usize;
    ensure!((1..=MAX_TREE).contains(&size));
    let kind = u32::from_ne_bytes(header[10..].try_into()?);
    let mut body = vec![0; size];
    socket.read_exact(&mut body).await?;
    Ok((kind, body))
}

pub(super) async fn sway_inputs(mut socket: UnixStream) -> Result<Vec<u8>> {
    // sway-ipc(7) GET_INPUTS. A dedicated connection receives only this reply.
    sway_request(&mut socket, 100, &[]).await?;
    let (kind, body) = sway_frame(&mut socket).await?;
    ensure!(kind == 100);
    Ok(body)
}

#[derive(Deserialize)]
struct Node {
    #[serde(rename = "type")]
    kind: Option<String>,
    focused: bool,
    visible: Option<bool>,
    id: Option<u64>,
    fullscreen_mode: Option<u8>,
    pid: Option<i32>,
    #[serde(default)]
    nodes: Vec<Node>,
    #[serde(default)]
    floating_nodes: Vec<Node>,
}
impl Node {
    fn focus(&self, found: &mut Option<View>, parent_full: bool) -> Result<()> {
        // A parent container can be fullscreen with keyboard focus on a leaf.
        // Sway reports fullscreen_mode=1 for ordinary workspaces too.
        let container = matches!(self.kind.as_deref(), Some("con" | "floating_con"));
        let full = parent_full
            || ((container || self.focused) && matches!(self.fullscreen_mode, Some(1 | 2)));
        if self.focused {
            // An empty workspace, a hidden view or multiple focused nodes
            // must never pick an arbitrary child.
            ensure!(
                found.is_none()
                    && self.visible == Some(true)
                    && self.nodes.is_empty()
                    && self.floating_nodes.is_empty()
            );
            *found = Some(View {
                pid: self.pid.context("No focused PID")?,
                id: self.id.filter(|&id| id > 0),
                fullscreen: if full {
                    Some(true)
                } else {
                    self.fullscreen_mode.filter(|&n| n == 0).map(|_| false)
                },
            });
        }
        for child in self.nodes.iter().chain(&self.floating_nodes) {
            child.focus(found, full)?;
        }
        Ok(())
    }
}

#[derive(Deserialize)]
struct NiriWindow {
    id: Option<u64>,
    is_fullscreen: Option<bool>,
    is_focused: bool,
    pid: Option<i32>,
}
#[derive(Deserialize)]
enum NiriResponse {
    Handled,
    FocusedWindow(Option<NiriWindow>),
}
fn niri_response(bytes: &[u8]) -> Result<NiriResponse> {
    let reply: Result<NiriResponse, IgnoredAny> = serde_json::from_slice(bytes)?;
    reply.ok().context("Unexpected niri reply")
}
async fn line(reader: &mut Events) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    reader.take(MAX_LINE).read_until(b'\n', &mut bytes).await?;
    ensure!(bytes.pop() == Some(b'\n'));
    Ok(bytes)
}

impl Desktop {
    pub(super) async fn subscribe(self, mut stream: UnixStream) -> Result<Events> {
        match self {
            Self::Sway => {
                #[derive(Deserialize)]
                struct Ack {
                    success: bool,
                }
                sway_request(&mut stream, 2, br#"["window","workspace","shutdown"]"#).await?;
                let (kind, bytes) = sway_frame(&mut stream).await?;
                ensure!(kind == 2 && serde_json::from_slice::<Ack>(&bytes)?.success);
            }
            Self::Niri => {
                stream.write_all(b"\"EventStream\"\n").await?;
                let mut reader = BufReader::new(stream);
                ensure!(matches!(
                    niri_response(&line(&mut reader).await?)?,
                    NiriResponse::Handled
                ));
                return Ok(reader);
            }
            Self::Hyprland => {} // Socket 2 is an event stream on connect.
        }
        Ok(BufReader::new(stream))
    }

    pub(super) async fn focused(self, mut socket: UnixStream, pointer: bool) -> Result<Snapshot> {
        let view = match self {
            Self::Sway => {
                sway_request(&mut socket, 4, &[]).await?;
                let (kind, bytes) = sway_frame(&mut socket).await?;
                ensure!(kind == 4);
                let tree: Node = serde_json::from_slice(&bytes)?;
                let mut found = None;
                if tree.focus(&mut found, false).is_err() {
                    return Ok((None, None));
                }
                found
            }
            Self::Hyprland => return hypr::query(socket, pointer).await,
            Self::Niri => {
                socket.write_all(b"\"FocusedWindow\"\n").await?;
                let bytes = line(&mut BufReader::new(socket)).await?;
                let NiriResponse::FocusedWindow(window) = niri_response(&bytes)? else {
                    bail!("Missing niri focus reply")
                };
                window.filter(|w| w.is_focused).and_then(|w| {
                    Some(View {
                        pid: w.pid?,
                        id: w.id,
                        // Older niri releases don't publish this property.
                        fullscreen: w.is_fullscreen,
                    })
                })
            }
        };
        Ok((view.filter(|v| v.pid > 0), None))
    }

    pub(super) async fn wait_for_focus(
        self,
        events: &mut Events,
        refresh: Duration,
        active: Option<View>,
        sample: &Notify,
    ) -> Result<bool> {
        let until = Instant::now() + refresh;
        while Instant::now() < until {
            // An idle stream is fine. Do not reuse a target after a partial event.
            // fill_buf is cancellation-safe. Always finish reading the
            // frame once it starts, including a change back to the same app.
            tokio::select! {
                biased;
                available = events.fill_buf() => ensure!(!available?.is_empty()),
                _ = sample.notified() => break,
                _ = tokio::time::sleep_until(until.into()) => break,
            }
            if timeout(REQUEST_TIMEOUT, self.next_event(events, active)).await?? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub(super) async fn drain(self, events: &mut Events) -> Result<()> {
        // Drain a bounded burst only after revoking the old input lease.
        for _ in 0..32 {
            if events.buffer().is_empty() {
                break;
            }
            timeout(REQUEST_TIMEOUT, self.next_event(events, None)).await??;
        }
        Ok(())
    }

    async fn next_event(self, events: &mut Events, active: Option<View>) -> Result<bool> {
        match self {
            Self::Sway => {
                let (kind, bytes) = sway_frame(events).await?;
                sway_focus_changed(kind, &bytes, active)
            }
            Self::Hyprland => Ok(hypr::focus_changed(&line(events).await?, active)),
            Self::Niri => niri_focus_changed(&line(events).await?, active),
        }
    }
}

// A non-focused window can disappear or move between workspaces without
// disturbing the game. Never infer that from a group (it can contain the
// active leaf), a workspace move, or a missing window identity.
fn sway_focus_changed(kind: u32, bytes: &[u8], active: Option<View>) -> Result<bool> {
    #[derive(Deserialize)]
    struct Event<'a> {
        change: &'a str,
        container: Option<Node>,
    }
    ensure!(matches!(kind, 0x8000_0000 | 0x8000_0003));
    let event: Event<'_> = serde_json::from_slice(bytes)?;
    if kind == 0x8000_0000 {
        // sway-ipc(7) "empty" destroys an already invisible workspace.
        return Ok(matches!(event.change, "focus" | "move" | "reload"));
    }
    match event.change {
        "focus" => Ok(true),
        "close" | "fullscreen_mode" | "move" => {
            let other = event.container.is_some_and(|w| {
                !w.focused
                    && matches!(w.kind.as_deref(), Some("con" | "floating_con"))
                    && w.pid.is_some_and(|pid| pid > 0)
                    && w.nodes.is_empty()
                    && w.floating_nodes.is_empty()
                    && w.id
                        .filter(|id| *id > 0)
                        .zip(active.and_then(|v| v.id))
                        .is_some_and(|(a, b)| a != b)
            });
            Ok(!other)
        }
        _ => Ok(false),
    }
}

// A title change is reported as WindowOpenedOrChanged as well. In a
// game with a live FPS counter it can fire every frame. A focus change
// may be represented by the same event instead of WindowFocusChanged.
fn niri_focus_changed(bytes: &[u8], active: Option<View>) -> Result<bool> {
    #[derive(Deserialize)]
    struct Update {
        window: NiriWindow,
    }
    #[derive(Deserialize)]
    struct Closed {
        id: u64,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "PascalCase")]
    struct Event {
        window_opened_or_changed: Option<Update>,
        window_closed: Option<Closed>,
        #[serde(alias = "WindowsChanged", alias = "OverviewOpenedOrClosed")]
        window_focus_changed: Option<IgnoredAny>,
    }
    let event: Event = serde_json::from_slice(bytes)?;
    if event.window_focus_changed.is_some() {
        return Ok(true);
    }
    let id = active.and_then(|v| v.id);
    if let Some(closed) = event.window_closed
        && id.is_none_or(|x| x == closed.id)
    {
        return Ok(true);
    }
    let Some(Update { window: w }) = event.window_opened_or_changed else {
        return Ok(false);
    };
    let same = id.is_some() && id == w.id;
    if !w.is_focused {
        return Ok(same || active.is_some() && id.is_none());
    }
    Ok(!same || active.is_none_or(|v| Some(v.pid) != w.pid || w.is_fullscreen != v.fullscreen))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sway_only_skips_confirmed_background_leaves_and_hidden_workspace_cleanup() {
        let view = Some(View {
            pid: 42,
            id: Some(6),
            fullscreen: Some(false),
        });
        let changed = |s: &str| sway_focus_changed(0x8000_0003, s.as_bytes(), view).unwrap();
        let background =
            r#"{"change":"move","container":{"type":"con","id":7,"pid":42,"focused":false}}"#;
        assert!(!changed(background));
        assert!(!changed(&background.replace("move", "close")));
        assert!(!changed(&background.replace("move", "fullscreen_mode")));
        for other in [
            background.replace("move", "focus"),
            background.replace("false", "true"),
            background.replace(":7", ":6"),
            background.replace(":7", ":0"),
            background.replace(":42", ":null"),
            background.replace(":7", ":7,\"nodes\":[{\"id\":6,\"focused\":true}]"),
            r#"{"change":"close"}"#.into(),
        ] {
            assert!(changed(&other), "{other}");
        }
        assert!(sway_focus_changed(0x8000_0003, background.as_bytes(), None).unwrap());
        assert!(!sway_focus_changed(0x8000_0000, br#"{"change":"empty"}"#, view).unwrap());
        assert!(sway_focus_changed(0x8000_0000, br#"{"change":"focus"}"#, view).unwrap());
        assert!(sway_focus_changed(0x8000_0006, br#"{"change":"exit"}"#, view).is_err());
    }
    #[test]
    fn niri_title_updates_leave_the_gesture_alone_but_focus_changes_revoke_it() {
        let view = Some(View {
            pid: 42,
            id: Some(9),
            fullscreen: None,
        });
        let changed = |s: &str| niri_focus_changed(s.as_bytes(), view).unwrap();
        assert!(!changed(
            r#"{"WindowOpenedOrChanged":{"window":{"id":9,"pid":42,"is_focused":true,"title":"144 fps"}}}"#
        ));
        assert!(!changed(
            r#"{"WindowOpenedOrChanged":{"window":{"id":3,"pid":5,"is_focused":false}}}"#
        ));
        assert!(!changed(r#"{"WindowClosed":{"id":3}}"#));
        for event in [
            r#"{"WindowOpenedOrChanged":{"window":{"id":9,"pid":42,"is_focused":false}}}"#,
            r#"{"WindowOpenedOrChanged":{"window":{"id":3,"pid":42,"is_focused":true}}}"#,
            r#"{"WindowOpenedOrChanged":{"window":{"id":9,"pid":8,"is_focused":true}}}"#,
            r#"{"WindowClosed":{"id":9}}"#,
            r#"{"WindowFocusChanged":{"id":null}}"#,
            r#"{"WindowsChanged":{"windows":[]}}"#,
            r#"{"OverviewOpenedOrClosed":{"is_open":true}}"#,
        ] {
            assert!(changed(event), "{event}");
        }
    }
}
