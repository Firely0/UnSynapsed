//! Single-monitor ScreenCast handshake. Pin the original portal owner and
//! subscribe before requesting anything. Signals can beat method replies.
//! <https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.ScreenCast.html>
use super::{CLOSED, Outcome, PORTAL, REGION};
use anyhow::{Context as _, Result, bail, ensure};
use futures_lite::StreamExt;
use ring::rand::{SecureRandom, SystemRandom};
use std::{collections::HashMap, os::fd::OwnedFd, time::Duration};
use zbus::{
    Connection, MatchRule, Message, MessageStream, Proxy,
    message::Type,
    zvariant::{OwnedFd as ZbusOwnedFd, OwnedObjectPath as Path, OwnedValue, Value},
};

const SERVICE: &str = "org.freedesktop.portal.Desktop";
const ROOT: &str = "/org/freedesktop/portal/desktop";
const SCREENCAST: &str = "org.freedesktop.portal.ScreenCast";
const SESSION: &str = "org.freedesktop.portal.Session";
const REQUEST: &str = "org.freedesktop.portal.Request";
const DBUS: &str = "org.freedesktop.DBus";
const DENIED: &str = "Desktop permission denied or cancelled.";
const DISCONNECTED: &str = "Desktop portal disconnected";

type Options<'a> = HashMap<&'a str, Value<'a>>;
type Fields = HashMap<String, OwnedValue>;

pub(super) fn local_bus(address: &str) -> bool {
    address.starts_with("unix:") && !address.contains(';')
}

fn token() -> Outcome<String> {
    let mut random = [0; 16];
    SystemRandom::new().fill(&mut random).map_err(|_| PORTAL)?;
    Ok(format!("unsynapsed_{:032x}", u128::from_ne_bytes(random)))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum StreamTarget {
    Serial(u64),
    NodeId(u32),
}

fn select_sources_options(version: u32, handle_token: &str) -> Options<'_> {
    let mut options = Options::from([
        ("handle_token", Value::from(handle_token)),
        ("types", Value::from(1u32)), // monitor only
        ("multiple", Value::from(false)),
    ]);
    if version >= 2 {
        options.insert("cursor_mode", Value::from(1u32)); // hidden
    }
    // The default is no persistence. Never request or store a restore token.
    options
}

fn parse_start_response(version: u32, mut fields: Fields) -> Result<StreamTarget> {
    let value = fields.remove("streams").context("No monitor connected")?;
    let streams = Vec::<(u32, Fields)>::try_from(value)?;
    let [(node_id, props)] = streams.as_slice() else {
        bail!("Expected one monitor");
    };
    if let Some(source) = props.get("source_type") {
        ensure!(u32::try_from(source)? == 1, "Expected a monitor");
    }
    if version >= 6
        && let Some(value) = props.get("pipewire-serial")
    {
        let serial = u64::try_from(value)
            .ok()
            .or_else(|| {
                i64::try_from(value)
                    .ok()
                    .and_then(|n| u64::try_from(n).ok())
            })
            .context("Invalid PipeWire serial")?;
        ensure!(serial != 0 && serial != u64::MAX, "Invalid PipeWire serial");
        return Ok(StreamTarget::Serial(serial));
    }
    ensure!(
        *node_id != 0 && *node_id != u32::MAX,
        "Invalid PipeWire node"
    );
    Ok(StreamTarget::NodeId(*node_id))
}

fn owner_lost(msg: &Message, owner: &str) -> Result<bool> {
    if msg.header().sender().is_none_or(|s| s.as_str() != DBUS) {
        return Ok(false);
    }
    let body = msg.body();
    let (name, old, new): (&str, &str, &str) = body.deserialize()?;
    Ok(name == SERVICE && old == owner && new != owner)
}

#[derive(Default)]
struct Handles {
    request: Option<Path>,
    session: Option<Path>,
}

impl Handles {
    // Predict the handle before sending each method call. Cancellation can
    // then close a request whose method reply has not yet arrived.
    fn reserve(&mut self, sender: &str, kind: &str, token: &str) -> Outcome<()> {
        let sender = sender.trim_start_matches(':').replace('.', "_");
        let path = Path::try_from(format!("{ROOT}/{kind}/{sender}/{token}")).map_err(|_| PORTAL)?;
        match kind {
            "request" => self.request = Some(path),
            "session" => self.session = Some(path),
            _ => return Err(PORTAL),
        }
        Ok(())
    }

    fn signal(&mut self, msg: &Message) -> Outcome<Option<Fields>> {
        let hdr = msg.header();
        let matches = |path: &Option<Path>, interface: &str, member: &str| {
            path.as_ref()
                .is_some_and(|p| hdr.path().is_some_and(|v| v == &**p))
                && hdr.interface().is_some_and(|v| v.as_str() == interface)
                && hdr.member().is_some_and(|v| v.as_str() == member)
        };
        if matches(&self.session, SESSION, "Closed") {
            self.session = None;
            return Err(CLOSED);
        }
        if !matches(&self.request, REQUEST, "Response") {
            return Ok(None);
        }
        self.request = None;
        let (status, fields): (u32, Fields) = msg.body().deserialize().map_err(|_| PORTAL)?;
        match status {
            0 => Ok(Some(fields)),
            1 => Err(DENIED),
            _ => Err(PORTAL),
        }
    }

    fn into_close_calls(self) -> impl Iterator<Item = (&'static str, Path)> {
        [(REQUEST, self.request), (SESSION, self.session)]
            .into_iter()
            .filter_map(|(interface, path)| Some((interface, path?)))
    }
}

pub(super) struct Portal {
    bus: Connection,
    owner: String,
    version: u32,
    owners: MessageStream,
    stream: MessageStream,
    handles: Handles,
}

impl Portal {
    pub(super) async fn open() -> Result<Self> {
        ensure!(!crate::TEST_SUPPORT, "A local session bus is required.");
        ensure!(
            std::env::var("DBUS_SESSION_BUS_ADDRESS").is_ok_and(|s| local_bus(&s)),
            "A local session bus is required."
        );
        let bus = zbus::connection::Builder::session()?
            .method_timeout(Duration::from_secs(3))
            .build()
            .await?;
        let changes = MatchRule::builder()
            .msg_type(Type::Signal)
            .sender(DBUS)?
            .interface(DBUS)?
            .path("/org/freedesktop/DBus")?
            .member("NameOwnerChanged")?
            .add_arg(SERVICE)?
            .build();
        let owners = MessageStream::for_match_rule(changes, &bus, Some(8)).await?;
        let version_reply = bus
            .call_method(
                Some(SERVICE),
                ROOT,
                Some("org.freedesktop.DBus.Properties"),
                "Get",
                &(SCREENCAST, "version"),
            )
            .await
            .context("This desktop needs the ScreenCast portal")?;
        let version_val: OwnedValue = version_reply
            .body()
            .deserialize()
            .context("This desktop needs the ScreenCast portal")?;
        let version =
            u32::try_from(&version_val).context("This desktop needs the ScreenCast portal")?;
        let owner = version_reply
            .header()
            .sender()
            .context("Missing portal sender")?
            .to_string();
        // Subscribe before any requests. A portal can respond before the method returns.
        let rule = MatchRule::builder()
            .msg_type(Type::Signal)
            .sender(owner.as_str())?
            .path_namespace(ROOT)?
            .build();
        let stream = MessageStream::for_match_rule(rule, &bus, Some(64)).await?;
        Ok(Self {
            bus,
            owner,
            version,
            owners,
            stream,
            handles: Handles::default(),
        })
    }

    async fn response(&mut self) -> Outcome<Fields> {
        loop {
            let msg = tokio::select! {
                biased;
                event = self.owners.next() => {
                    let change = event.and_then(Result::ok).ok_or(DISCONNECTED)?;
                    if owner_lost(&change, &self.owner).unwrap_or(true) {
                        return Err(DISCONNECTED);
                    }
                    continue;
                }
                msg = self.stream.next() => msg.and_then(Result::ok).ok_or(DISCONNECTED)?,
            };
            if msg
                .header()
                .sender()
                .is_some_and(|s| s.as_str() == self.owner)
                && let Some(values) = self.handles.signal(&msg)?
            {
                return Ok(values);
            }
        }
    }

    fn reserve(&mut self, kind: &str, token: &str) -> Outcome<()> {
        self.handles
            .reserve(self.bus.unique_name().ok_or(PORTAL)?.as_str(), kind, token)
    }

    async fn request<B: serde::Serialize + zbus::zvariant::DynamicType>(
        &mut self,
        method: &str,
        token: &str,
        args: &B,
        timeout: Duration,
    ) -> Outcome<Fields> {
        self.reserve("request", token)?;
        let reply = self
            .bus
            .call_method(
                Some(self.owner.as_str()),
                ROOT,
                Some(SCREENCAST),
                method,
                args,
            )
            .await
            .map_err(|_| PORTAL)?;
        let path = reply.body().deserialize::<Path>().map_err(|_| PORTAL)?;
        self.handles.request = Some(path);
        tokio::time::timeout(timeout, self.response())
            .await
            .map_err(|_| DENIED)?
    }

    pub(super) async fn start_session(&mut self) -> Outcome<(StreamTarget, OwnedFd)> {
        let create = token()?;
        let session_token = token()?;
        self.reserve("session", &session_token)?;
        let options = Options::from([
            ("handle_token", Value::from(create.as_str())),
            ("session_handle_token", Value::from(session_token.as_str())),
        ]);
        let mut created = self
            .request(
                "CreateSession",
                &create,
                &(options,),
                Duration::from_secs(15),
            )
            .await?;
        let handle = created.remove("session_handle").ok_or(PORTAL)?;
        let path = match &*handle {
            Value::Str(s) => s.to_string(),
            Value::ObjectPath(p) => p.to_string(),
            _ => return Err(PORTAL),
        };
        let session = Path::try_from(path).map_err(|_| PORTAL)?;
        self.handles.session = Some(session.clone());

        let select = token()?;
        let options = select_sources_options(self.version, &select);
        self.request(
            "SelectSources",
            &select,
            &(&session, options),
            Duration::from_secs(15),
        )
        .await?;

        let start = token()?;
        let options = Options::from([("handle_token", Value::from(start.as_str()))]);
        let fields = self
            .request(
                "Start",
                &start,
                &(&session, "", options),
                Duration::from_secs(120),
            )
            .await?;
        let target = parse_start_response(self.version, fields).map_err(|_| REGION)?;
        let reply = self
            .bus
            .call_method(
                Some(self.owner.as_str()),
                ROOT,
                Some(SCREENCAST),
                "OpenPipeWireRemote",
                &(&session, Options::new()),
            )
            .await
            .map_err(|_| REGION)?;
        let pw_fd: ZbusOwnedFd = reply.body().deserialize().map_err(|_| REGION)?;
        Ok((target, OwnedFd::from(pw_fd)))
    }

    pub(super) async fn wait_closed(&mut self) -> Outcome<()> {
        self.response().await.map(|_| ())
    }

    pub(super) async fn close(self) {
        // Best effort on an unresponsive desktop. Disconnecting our dedicated
        // bus connection is also defined to close all the caller's sessions.
        let _ = tokio::time::timeout(Duration::from_millis(500), async {
            for (interface, path) in self.handles.into_close_calls() {
                if let Ok(proxy) = Proxy::new(&self.bus, self.owner.clone(), path, interface).await
                {
                    let _ = proxy.call_noreply("Close", &()).await;
                }
            }
            let _ = self.bus.close().await;
        })
        .await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn select_one_monitor_with_hidden_cursor_and_no_persistence() {
        for version in [1, 2, 4, 6] {
            let opts = select_sources_options(version, "tok_1");
            assert_eq!(opts["handle_token"], Value::from("tok_1"));
            assert_eq!(opts["types"], Value::from(1u32));
            assert_eq!(opts["multiple"], Value::from(false));
            assert_eq!(
                opts.get("cursor_mode").cloned(),
                (version >= 2).then(|| Value::from(1u32))
            );
            assert!(!opts.contains_key("persist_mode"));
            assert!(!opts.contains_key("restore_token"));
        }
        assert!(local_bus("unix:path=/run/user/1000/bus"));
        assert!(!local_bus("tcp:host=example.org"));
        assert!(!local_bus("unix:path=/tmp/bus;tcp:host=example.org"));
    }

    fn streams(items: Vec<(u32, Fields)>) -> Fields {
        Fields::from([("streams".into(), Value::from(items).try_to_owned().unwrap())])
    }

    #[test]
    fn start_response_prefers_serial_and_rejects_ambiguous_or_unusable_streams() -> Result<()> {
        let with_serial = |serial: OwnedValue| {
            streams(vec![(
                42,
                Fields::from([
                    ("pipewire-serial".into(), serial),
                    ("source_type".into(), 1u32.into()),
                ]),
            )])
        };
        assert_eq!(
            parse_start_response(6, with_serial(98765u64.into()))?,
            StreamTarget::Serial(98765)
        );
        assert_eq!(
            parse_start_response(6, with_serial(12345i64.into()))?,
            StreamTarget::Serial(12345)
        );
        assert_eq!(
            parse_start_response(5, with_serial(98765u64.into()))?,
            StreamTarget::NodeId(42)
        );
        assert_eq!(
            parse_start_response(6, streams(vec![(42, Fields::new())]))?,
            StreamTarget::NodeId(42)
        );
        for invalid in [
            Fields::new(),
            streams(vec![]),
            streams(vec![(42, Fields::new()), (43, Fields::new())]),
            streams(vec![(u32::MAX, Fields::new())]),
            streams(vec![(
                42,
                Fields::from([("source_type".into(), 2u32.into())]),
            )]),
            with_serial((-1i64).into()),
            with_serial(0u64.into()),
            with_serial(u64::MAX.into()),
        ] {
            assert!(parse_start_response(6, invalid).is_err());
        }
        Ok(())
    }

    fn pending() -> Handles {
        let mut handles = Handles::default();
        handles.reserve(":1.51", "session", "test_session").unwrap();
        handles.reserve(":1.51", "request", "test_request").unwrap();
        handles
    }

    #[test]
    fn cancellation_and_timeout_close_pending_request_before_session() {
        let calls: Vec<_> = pending()
            .into_close_calls()
            .map(|(i, p)| (i, p.to_string()))
            .collect();
        assert_eq!(
            calls,
            [
                (REQUEST, format!("{ROOT}/request/1_51/test_request")),
                (SESSION, format!("{ROOT}/session/1_51/test_session")),
            ]
        );
    }

    #[test]
    fn only_matching_responses_and_closures_end_the_interaction() -> Result<()> {
        for (code, expected) in [(0u32, None), (1, Some(DENIED)), (2, Some(PORTAL))] {
            let mut handles = pending();
            let response = |path: &str| {
                Message::signal(path, REQUEST, "Response")?.build(&(code, Fields::new()))
            };
            assert!(handles.signal(&response("/unrelated")?).unwrap().is_none());
            let reply = response(handles.request.as_ref().unwrap().as_str())?;
            assert_eq!(handles.signal(&reply).err(), expected);
            assert!(handles.request.is_none());
            assert!(handles.session.is_some());
            assert_eq!(handles.into_close_calls().next().unwrap().0, SESSION);
        }
        let mut handles = pending();
        let close = |path: &str| Message::signal(path, SESSION, "Closed")?.build(&(Fields::new(),));
        assert!(handles.signal(&close("/unrelated")?).unwrap().is_none());
        let closed = close(handles.session.as_ref().unwrap().as_str())?;
        assert_eq!(handles.signal(&closed).unwrap_err(), CLOSED);
        assert_eq!(
            handles
                .into_close_calls()
                .map(|(i, _)| i)
                .collect::<Vec<_>>(),
            [REQUEST]
        );
        Ok(())
    }

    #[test]
    fn changed_owner_cannot_inherit_a_granted_session() -> Result<()> {
        for (sender, name, old, new, lost) in [
            (DBUS, SERVICE, ":1.3", "", true),
            (DBUS, SERVICE, ":1.3", ":1.4", true),
            (DBUS, SERVICE, ":1.2", ":1.3", false),
            (DBUS, "org.example.Other", ":1.3", "", false),
            (":1.4", SERVICE, ":1.3", "", false),
        ] {
            let message = Message::signal("/org/freedesktop/DBus", DBUS, "NameOwnerChanged")?
                .sender(sender)?
                .build(&(name, old, new))?;
            assert_eq!(owner_lost(&message, ":1.3")?, lost);
        }
        Ok(())
    }
}
