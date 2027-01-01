//! Opt-in, read-only loopback API. Never opens devices or profile libraries.
use ring::rand::{SecureRandom, SystemRandom};
use serde_json::{Value, json};
use std::{
    io::{self, Read, Write},
    net::{Ipv4Addr, Shutdown, SocketAddrV4, TcpListener, TcpStream},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

const MAX_CLIENTS: usize = 4;
const MAX_HEADER_BYTES: usize = 8192;
const DEFAULT_PORT: u16 = 8765;

#[derive(Clone)]
struct Snapshot {
    devices: Arc<Value>,
    revision: u64,
    refreshed_at: Instant,
    changed_at: Instant,
}

impl Snapshot {
    fn pending(now: Instant) -> Self {
        Self {
            devices: Arc::new(Value::Null),
            revision: 0,
            refreshed_at: now,
            changed_at: now,
        }
    }

    fn update(&mut self, devices: Value, now: Instant) {
        // A pending inventory has no new timestamp. The first valid scan, even
        // for an empty desk, publishes a revision. Losing it revokes those rows.
        if devices.is_null() && self.devices.is_null() {
            return;
        }
        self.refreshed_at = now;
        if self.devices.as_ref() != &devices {
            self.devices = Arc::new(devices);
            self.revision = self.revision.saturating_add(1);
            self.changed_at = now;
        }
    }
}

pub(crate) struct Server {
    snapshot: Arc<Mutex<Snapshot>>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

#[derive(Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub(crate) struct Config {
    pub enabled: bool,
    pub port: u16,
    pub token: String,
}
impl Default for Config {
    fn default() -> Self {
        Self {
            enabled: false,
            port: DEFAULT_PORT,
            token: String::new(),
        }
    }
}
impl Config {
    pub(crate) fn initial() -> &'static Self {
        static INITIAL: std::sync::OnceLock<Config> = std::sync::OnceLock::new();
        INITIAL.get_or_init(|| {
            #[cfg(not(test))]
            return Self::from_variables(std::env::var);
            #[cfg(test)]
            Self::default()
        })
    }
    fn from_variables(read: impl Fn(&'static str) -> Result<String, std::env::VarError>) -> Self {
        // Only an absent port may use the default. An invalid explicit port
        // stays unavailable until the user chooses a valid one in Settings.
        let port = match read("UNSYNAPSED_API_PORT") {
            Err(std::env::VarError::NotPresent) => DEFAULT_PORT,
            Ok(value) if value.bytes().all(|b| b.is_ascii_digit()) => value.parse().unwrap_or(0),
            _ => 0,
        };
        Self {
            enabled: read("UNSYNAPSED_API").ok().as_deref() == Some("1"),
            port,
            token: read("UNSYNAPSED_API_TOKEN").unwrap_or_default(),
        }
    }
    fn address(&self) -> anyhow::Result<SocketAddrV4> {
        anyhow::ensure!(
            self.enabled && self.valid_token(),
            "Invalid API configuration"
        );
        anyhow::ensure!(self.port != 0, "API port must be nonzero");
        Ok(SocketAddrV4::new(Ipv4Addr::LOCALHOST, self.port))
    }
    pub(crate) fn valid_token(&self) -> bool {
        (32..=256).contains(&self.token.len())
            && self
                .token
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    }
    pub(crate) fn regenerate(&mut self) -> anyhow::Result<()> {
        let mut bytes = [0u8; 32];
        SystemRandom::new()
            .fill(&mut bytes)
            .map_err(|_| anyhow::anyhow!("API token randomness unavailable"))?;
        self.token = bytes
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<Vec<_>>()
            .join("");
        Ok(())
    }
}

impl Server {
    pub(crate) fn start(config: &Config) -> anyhow::Result<Self> {
        let listener = TcpListener::bind(config.address()?)?;
        Self::start_listener(
            listener,
            config.token.clone(),
            Duration::from_millis(250),
            Duration::from_millis(500),
        )
    }

    fn start_listener(
        listener: TcpListener,
        token: String,
        read_timeout: Duration,
        request_timeout: Duration,
    ) -> anyhow::Result<Self> {
        listener.set_nonblocking(true)?;
        let snapshot = Arc::new(Mutex::new(Snapshot::pending(Instant::now())));
        let stop = Arc::new(AtomicBool::new(false));
        let (data, quit) = (snapshot.clone(), stop.clone());
        let mut session_bytes = [0u8; 16];
        SystemRandom::new()
            .fill(&mut session_bytes)
            .map_err(|_| anyhow::anyhow!("API session randomness unavailable"))?;
        let session_id = session_bytes
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<Vec<_>>()
            .join("");
        let thread = thread::Builder::new()
            .name("local-api".into())
            .spawn(move || {
                let mut clients: [Option<JoinHandle<()>>; MAX_CLIENTS] =
                    std::array::from_fn(|_| None);
                while !quit.load(Ordering::Acquire) {
                    for client in &mut clients {
                        if client.as_ref().is_some_and(|handle| handle.is_finished())
                            && let Some(handle) = client.take()
                        {
                            let _ = handle.join();
                        }
                    }
                    let Some(index) = clients.iter().position(Option::is_none) else {
                        thread::park_timeout(Duration::from_millis(10));
                        continue;
                    };
                    match listener.accept() {
                        Ok((mut stream, _)) => {
                            if quit.load(Ordering::Acquire) {
                                break;
                            }
                            if stream.set_nonblocking(true).is_err() {
                                continue;
                            }
                            let (data, token, session_id, stop) = (
                                data.clone(),
                                token.clone(),
                                session_id.clone(),
                                quit.clone(),
                            );
                            clients[index] = thread::Builder::new()
                                .name("local-api-client".into())
                                .spawn(move || {
                                    let _ = serve(
                                        &mut stream,
                                        &token,
                                        &data,
                                        &session_id,
                                        read_timeout,
                                        request_timeout,
                                        &stop,
                                    );
                                    let _ = stream.shutdown(Shutdown::Both);
                                })
                                .ok();
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                            // Back off when there are no waiting clients.
                            thread::park_timeout(Duration::from_millis(50))
                        }
                        Err(_) => break,
                    }
                }
                quit.store(true, Ordering::Release);
                for handle in clients.iter().flatten() {
                    handle.thread().unpark();
                }
                for handle in clients.into_iter().flatten() {
                    let _ = handle.join();
                }
            })?;
        Ok(Self {
            snapshot,
            stop,
            thread: Some(thread),
        })
    }

    pub(crate) fn running(&self) -> bool {
        !self.stop.load(Ordering::Acquire)
            && self
                .thread
                .as_ref()
                .is_some_and(|thread| !thread.is_finished())
    }

    pub(crate) fn publish(&self, devices: Value) {
        if let Ok(mut data) = self.snapshot.lock() {
            data.update(devices, Instant::now());
        }
    }
}

fn attach_snapshot_metadata(body: &mut Value, revision: u64, session_id: &str) {
    body["snapshot_revision"] = json!(revision);
    body["session_id"] = json!(session_id);
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            thread.thread().unpark();
            let _ = thread.join();
        }
    }
}

fn http_token(s: &str) -> bool {
    !s.is_empty()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b))
}

#[allow(deprecated)] // ring provides the existing constant-time comparison.
fn response(request: &str, token: &str, devices: &Value, age: Duration) -> (u16, Value) {
    let mut lines = request.split("\r\n");
    let Some(line) = lines.next() else {
        return (400, json!({"error":"bad_request"}));
    };
    let mut parts = line.split(' ');
    let (Some(method), Some(path), Some("HTTP/1.0" | "HTTP/1.1"), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return (400, json!({"error":"bad_request"}));
    };
    if !http_token(method) || !path.starts_with('/') || !path.bytes().all(|b| b.is_ascii_graphic())
    {
        return (400, json!({"error":"bad_request"}));
    }
    let mut auth = None;
    let mut content_length_seen = false;
    for line in lines.take_while(|line| !line.is_empty()) {
        let Some((name, value)) = line.split_once(':') else {
            return (400, json!({"error":"bad_request"}));
        };
        if !http_token(name) || value.bytes().any(|b| b < 32 && b != b'\t' || b == 127) {
            return (400, json!({"error":"bad_request"}));
        }
        let value = value.trim_matches([' ', '\t']);
        if name.eq_ignore_ascii_case("content-length") {
            if content_length_seen {
                return (400, json!({"error":"unsupported_request"}));
            }
            content_length_seen = true;
        }
        if name.eq_ignore_ascii_case("authorization") {
            if auth.is_some() {
                return (400, json!({"error":"duplicate_authorization"}));
            }
            auth = Some(value);
        }
        if name.eq_ignore_ascii_case("origin")
            || name.eq_ignore_ascii_case("transfer-encoding")
            || (name.eq_ignore_ascii_case("content-length") && value != "0")
        {
            return (400, json!({"error":"unsupported_request"}));
        }
    }
    let expected = format!("Bearer {token}");
    if !auth.is_some_and(|a| {
        ring::constant_time::verify_slices_are_equal(a.as_bytes(), expected.as_bytes()).is_ok()
    }) {
        return (401, json!({"error":"unauthorized"}));
    }
    if method != "GET" {
        return (405, json!({"error":"read_only"}));
    }
    match path {
        "/api/v1/status" => (
            200,
            json!({"api_version":1,"read_only":true,"snapshot_available":devices.is_array(),"snapshot_age_ms":age.as_millis(),"device_count":devices.as_array().map(Vec::len),"snapshot_state":if devices.is_array() { "ready" } else { "pending" }}),
        ),
        "/api/v1/devices" if !devices.is_array() => (503, json!({"error":"snapshot_unavailable"})),
        "/api/v1/devices" => (
            200,
            json!({"devices":devices,"snapshot_age_ms":age.as_millis(),"source":"cached_dashboard"}),
        ),
        "/api/v1/openapi.json" => {
            match serde_json::from_str(include_str!("../docs/local-api.openapi.json")) {
                Ok(schema) => (200, schema),
                Err(_) => (503, json!({"error":"schema_unavailable"})),
            }
        }
        "/api/v1/capabilities" => (
            200,
            json!({
                "api_version": 1, "read_only": true, "authentication": "bearer",
                "endpoints": ["/api/v1/status", "/api/v1/devices", "/api/v1/capabilities", "/api/v1/devices/{pid}/{instance}", "/api/v1/openapi.json"],
                "device_fields": ["pid", "instance", "name", "family", "variant", "battery_percent", "charging", "polling_hz", "dpi"],
                "source": "cached_dashboard", "events": false, "snapshot_revision": true, "session_id": true, "snapshot_change_age_ms": true
            }),
        ),
        path if path.starts_with("/api/v1/devices/") => device_response(path, devices, age),
        _ => (404, json!({"error":"not_found"})),
    }
}

// Dashboard identifiers are session-local, never durable hardware identities.
fn device_response(path: &str, devices: &Value, age: Duration) -> (u16, Value) {
    let Some((pid, instance)) = path
        .strip_prefix("/api/v1/devices/")
        .and_then(|p| p.split_once('/'))
    else {
        return (400, json!({"error":"invalid_device_identifier"}));
    };
    if pid.len() != 4
        || !pid.bytes().all(|b| b.is_ascii_hexdigit())
        || instance.is_empty()
        || !instance.bytes().all(|b| b.is_ascii_digit())
    {
        return (400, json!({"error":"invalid_device_identifier"}));
    }
    let Ok(instance) = instance.parse::<u64>() else {
        return (400, json!({"error":"invalid_device_identifier"}));
    };
    let Some(rows) = devices.as_array() else {
        return (503, json!({"error":"snapshot_unavailable"}));
    };
    let mut matches = rows.iter().filter(|row| {
        row["pid"]
            .as_str()
            .is_some_and(|p| p.eq_ignore_ascii_case(pid))
            && row["instance"].as_u64() == Some(instance)
    });
    let Some(row) = matches.next() else {
        return (404, json!({"error":"device_not_found"}));
    };
    if matches.next().is_some() {
        return (409, json!({"error":"ambiguous_device_identifier"}));
    }
    (
        200,
        json!({"device":row,"snapshot_age_ms":age.as_millis(),"source":"cached_dashboard"}),
    )
}

// Require one local authority even for clients with a valid token.
fn local_authority(request: &str, port: u16) -> bool {
    let mut hosts = request
        .split("\r\n")
        .skip(1)
        .take_while(|line| !line.is_empty())
        .filter_map(|line| line.split_once(':'))
        .filter(|(name, _)| name.eq_ignore_ascii_case("host"))
        .map(|(_, value)| value.trim_matches([' ', '\t']));
    let Some(host) = hosts.next() else {
        return false;
    };
    if hosts.next().is_some() {
        return false;
    }
    let host = match host.split_once(':') {
        Some((name, number)) if number == port.to_string() => name,
        None if port == 80 => host,
        _ => return false,
    };
    host == "127.0.0.1" || host.eq_ignore_ascii_case("localhost")
}

// On Windows, shutting down a socket clone can leave an in-flight read
// waiting for its full timeout. Park only when the local socket would block
// so the listener can wake every client immediately on stop or token change.
fn client_io<T>(
    stop: &AtomicBool,
    deadline: Instant,
    mut operation: impl FnMut() -> io::Result<T>,
) -> io::Result<T> {
    loop {
        if stop.load(Ordering::Acquire) {
            return Err(io::ErrorKind::ConnectionAborted.into());
        }
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        match operation() {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                thread::park_timeout(left.min(Duration::from_millis(10)));
            }
            result => return result,
        }
    }
}

fn read_request(
    stream: &mut impl Read,
    read_timeout: Duration,
    request_timeout: Duration,
    stop: &AtomicBool,
) -> io::Result<Option<String>> {
    let deadline = Instant::now() + request_timeout;
    let mut request = Vec::new();
    let mut buf = [0u8; 1024];
    while request.len() < MAX_HEADER_BYTES {
        let read_by = deadline.min(Instant::now() + read_timeout);
        let n = client_io(stop, read_by, || stream.read(&mut buf))?;
        if n == 0 || request.len() + n > MAX_HEADER_BYTES || Instant::now() >= deadline {
            return Ok(None);
        }
        // A terminator may straddle two reads. Avoid rescanning the entire
        // header for every byte a slow client sends.
        let start = request.len().saturating_sub(3);
        request.extend_from_slice(&buf[..n]);
        if let Some(end) = request[start..].windows(4).position(|w| w == b"\r\n\r\n") {
            if start + end + 4 != request.len() {
                return Ok(None);
            }
            return Ok(String::from_utf8(request).ok());
        }
    }
    Ok(None)
}

fn serve(
    stream: &mut TcpStream,
    token: &str,
    data: &Mutex<Snapshot>,
    session_id: &str,
    read_timeout: Duration,
    request_timeout: Duration,
    stop: &AtomicBool,
) -> io::Result<()> {
    let Some(request) = read_request(stream, read_timeout, request_timeout, stop)? else {
        return Ok(());
    };
    let snapshot = data
        .lock()
        .map_err(|_| std::io::Error::other("snapshot unavailable"))?
        .clone();
    let (code, mut body) = if local_authority(&request, stream.local_addr()?.port()) {
        response(
            &request,
            token,
            &snapshot.devices,
            snapshot.refreshed_at.elapsed(),
        )
    } else {
        (400, json!({"error":"bad_request"}))
    };
    if code == 200 && body.get("snapshot_age_ms").is_some() {
        attach_snapshot_metadata(&mut body, snapshot.revision, session_id);
        body["snapshot_change_age_ms"] = if snapshot.devices.is_array() {
            json!(snapshot.changed_at.elapsed().as_millis())
        } else {
            Value::Null
        };
    }
    let reason = match code {
        200 => "OK",
        400 => "Bad Request",
        401 => "Unauthorized",
        404 => "Not Found",
        405 => "Method Not Allowed",
        409 => "Conflict",
        _ => "Service Unavailable",
    };
    let body = body.to_string();
    let extra = match code {
        401 => "WWW-Authenticate: Bearer\r\n",
        405 => "Allow: GET\r\n",
        _ => "",
    };
    let reply = format!(
        "HTTP/1.1 {code} {reason}\r\nContent-Type: application/json\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n{extra}Content-Length: {}\r\n\r\n{body}",
        body.len()
    );
    let write_by = Instant::now() + Duration::from_millis(250);
    let mut pending = reply.as_bytes();
    while !pending.is_empty() {
        let n = client_io(stop, write_by, || stream.write(pending))?;
        if n == 0 {
            return Err(io::ErrorKind::WriteZero.into());
        }
        pending = &pending[n..];
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_explicit_and_valid_settings_can_select_a_loopback_address() {
        use std::env::VarError;
        let token = "a".repeat(32);
        let config = |enabled: Option<&str>, port: Result<&str, VarError>, token: &str| {
            Config::from_variables(|name| match name {
                "UNSYNAPSED_API" => enabled.map(str::to_owned).ok_or(VarError::NotPresent),
                "UNSYNAPSED_API_PORT" => port.clone().map(str::to_owned),
                "UNSYNAPSED_API_TOKEN" => Ok(token.to_owned()),
                _ => panic!("Unexpected environment lookup"),
            })
        };
        for enabled in [None, Some(""), Some("true"), Some("0"), Some("1 ")] {
            assert!(config(enabled, Ok("8765"), &token).address().is_err());
        }
        for port in [
            Ok(""),
            Ok("0"),
            Ok("+8765"),
            Ok("65536"),
            Ok("localhost:8765"),
            Err(VarError::NotUnicode("invalid".into())),
        ] {
            let invalid = config(Some("1"), port, &token);
            assert_eq!(invalid.port, 0);
            assert!(invalid.address().is_err());
        }
        for invalid in [
            "",
            &"a".repeat(31),
            &"a".repeat(257),
            &format!("{token}="),
            &format!("{token}\n"),
        ] {
            assert!(config(Some("1"), Ok("8765"), invalid).address().is_err());
        }
        for (port, expected) in [(Err(VarError::NotPresent), 8765), (Ok("12345"), 12345)] {
            let address = config(Some("1"), port, &token).address().unwrap();
            assert_eq!(address, SocketAddrV4::new(Ipv4Addr::LOCALHOST, expected));
        }
    }

    #[test]
    fn header_reader_accepts_fragmentation_and_rejects_overflow_or_pipelining() {
        let stop = AtomicBool::new(false);
        let timeout = Duration::from_secs(2);
        let request = b"GET /api/v1/status HTTP/1.1\r\nHost: localhost:8765\r\n\r\n";
        for offset in 0..=request.len() {
            let mut reader = request[..offset].chain(&request[offset..]);
            let parsed = read_request(&mut reader, timeout, timeout, &stop)
                .unwrap()
                .unwrap();
            assert_eq!(parsed.as_bytes(), request);
        }
        let exact = format!("{}\r\n\r\n", "a".repeat(MAX_HEADER_BYTES - 4));
        assert!(
            read_request(&mut exact.as_bytes(), timeout, timeout, &stop)
                .unwrap()
                .is_some()
        );
        for bytes in [
            format!("x{exact}").into_bytes(),
            [request.as_slice(), request.as_slice()].concat(),
            request[..request.len() - 1].to_vec(),
            b"\xff\r\n\r\n".to_vec(),
        ] {
            assert!(
                read_request(&mut bytes.as_slice(), timeout, timeout, &stop)
                    .unwrap()
                    .is_none()
            );
        }
        let mut unread = request.as_slice();
        stop.store(true, Ordering::Release);
        assert_eq!(
            read_request(&mut unread, timeout, timeout, &stop)
                .unwrap_err()
                .kind(),
            io::ErrorKind::ConnectionAborted
        );
        assert_eq!(unread, request);
    }

    #[test]
    fn require_one_loopback_authority_on_the_bound_port() {
        let request = |headers: &str| format!("GET /api/v1/devices HTTP/1.1\r\n{headers}\r\n\r\n");
        for headers in ["Host: 127.0.0.1:8765", "hOsT: LocalHost:8765\t"] {
            assert!(local_authority(&request(headers), 8765));
        }
        for headers in [
            "",
            "Host: localhost",
            "Host: 127.0.0.1:8766",
            "Host: different.invalid:8765",
            "Host: 127.0.0.1:8765\r\nHost: 127.0.0.1:8765",
            "Host: localhost:8765:8765",
            "Host: localhost@invalid:8765",
        ] {
            assert!(!local_authority(&request(headers), 8765));
        }
        assert!(local_authority(&request("Host: 127.0.0.1"), 80));
    }

    #[test]
    fn partial_clients_allow_other_requests_and_do_not_delay_shutdown() {
        let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
        let address = listener.local_addr().unwrap();
        let token = "a".repeat(32);
        let server = Server::start_listener(
            listener,
            token.clone(),
            Duration::from_secs(10),
            Duration::from_secs(10),
        )
        .unwrap();
        let begin = || {
            let mut stream = TcpStream::connect(address).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(4)))
                .unwrap();
            stream
                .write_all(b"GET /api/v1/status HTTP/1.1\r\n")
                .unwrap();
            stream
        };
        let finish = |mut stream: TcpStream| {
            write!(
                stream,
                "Host: {address}\r\nAuthorization: Bearer {token}\r\n\r\n"
            )
            .unwrap();
            let mut reply = String::new();
            stream.read_to_string(&mut reply).unwrap();
            assert!(reply.starts_with("HTTP/1.1 200 OK"));
        };

        // Requests arrive in order. Complete the third before the second,
        // keeping the first incomplete through shutdown.
        let mut waiting = begin();
        let fragmented = begin();
        finish(begin());
        finish(fragmented);
        let start = Instant::now();
        drop(server);
        assert!(
            start.elapsed() < Duration::from_secs(3),
            "waited for the client timeout"
        );
        match waiting.read(&mut [0]) {
            Ok(0) => {}
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::ConnectionReset | std::io::ErrorKind::ConnectionAborted
                ) => {}
            other => panic!("client still open after shutdown: {other:?}"),
        }
    }

    #[test]
    fn interrupted_or_blocked_io_keeps_its_deadline_and_respects_cancellation() {
        let stop = AtomicBool::new(false);
        let mut calls = 0;
        let limit = Instant::now() + Duration::from_secs(3);
        let read = client_io(&stop, limit, || {
            calls += 1;
            match calls {
                1 => Err(io::ErrorKind::Interrupted.into()),
                2 => Err(io::ErrorKind::WouldBlock.into()),
                _ => Ok(7),
            }
        });
        assert_eq!(read.unwrap(), 7);
        let expired = client_io::<()>(&stop, Instant::now(), || panic!("late I/O"));
        assert_eq!(expired.unwrap_err().kind(), io::ErrorKind::TimedOut);

        let cancelled = client_io::<()>(&stop, limit, || {
            assert!(!stop.swap(true, Ordering::Release), "retried after stop");
            Err(io::ErrorKind::WouldBlock.into())
        });
        assert_eq!(
            cancelled.unwrap_err().kind(),
            io::ErrorKind::ConnectionAborted
        );
    }

    #[test]
    fn config_defaults_and_token_generation() {
        let mut config = Config::default();
        assert!(!config.enabled);
        assert_eq!(config.port, 8765);
        assert!(!config.valid_token());
        config.regenerate().unwrap();
        assert!(config.valid_token());
        let old = config.token.clone();
        config.regenerate().unwrap();
        assert_ne!(old, config.token);
        let restored: Config =
            serde_json::from_value(serde_json::to_value(&config).unwrap()).unwrap();
        assert!(restored == config);
    }

    #[test]
    fn unchanged_snapshot_reuses_allocation_and_revision() {
        let start = Instant::now();
        let mut data = Snapshot::pending(start);
        data.update(json!([]), start);
        assert_eq!(data.revision, 1);
        let original = data.devices.clone();
        let refresh = start + Duration::from_secs(1);
        data.update(json!([]), refresh);
        assert!(Arc::ptr_eq(&original, &data.devices));
        assert_eq!(data.refreshed_at, refresh);
        assert_eq!(data.changed_at, start);
        assert_eq!(data.revision, 1);
        let change = refresh + Duration::from_secs(1);
        data.update(json!([{"pid":"02B4"}]), change);
        assert_eq!(data.revision, 2);
        assert_eq!(data.changed_at, change);
        assert_eq!(data.refreshed_at, change);
        assert!(!Arc::ptr_eq(&original, &data.devices));
    }
    #[test]
    fn snapshot_metadata_distinguishes_sessions() {
        let mut first = json!({});
        let mut second = json!({});
        attach_snapshot_metadata(&mut first, 1, "first");
        attach_snapshot_metadata(&mut second, 1, "second");
        assert_eq!(first["snapshot_revision"], second["snapshot_revision"]);
        assert_ne!(first["session_id"], second["session_id"]);
    }
    #[test]
    fn read_only_and_authenticated() {
        let data = json!([]);
        let check = |request| response(request, "secret", &data, Duration::ZERO).0;
        assert_eq!(check("GET /api/v1/devices HTTP/1.1\r\n\r\n"), 401);
        assert_eq!(
            check("GET /api/v1/devices HTTP/1.1\r\nAuthorization: Bearer secret\r\n\r\n"),
            200
        );
        assert_eq!(
            check("POST /api/v1/devices HTTP/1.1\r\nAuthorization: Bearer secret\r\n\r\n"),
            405
        );
        assert_eq!(
            check(
                "GET /api/v1/devices HTTP/1.1\r\nAuthorization: Bearer secret\r\nOrigin: https://example.com\r\n\r\n"
            ),
            400
        );
    }
    #[test]
    fn a_lost_scan_revokes_the_cached_inventory_until_a_fresh_scan() {
        let start = Instant::now();
        let time = |seconds| start + Duration::from_secs(seconds);
        let mut data = Snapshot::pending(start);
        data.update(Value::Null, time(1));
        assert_eq!((data.refreshed_at, data.revision), (start, 0));
        data.update(json!([{"pid":"00AF"}]), time(2));
        assert_eq!(data.revision, 1);
        data.update(Value::Null, time(3));
        assert!(data.devices.is_null());
        assert_eq!(data.revision, 2);
        data.update(Value::Null, time(4));
        assert_eq!((data.refreshed_at, data.revision), (time(3), 2));
        assert_eq!(data.changed_at, time(3));
        data.update(json!([]), time(5));
        assert_eq!(data.revision, 3);
        assert!(data.devices.as_array().unwrap().is_empty());
    }

    #[test]
    fn status_distinguishes_pending_and_empty() {
        let request = "GET /api/v1/status HTTP/1.1\r\nAuthorization: Bearer secret\r\n\r\n";
        let pending = response(request, "secret", &Value::Null, Duration::ZERO).1;
        assert_eq!(pending["snapshot_state"], "pending");
        assert!(pending["device_count"].is_null());
        let ready = response(request, "secret", &json!([]), Duration::ZERO).1;
        assert_eq!(ready["snapshot_state"], "ready");
        assert_eq!(ready["device_count"], 0);
    }
    #[test]
    fn rejects_ambiguous_headers() {
        let check = |headers: &str| {
            response(
                &format!(
                    "GET /api/v1/status HTTP/1.1\r\nAuthorization: Bearer secret\r\n{headers}\r\n"
                ),
                "secret",
                &Value::Null,
                Duration::ZERO,
            )
            .0
        };
        assert_eq!(check("Origin : https://example.com\r\n"), 400);
        assert_eq!(check("Content-Length: 0\r\nContent-Length: 0\r\n"), 400);
        assert_eq!(check("Transfer-Encoding: chunked\r\n"), 400);
        assert_eq!(check("Content-Length: 1\r\n"), 400);
        assert_eq!(check("Content-Length: \u{00A0}0\r\n"), 400);
        assert_eq!(check("oRiGin: null\r\n"), 400);
        assert_eq!(check("Authorization: Bearer secret\r\n"), 400);
        assert_eq!(check("X-Test: ok\r\nContent-Length: 0\r\n"), 200);
    }

    #[test]
    fn token_rotation_applies_to_every_endpoint_and_bad_request_lines_stay_inert() {
        let devices = json!([{"pid":"00F1", "instance":0, "name":"example"}]);
        let call = |line: &str, bearer: &str| {
            let request =
                format!("{line}\r\nHost: 127.0.0.1:8765\r\nAuthorization: Bearer {bearer}\r\n\r\n");
            response(&request, "new", &devices, Duration::ZERO)
        };
        for path in [
            "/api/v1/status",
            "/api/v1/devices",
            "/api/v1/devices/00F1/0",
            "/api/v1/openapi.json",
            "/api/v1/capabilities",
        ] {
            let line = format!("GET {path} HTTP/1.1");
            assert_eq!(call(&line, "new").0, 200);
            for invalid in ["old", "new\u{00a0}", "NEW", ""] {
                let (code, body) = call(&line, invalid);
                assert_eq!(code, 401);
                assert_eq!(body, json!({"error":"unauthorized"}));
            }
            assert_eq!(call(&format!("PUT {path} HTTP/1.1"), "new").0, 405);
        }
        for line in [
            "GET\n/api/v1/status HTTP/1.1",
            "GET  /api/v1/status HTTP/1.1",
            "GET /api/v1/status\tHTTP/1.1",
            "GET /api/v1/status HTTP/1.1 extra",
            "GET https://example.invalid/api/v1/status HTTP/1.1",
            "GET /api/v1/status HTTP/2",
        ] {
            assert_eq!(call(line, "new").0, 400);
        }
    }
    #[test]
    fn device_lookup_and_discovery() {
        let data = json!([{"pid":"02B4","instance":0,"polling_hz":null}, {"pid":"02B4","instance":1,"polling_hz":1000}]);
        let get = |path: &str, data: &Value| {
            response(
                &format!("GET {path} HTTP/1.1\r\nAuthorization: Bearer secret\r\n\r\n"),
                "secret",
                data,
                Duration::ZERO,
            )
        };
        let (code, body) = get("/api/v1/devices/02b4/1", &data);
        assert_eq!(code, 200);
        assert_eq!(body["device"]["polling_hz"], json!(1000));
        assert!(get("/api/v1/devices/02B4/0", &data).1["device"]["polling_hz"].is_null());
        assert_eq!(get("/api/v1/devices/02B4/2", &data).0, 404);
        assert_eq!(get("/api/v1/devices/02B4/-1", &data).0, 400);
        assert_eq!(get("/api/v1/devices/02B4/0", &Value::Null).0, 503);
        assert_eq!(
            get(
                "/api/v1/devices/02B4/0",
                &json!([data[0].clone(), data[0].clone()])
            )
            .0,
            409
        );
        assert_eq!(get("/api/v1/capabilities", &Value::Null).0, 200);
        assert_eq!(
            response(
                "GET /api/v1/capabilities HTTP/1.1\r\n\r\n",
                "secret",
                &data,
                Duration::ZERO
            )
            .0,
            401
        );
    }

    #[test]
    fn openapi_matches_discovery_and_requires_auth() {
        let get = |path: &str| {
            response(
                &format!("GET {path} HTTP/1.1\r\nAuthorization: Bearer secret\r\n\r\n"),
                "secret",
                &Value::Null,
                Duration::ZERO,
            )
        };
        let (code, schema) = get("/api/v1/openapi.json");
        assert_eq!(code, 200);
        assert_eq!(schema["openapi"], "3.1.0");
        let (_, capabilities) = get("/api/v1/capabilities");
        let paths = schema["paths"].as_object().unwrap();
        let endpoints = capabilities["endpoints"].as_array().unwrap();
        assert_eq!(paths.len(), endpoints.len());
        for endpoint in endpoints {
            let methods = paths[endpoint.as_str().unwrap()].as_object().unwrap();
            assert_eq!(methods.len(), 1);
            assert!(methods.contains_key("get"));
        }
        let fields = schema["components"]["schemas"]["Device"]["properties"]
            .as_object()
            .unwrap();
        let advertised = capabilities["device_fields"].as_array().unwrap();
        assert_eq!(fields.len(), advertised.len());
        for field in advertised {
            assert!(fields.contains_key(field.as_str().unwrap()));
        }
        assert_eq!(
            response(
                "GET /api/v1/openapi.json HTTP/1.1\r\n\r\n",
                "secret",
                &Value::Null,
                Duration::ZERO
            )
            .0,
            401
        );
    }
}
