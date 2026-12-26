//! Opt-in, read-only loopback API. Never opens devices or profile libraries.
use ring::rand::{SecureRandom, SystemRandom};
use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    net::{Shutdown, TcpListener, TcpStream},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

const MAX_CLIENTS: usize = 4;

type Snapshot = (Instant, Arc<Value>, u64, Instant);

pub(crate) struct Server {
    snapshot: Arc<Mutex<Snapshot>>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
    active_streams: Arc<Mutex<[Option<TcpStream>; MAX_CLIENTS]>>,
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
            port: 8765,
            token: String::new(),
        }
    }
}
impl Config {
    pub(crate) fn from_env() -> Self {
        Self {
            enabled: std::env::var("UNSYNAPSED_API").ok().as_deref() == Some("1"),
            port: std::env::var("UNSYNAPSED_API_PORT").map_or(8765, |v| v.parse().unwrap_or(0)),
            token: std::env::var("UNSYNAPSED_API_TOKEN").unwrap_or_default(),
        }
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
        anyhow::ensure!(
            config.enabled && config.valid_token(),
            "Invalid API configuration"
        );
        let port = config.port;
        let token = config.token.clone();
        anyhow::ensure!(port != 0, "API port must be nonzero");
        let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, port))?;
        Self::start_listener(
            listener,
            token,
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
        let snapshot = Arc::new(Mutex::new((
            Instant::now(),
            Arc::new(Value::Null),
            0,
            Instant::now(),
        )));
        let stop = Arc::new(AtomicBool::new(false));
        let (data, quit) = (snapshot.clone(), stop.clone());
        let active_streams = Arc::new(Mutex::new(std::array::from_fn::<_, MAX_CLIENTS, _>(|_| {
            None::<TcpStream>
        })));
        let active = active_streams.clone();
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
                    for (index, client) in clients.iter_mut().enumerate() {
                        if client.as_ref().is_some_and(|handle| handle.is_finished()) {
                            if let Some(handle) = client.take() {
                                let _ = handle.join();
                            }
                            if let Ok(mut streams) = active.lock() {
                                streams[index] = None;
                            }
                        }
                    }
                    let Some(index) = clients.iter().position(Option::is_none) else {
                        thread::park_timeout(Duration::from_millis(10));
                        continue;
                    };
                    match listener.accept() {
                        Ok((mut stream, _)) => {
                            // Accepted sockets can inherit nonblocking mode on Windows.
                            // Client workers use blocking reads with bounded timeouts.
                            if stream.set_nonblocking(false).is_err() {
                                continue;
                            }
                            {
                                let Ok(mut streams) = active.lock() else {
                                    break;
                                };
                                if quit.load(Ordering::Acquire) {
                                    break;
                                }
                                let Ok(handle) = stream.try_clone() else {
                                    continue;
                                };
                                streams[index] = Some(handle);
                            }
                            let (data, token, session_id) =
                                (data.clone(), token.clone(), session_id.clone());
                            match thread::Builder::new()
                                .name("local-api-client".into())
                                .spawn(move || {
                                    let _ = serve(
                                        &mut stream,
                                        &token,
                                        &data,
                                        &session_id,
                                        read_timeout,
                                        request_timeout,
                                    );
                                    let _ = stream.shutdown(Shutdown::Both);
                                }) {
                                Ok(handle) => clients[index] = Some(handle),
                                Err(_) => {
                                    if let Ok(mut streams) = active.lock() {
                                        streams[index] = None;
                                    }
                                }
                            }
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                            // Back off when there are no waiting clients.
                            thread::park_timeout(Duration::from_millis(50))
                        }
                        Err(_) => break,
                    }
                }
                shutdown_clients(&active);
                for handle in clients.into_iter().flatten() {
                    let _ = handle.join();
                }
            })?;
        Ok(Self {
            snapshot,
            stop,
            thread: Some(thread),
            active_streams,
        })
    }

    pub(crate) fn running(&self) -> bool {
        self.thread
            .as_ref()
            .is_some_and(|thread| !thread.is_finished())
    }

    pub(crate) fn publish(&self, devices: Value) {
        if let Ok(mut data) = self.snapshot.lock() {
            update_snapshot(&mut data, devices);
        }
    }
}

fn update_snapshot(data: &mut (Instant, Arc<Value>, u64, Instant), devices: Value) {
    data.0 = Instant::now();
    if data.1.as_ref() != &devices {
        data.1 = Arc::new(devices);
        data.2 = data.2.saturating_add(1);
        data.3 = data.0;
    }
}

fn attach_snapshot_metadata(body: &mut Value, revision: u64, session_id: &str) {
    body["snapshot_revision"] = json!(revision);
    body["session_id"] = json!(session_id);
}

fn shutdown_clients(active: &Mutex<[Option<TcpStream>; MAX_CLIENTS]>) {
    if let Ok(streams) = active.lock() {
        for stream in streams.iter().flatten() {
            let _ = stream.shutdown(Shutdown::Both);
        }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        shutdown_clients(&self.active_streams);
        if let Some(thread) = self.thread.take() {
            thread.thread().unpark();
            let _ = thread.join();
        }
    }
}

#[allow(deprecated)] // ring provides the existing constant-time comparison.
fn response(request: &str, token: &str, devices: &Value, age: Duration) -> (u16, Value) {
    let mut lines = request.split("\r\n");
    let Some(line) = lines.next() else {
        return (400, json!({"error":"bad_request"}));
    };
    let parts: Vec<_> = line.split_ascii_whitespace().collect();
    if parts.len() != 3 || !matches!(parts[2], "HTTP/1.0" | "HTTP/1.1") {
        return (400, json!({"error":"bad_request"}));
    }
    let mut auth = None;
    let mut content_length_seen = false;
    for line in lines.take_while(|line| !line.is_empty()) {
        let Some((name, value)) = line.split_once(':') else {
            return (400, json!({"error":"bad_request"}));
        };
        if name.is_empty()
            || !name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b))
            || value.bytes().any(|b| b < 32 && b != b'\t' || b == 127)
        {
            return (400, json!({"error":"bad_request"}));
        }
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
            auth = Some(value.trim());
        }
        if name.eq_ignore_ascii_case("origin")
            || name.eq_ignore_ascii_case("transfer-encoding")
            || (name.eq_ignore_ascii_case("content-length") && value.trim() != "0")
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
    if parts[0] != "GET" {
        return (405, json!({"error":"read_only"}));
    }
    match parts[1] {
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

fn serve(
    stream: &mut TcpStream,
    token: &str,
    data: &Mutex<(Instant, Arc<Value>, u64, Instant)>,
    session_id: &str,
    read_timeout: Duration,
    request_timeout: Duration,
) -> std::io::Result<()> {
    stream.set_read_timeout(Some(read_timeout))?;
    stream.set_write_timeout(Some(Duration::from_millis(250)))?;
    let deadline = Instant::now() + request_timeout;
    let mut request = Vec::new();
    let mut buf = [0u8; 1024];
    while !request.windows(4).any(|w| w == b"\r\n\r\n") {
        if Instant::now() >= deadline || request.len() >= 8192 {
            return Ok(());
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Ok(());
        }
        stream.set_read_timeout(Some(remaining.min(read_timeout)))?;
        let n = stream.read(&mut buf)?;
        if n == 0 || Instant::now() >= deadline {
            return Ok(());
        }
        request.extend_from_slice(&buf[..n]);
    }
    if request.len() > 8192
        || request.windows(4).position(|w| w == b"\r\n\r\n") != Some(request.len() - 4)
    {
        return Ok(());
    }
    let Ok(request) = std::str::from_utf8(&request) else {
        return Ok(());
    };
    let (stamp, devices, revision, changed_at) = data
        .lock()
        .map_err(|_| std::io::Error::other("snapshot unavailable"))?
        .clone();
    let (code, mut body) = if local_authority(request, stream.local_addr()?.port()) {
        response(request, token, &devices, stamp.elapsed())
    } else {
        (400, json!({"error":"bad_request"}))
    };
    if code == 200 && body.get("snapshot_age_ms").is_some() {
        attach_snapshot_metadata(&mut body, revision, session_id);
        body["snapshot_change_age_ms"] = if devices.is_array() {
            json!(changed_at.elapsed().as_millis())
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
    write!(
        stream,
        "HTTP/1.1 {code} {reason}\r\nContent-Type: application/json\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n{extra}Content-Length: {}\r\n\r\n{body}",
        body.len()
    )
}

#[cfg(test)]
mod tests {
    use super::*;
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
    fn slow_client_does_not_block_another_client() {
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
        let mut slow = TcpStream::connect(address).unwrap();
        slow.write_all(b"GET /api/v1/status HTTP/1.1\r\n").unwrap();
        let deadline = Instant::now() + Duration::from_secs(4);
        while !server
            .active_streams
            .lock()
            .unwrap()
            .iter()
            .any(Option::is_some)
        {
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(1));
        }
        let mut fast = TcpStream::connect(address).unwrap();
        fast.set_read_timeout(Some(Duration::from_secs(4))).unwrap();
        // Both connections must be admitted before either request is complete.
        let deadline = Instant::now() + Duration::from_secs(4);
        while server
            .active_streams
            .lock()
            .unwrap()
            .iter()
            .flatten()
            .count()
            < 2
        {
            assert!(
                Instant::now() < deadline,
                "connections were not admitted concurrently"
            );
            thread::sleep(Duration::from_millis(1));
        }
        write!(
            fast,
            "GET /api/v1/status HTTP/1.1\r\nHost: {address}\r\nAuthorization: Bearer {token}\r\n\r\n"
        )
        .unwrap();
        let mut reply = String::new();
        fast.read_to_string(&mut reply).unwrap();
        assert!(reply.starts_with("HTTP/1.1 200 OK"));
        // A partial request must not prevent shutdown, either.
        drop(server);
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
        let mut data = (Instant::now(), Arc::new(Value::Null), 0, Instant::now());
        update_snapshot(&mut data, json!([]));
        assert_eq!(data.2, 1);
        let original = data.1.clone();
        let previous_change = data.3;
        update_snapshot(&mut data, json!([]));
        assert!(Arc::ptr_eq(&original, &data.1));
        assert_eq!(data.3, previous_change);
        assert_eq!(data.2, 1);
        update_snapshot(&mut data, json!([{"pid":"02B4"}]));
        assert_eq!(data.2, 2);
        assert_eq!(data.3, data.0);
        assert!(!Arc::ptr_eq(&original, &data.1));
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
        assert_eq!(check("Authorization: Bearer secret\r\n"), 400);
        assert_eq!(check("X-Test: ok\r\nContent-Length: 0\r\n"), 200);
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
