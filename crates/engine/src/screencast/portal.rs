//! Single-monitor ScreenCast handshake. Pin the original portal owner and
//! subscribe before requesting anything. Signals can beat method replies.
//! <https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.ScreenCast.html>
use super::{CLOSED, Outcome, PORTAL, REGION, consent::Choice};
use anyhow::{Context as _, Result, bail, ensure};
use futures_lite::{Stream, StreamExt};
use ring::rand::{SecureRandom, SystemRandom};
use std::{collections::HashMap, os::fd::OwnedFd, time::Duration};
use zbus::{
    Connection, MatchRule, Message, MessageStream, OwnedFd as ZbusOwnedFd, OwnedObjectPath as Path,
    OwnedVariant, Proxy, Variant, message::Type,
};

const SERVICE: &str = "org.freedesktop.portal.Desktop";
const ROOT: &str = "/org/freedesktop/portal/desktop";
const SCREENCAST: &str = "org.freedesktop.portal.ScreenCast";
const SESSION: &str = "org.freedesktop.portal.Session";
const REQUEST: &str = "org.freedesktop.portal.Request";
const DBUS: &str = "org.freedesktop.DBus";
#[cfg(test)]
const DENIED: &str = "Desktop permission denied or cancelled.";
const DISCONNECTED: &str = "Desktop portal disconnected";
// The portal returns request handles quickly. OpenPipeWireRemote has no
// request handle: after approval it waits for a restricted connection and
// its permissions. Cold starts on Plasma can take more than three seconds.
// Session closure, locking and cancellation still preempt this wait.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(3);
const REMOTE_TIMEOUT: Duration = Duration::from_secs(15);

type Options<'a> = HashMap<&'a str, Variant<'a>>;
type Fields = HashMap<String, OwnedVariant>;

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

fn select_sources_options<'a>(
    version: u32,
    handle_token: &'a str,
    choice: Option<&'a Choice>,
) -> Options<'a> {
    let mut options = Options::from([
        ("handle_token", Variant::from(handle_token)),
        ("types", Variant::from(1u32)), // monitor only
        ("multiple", Variant::from(false)),
    ]);
    if version >= 2 {
        options.insert("cursor_mode", Variant::from(1u32)); // hidden
    }
    if version >= 4
        && let Some(choice) = choice
    {
        options.insert("persist_mode", Variant::from(2u32));
        if let Some(restore) = choice.restore() {
            options.insert("restore_token", Variant::from(restore));
        }
    }
    options
}

struct Grant {
    target: StreamTarget,
    replacement: Option<(Choice, String)>,
}

impl Grant {
    async fn opened(self) -> StreamTarget {
        if let Some((choice, replacement)) = self.replacement {
            // A missing or unusable replacement must not spoil an accepted
            // share. The next explicit Start can use the normal picker.
            choice.save(replacement).await;
        }
        self.target
    }
}

fn parse_start_response(version: u32, mut fields: Fields, choice: Option<Choice>) -> Result<Grant> {
    let value = fields.remove("streams").context("No monitor connected")?;
    let streams = Vec::<(u32, Fields)>::try_from(value)?;
    let [(node_id, props)] = streams.as_slice() else {
        bail!("Expected one monitor");
    };
    let source = props.get("source_type");
    if let Some(source) = source {
        ensure!(u32::try_from(source)? == 1, "Expected a monitor");
    }
    let target = if version >= 6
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
        StreamTarget::Serial(serial)
    } else {
        ensure!(
            *node_id != 0 && *node_id != u32::MAX,
            "Invalid PipeWire node"
        );
        StreamTarget::NodeId(*node_id)
    };
    // Preserve compatibility with old backends without source_type. Keep
    // only a bounded, requested replacement for a positively identified monitor.
    let replacement = if version >= 4
        && source.is_some()
        && let Some(choice) = choice
        && let Some(Variant::Str(value)) = fields.get("restore_token").map(|v| &**v)
        && choice.accepts(value.as_str())
    {
        Some((choice, value.as_str().to_owned()))
    } else {
        None
    };
    Ok(Grant {
        target,
        replacement,
    })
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
            "request" if self.request.is_none() => self.request = Some(path),
            "session" if self.session.is_none() => self.session = Some(path),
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
        crate::wayland::portal::response(status)?;
        Ok(Some(fields))
    }

    fn into_close_calls(self) -> impl Iterator<Item = (&'static str, Path)> {
        [(REQUEST, self.request), (SESSION, self.session)]
            .into_iter()
            .filter_map(|(interface, path)| Some((interface, path?)))
    }

    async fn close_pending<F: Future<Output = ()>>(
        self,
        budget: Duration,
        mut send: impl FnMut(&'static str, Path) -> F,
    ) {
        for (interface, path) in self.into_close_calls() {
            // An unresponsive request must not exhaust the session's budget.
            let _ = tokio::time::timeout(budget, send(interface, path)).await;
        }
    }

    async fn response(
        &mut self,
        owner: &str,
        owners: &mut (impl Stream<Item = zbus::Result<Message>> + Unpin),
        signals: &mut (impl Stream<Item = zbus::Result<Message>> + Unpin),
    ) -> Outcome<Fields> {
        loop {
            // Bound one poll even if unrelated signals continuously replenish
            // the queue. Cancellation, locks and timeouts run on this task.
            for _ in 0..super::SIGNAL_BATCH {
                let msg = tokio::select! {
                    biased;
                    event = owners.next() => {
                        let change = event.and_then(Result::ok).ok_or(DISCONNECTED)?;
                        if owner_lost(&change, owner).unwrap_or(true) {
                            return Err(DISCONNECTED);
                        }
                        continue;
                    }
                    msg = signals.next() => msg.and_then(Result::ok).ok_or(DISCONNECTED)?,
                };
                if msg.header().sender().is_some_and(|s| s.as_str() == owner)
                    && let Some(values) = self.signal(&msg)?
                {
                    return Ok(values);
                }
            }
            tokio::task::yield_now().await;
        }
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

fn remote_error(error: zbus::Error) -> &'static str {
    use crate::wayland::portal::{FAILED, TIMED_OUT};
    match error {
        zbus::Error::InputOutput(e) if e.kind() == std::io::ErrorKind::TimedOut => TIMED_OUT,
        _ => FAILED,
    }
}
impl Portal {
    pub(super) async fn open() -> Result<Self> {
        ensure!(!crate::TEST_SUPPORT, "A local session bus is required.");
        let address = std::env::var("DBUS_SESSION_BUS_ADDRESS")
            .context("A local session bus is required.")?;
        ensure!(local_bus(&address), "A local session bus is required.");
        let bus = crate::dbus::connect(
            zbus::connection::Builder::address(address.as_str()),
            REMOTE_TIMEOUT,
        )
        .await?;
        let changes = MatchRule::builder()
            .msg_type(Type::Signal)
            .sender(DBUS)
            .interface(DBUS)
            .path("/org/freedesktop/DBus")
            .member("NameOwnerChanged")
            .add_arg(SERVICE)
            .build()?;
        let owners =
            MessageStream::for_match_rule(changes, &bus, std::num::NonZeroUsize::new(8)).await?;
        crate::wayland::portal::register(&bus).await;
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
        let version_val: OwnedVariant = version_reply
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
            .sender(owner.as_str())
            .path_namespace(ROOT)
            .build()?;
        let stream = MessageStream::for_match_rule(
            rule,
            &bus,
            std::num::NonZeroUsize::new(super::SIGNAL_BATCH),
        )
        .await?;
        Ok(Self {
            bus,
            owner,
            version,
            owners,
            stream,
            handles: Handles::default(),
        })
    }

    fn reserve(&mut self, kind: &str, token: &str) -> Outcome<()> {
        self.handles
            .reserve(self.bus.unique_name().ok_or(PORTAL)?.as_str(), kind, token)
    }

    async fn request<B: serde::Serialize + zbus::DynamicType>(
        &mut self,
        method: &str,
        token: &str,
        args: &B,
        timeout: Duration,
    ) -> Outcome<Fields> {
        self.reserve("request", token)?;
        let reply = tokio::time::timeout(
            REQUEST_TIMEOUT,
            self.bus.call_method(
                Some(self.owner.as_str()),
                ROOT,
                Some(SCREENCAST),
                method,
                args,
            ),
        )
        .await
        .map_err(|_| crate::wayland::portal::TIMED_OUT)?
        .map_err(|e| {
            if crate::wayland::portal::missing(&e) {
                crate::wayland::portal::SETUP
            } else {
                PORTAL
            }
        })?;
        let path = reply.body().deserialize::<Path>().map_err(|_| PORTAL)?;
        self.handles.request = Some(path);
        tokio::time::timeout(
            timeout,
            self.handles
                .response(&self.owner, &mut self.owners, &mut self.stream),
        )
        .await
        .map_err(|_| crate::wayland::portal::TIMED_OUT)?
    }

    pub(super) async fn start_session(
        &mut self,
        remember: bool,
    ) -> Outcome<(StreamTarget, OwnedFd)> {
        let create = token()?;
        let session_token = token()?;
        self.reserve("session", &session_token)?;
        let options = Options::from([
            ("handle_token", Variant::from(create.as_str())),
            (
                "session_handle_token",
                Variant::from(session_token.as_str()),
            ),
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
            Variant::Str(s) => s.to_string(),
            Variant::ObjectPath(p) => p.to_string(),
            _ => return Err(PORTAL),
        };
        let session = Path::try_from(path).map_err(|_| PORTAL)?;
        self.handles.session = Some(session.clone());

        let select = token()?;
        // An invalid or expired restore token lets the portal show its normal
        // chooser in this same request. Never retry a refusal or cancellation.
        // A picker-only start must stay private even if an unreadable
        // preference file becomes accessible while the dialog is open.
        let choice = if remember && self.version >= 4 {
            self.while_open(Choice::begin(self.version)).await?
        } else {
            None
        };
        let options = select_sources_options(self.version, &select, choice.as_ref());
        self.request(
            "SelectSources",
            &select,
            &(&session, options),
            Duration::from_secs(15),
        )
        .await?;

        let start = token()?;
        let options = Options::from([("handle_token", Variant::from(start.as_str()))]);
        let fields = self
            .request(
                "Start",
                &start,
                &(&session, "", options),
                Duration::from_secs(120),
            )
            .await?;
        let grant = parse_start_response(self.version, fields, choice).map_err(|_| REGION)?;
        // Stop watching the request after Start, but continue watching the
        // granted session until the restricted remote descriptor arrives.
        let args = (&session, Options::new());
        let reply = tokio::select! {
            biased;
            _ = self.handles.response(&self.owner, &mut self.owners, &mut self.stream) => return Err(CLOSED),
            reply = self.bus.call_method(
                Some(self.owner.as_str()), ROOT, Some(SCREENCAST), "OpenPipeWireRemote", &args,
            ) => reply.map_err(remote_error)?,
        };
        let pw_fd: ZbusOwnedFd = reply.body().deserialize().map_err(|_| REGION)?;
        let target = if grant.replacement.is_some() {
            self.while_open(grant.opened()).await?
        } else {
            grant.target
        };
        Ok((target, OwnedFd::from(pw_fd)))
    }

    // Keep watching the original session and portal owner while the storage
    // thread works. Stop and logind are monitored by the enclosing select.
    async fn while_open<T>(&mut self, pending: impl Future<Output = T>) -> Outcome<T> {
        tokio::select! {
            biased;
            _ = self.wait_closed() => Err(CLOSED),
            result = pending => Ok(result),
        }
    }

    pub(super) async fn wait_closed(&mut self) -> Outcome<()> {
        self.handles
            .response(&self.owner, &mut self.owners, &mut self.stream)
            .await
            .map(|_| ())
    }

    pub(super) async fn close(self) {
        // Best effort on an unresponsive desktop. Disconnecting our dedicated
        // bus connection is also defined to close all the caller's sessions.
        let (bus, owner) = (&self.bus, &self.owner);
        self.handles
            .close_pending(Duration::from_millis(150), |interface, path| async move {
                if let Ok(proxy) = Proxy::new(bus, owner.clone(), path, interface).await {
                    let _ = proxy.call_noreply("Close", &()).await;
                }
            })
            .await;
        let _ = tokio::time::timeout(Duration::from_millis(200), self.bus.close()).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_slow_remote_is_a_portal_timeout_not_a_bad_region() {
        use std::io::ErrorKind;
        for (kind, reason) in [
            (ErrorKind::TimedOut, crate::wayland::portal::TIMED_OUT),
            (ErrorKind::BrokenPipe, crate::wayland::portal::FAILED),
        ] {
            assert_eq!(remote_error(std::io::Error::from(kind).into()), reason);
        }
    }

    #[test]
    fn select_one_monitor_with_hidden_cursor_and_no_persistence() {
        for version in [1, 2, 4, 6] {
            let opts = select_sources_options(version, "tok_1", None);
            assert_eq!(opts["handle_token"], Variant::from("tok_1"));
            assert_eq!(opts["types"], Variant::from(1u32));
            assert_eq!(opts["multiple"], Variant::from(false));
            assert_eq!(
                opts.get("cursor_mode").cloned(),
                (version >= 2).then(|| Variant::from(1u32))
            );
            assert!(!opts.contains_key("persist_mode"));
            assert!(!opts.contains_key("restore_token"));
        }
        assert!(local_bus("unix:path=/run/user/1000/bus"));
        assert!(!local_bus("tcp:host=example.org"));
        assert!(!local_bus("unix:path=/tmp/bus;tcp:host=example.org"));
    }

    fn streams(items: Vec<(u32, Fields)>) -> Fields {
        Fields::from([(
            "streams".into(),
            Variant::from(items).try_to_owned().unwrap(),
        )])
    }

    fn response(source: Option<u32>, replacement: &str) -> Result<Fields> {
        let mut props = Fields::from([("pipewire-serial".into(), 4321u64.into())]);
        if let Some(source) = source {
            props.insert("source_type".into(), source.into());
        }
        let mut fields = streams(vec![(8, props)]);
        fields.insert(
            "restore_token".into(),
            Variant::from(replacement).try_to_owned()?,
        );
        Ok(fields)
    }

    #[tokio::test]
    async fn only_an_opted_in_v4_monitor_rotates_the_token_after_opening() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let path = tmp.path();
        let fresh = Choice::fixture(path)?;
        for version in 1..=6 {
            let options = select_sources_options(version, "request", Some(&fresh));
            assert_eq!(
                options.get("persist_mode").cloned(),
                (version >= 4).then(|| Variant::from(2u32))
            );
            assert!(!options.contains_key("restore_token"));
            assert_eq!(options["types"], Variant::from(1u32));
            assert_eq!(options["multiple"], Variant::from(false));
        }
        let grant = parse_start_response(4, response(Some(1), "first")?, Some(fresh))?;
        assert_eq!(grant.opened().await, StreamTarget::NodeId(8));
        let choice = Choice::fixture(path)?;
        assert_eq!(choice.restore(), Some("first"));
        assert!(!select_sources_options(3, "test", Some(&choice)).contains_key("restore_token"));
        assert_eq!(
            select_sources_options(6, "test", Some(&choice)).get("restore_token"),
            Some(&Variant::from("first"))
        );
        let grant = parse_start_response(6, response(Some(1), "second")?, Some(choice))?;
        assert_eq!(grant.opened().await, StreamTarget::Serial(4321));
        assert_eq!(Choice::fixture(path)?.restore(), Some("second"));
        Ok(())
    }

    #[tokio::test]
    async fn denied_unopened_ambiguous_and_unrequested_grants_never_save_a_token() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let path = tmp.path();
        let grant = |choice| parse_start_response(6, response(Some(1), "unused")?, choice);
        let unsolicited = grant(None)?;
        assert!(unsolicited.replacement.is_none());
        unsolicited.opened().await;
        assert_eq!(std::fs::read_dir(path)?.count(), 0);
        Choice::fixture(path)?.accepted("single-use")?;
        let mut handles = pending();
        let pending = Choice::fixture(path)?;
        let denied = Message::signal(
            handles.request.as_ref().unwrap().as_str(),
            REQUEST,
            "Response",
        )
        .build(&(1u32, response(Some(1), "rejected")?))?;
        assert_eq!(handles.signal(&denied).err(), Some(DENIED));
        drop(pending);
        let pending = Choice::fixture(path)?;
        assert!(pending.restore().is_none());
        drop(grant(Some(pending))?); // No OpenPipeWireRemote response.
        assert!(
            parse_start_response(
                6,
                response(Some(2), "window")?,
                Some(Choice::fixture(path)?)
            )
            .is_err()
        );
        let mut multiple = streams(vec![(1, Fields::new()), (2, Fields::new())]);
        multiple.insert(
            "restore_token".into(),
            Variant::from("extra").try_to_owned()?,
        );
        assert!(parse_start_response(6, multiple, Some(Choice::fixture(path)?)).is_err());
        let mut invalid = response(Some(1), "bad")?;
        invalid.insert("restore_token".into(), 12u32.into());
        for (version, fields) in [
            (3, response(Some(1), "old")?),
            (6, response(None, "unknown")?),
            (6, invalid),
        ] {
            let choice = Choice::fixture(path)?;
            assert!(choice.restore().is_none());
            let incomplete = parse_start_response(version, fields, Some(choice))?;
            assert!(incomplete.replacement.is_none());
            incomplete.opened().await;
        }
        assert!(Choice::fixture(path)?.restore().is_none());
        Ok(())
    }

    #[test]
    fn start_response_prefers_serial_and_rejects_ambiguous_or_unusable_streams() -> Result<()> {
        let with_serial = |serial: OwnedVariant| {
            streams(vec![(
                42,
                Fields::from([
                    ("pipewire-serial".into(), serial),
                    ("source_type".into(), 1u32.into()),
                ]),
            )])
        };
        assert_eq!(
            parse_start_response(6, with_serial(98765u64.into()), None)?.target,
            StreamTarget::Serial(98765)
        );
        assert_eq!(
            parse_start_response(6, with_serial(12345i64.into()), None)?.target,
            StreamTarget::Serial(12345)
        );
        assert_eq!(
            parse_start_response(5, with_serial(98765u64.into()), None)?.target,
            StreamTarget::NodeId(42)
        );
        assert_eq!(
            parse_start_response(6, streams(vec![(42, Fields::new())]), None)?.target,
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
            assert!(parse_start_response(6, invalid, None).is_err());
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
        let mut handles = pending();
        assert!(handles.reserve(":1.51", "request", "another").is_err());
        assert!(handles.reserve(":1.51", "session", "another").is_err());
        let calls: Vec<_> = handles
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

    #[tokio::test]
    async fn a_hung_request_cannot_skip_closing_the_session() -> Result<()> {
        let mut sent = Vec::new();
        let close = pending().close_pending(Duration::from_millis(1), |interface, _| {
            sent.push(interface);
            async move {
                if interface == REQUEST {
                    std::future::pending::<()>().await;
                }
            }
        });
        tokio::time::timeout(Duration::from_secs(2), close).await?;
        assert_eq!(sent, [REQUEST, SESSION]);
        Ok(())
    }

    #[tokio::test]
    async fn unrelated_buffered_signals_cannot_starve_cancellation() -> Result<()> {
        use futures_lite::{future::poll_once, stream};
        let mut handles = pending();
        let noise = Message::signal("/other", REQUEST, "Response")
            .sender(":1.3")
            .build(&(0u32, Fields::new()))?;
        let mut signals = stream::iter((0..256).map(|_| Ok(noise.clone())));
        let mut owners = stream::pending();
        assert!(
            poll_once(handles.response(":1.3", &mut owners, &mut signals))
                .await
                .is_none()
        );
        assert_eq!(handles.into_close_calls().count(), 2);
        Ok(())
    }

    #[tokio::test]
    async fn owner_loss_beats_approval_and_a_different_sender_cannot_grant_access() -> Result<()> {
        use futures_lite::stream;
        let mut handles = pending();
        let path = handles.request.as_ref().unwrap().clone();
        let reply = |owner: &'static str, code: u32| {
            Message::signal(path.as_str(), REQUEST, "Response")
                .sender(owner)
                .build(&(code, Fields::new()))
        };
        let changed = Message::signal("/org/freedesktop/DBus", DBUS, "NameOwnerChanged")
            .sender(DBUS)
            .build(&(SERVICE, ":1.3", ":1.4"))?;
        let mut owners = stream::iter([Ok(changed)]);
        let mut signals = stream::iter([Ok(reply(":1.3", 0)?)]);
        assert_eq!(
            handles
                .response(":1.3", &mut owners, &mut signals)
                .await
                .err(),
            Some(DISCONNECTED)
        );
        assert!(handles.request.is_some());
        let mut signals = stream::iter([Ok(reply(":1.4", 0)?), Ok(reply(":1.3", 1)?)]);
        assert_eq!(
            handles
                .response(":1.3", &mut stream::pending(), &mut signals)
                .await
                .err(),
            Some(DENIED)
        );
        assert!(handles.request.is_none());
        let closed = Message::signal(
            handles.session.as_ref().unwrap().as_str(),
            SESSION,
            "Closed",
        )
        .sender(":1.3")
        .build(&(Fields::new(),))?;
        let mut signals = stream::iter([Ok(closed)]);
        assert_eq!(
            handles
                .response(":1.3", &mut stream::pending(), &mut signals)
                .await
                .err(),
            Some(CLOSED)
        );
        assert_eq!(handles.into_close_calls().count(), 0);
        Ok(())
    }

    #[test]
    fn only_matching_responses_and_closures_end_the_interaction() -> Result<()> {
        for (code, expected) in [
            (0u32, None),
            (1, Some(DENIED)),
            (2, Some(crate::wayland::portal::FAILED)),
            (u32::MAX, Some(crate::wayland::portal::FAILED)),
        ] {
            let mut handles = pending();
            let response = |path: &str| {
                Message::signal(path, REQUEST, "Response").build(&(code, Fields::new()))
            };
            assert!(handles.signal(&response("/unrelated")?).unwrap().is_none());
            let reply = response(handles.request.as_ref().unwrap().as_str())?;
            assert_eq!(handles.signal(&reply).err(), expected);
            assert!(handles.request.is_none());
            assert!(handles.session.is_some());
            assert_eq!(handles.into_close_calls().next().unwrap().0, SESSION);
        }
        let mut handles = pending();
        let close = |path: &str| Message::signal(path, SESSION, "Closed").build(&(Fields::new(),));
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
            let message = Message::signal("/org/freedesktop/DBus", DBUS, "NameOwnerChanged")
                .sender(sender)
                .build(&(name, old, new))?;
            assert_eq!(owner_lost(&message, ":1.3")?, lost);
        }
        Ok(())
    }
}
