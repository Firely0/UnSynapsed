//! Loopback-only HTTP/1.x transport. Native by default. An operator may
//! opt in one exact web origin on HTTPS only. No proxy, DNS or LAN bind.
use httparse::{EMPTY_HEADER, Request, Status};
use serde_json::{Value, json};
use std::{io, sync::Arc, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    time::timeout,
};

const HEADER_LIMIT: usize = 8192;
pub(super) const BODY_LIMIT: usize = 2 * 1024 * 1024;
pub(super) const IO_LIMIT: Duration = Duration::from_secs(4);

pub(super) struct Message {
    pub method: String,
    pub path: String,
    pub body: Value,
    pub origin: Option<Arc<str>>,
    close: bool,
}

#[derive(Clone, Copy)]
enum Framing {
    Fixed(usize),
    Chunked,
}

struct Head {
    size: usize,
    framing: Framing,
    method: String,
    path: String,
    close: bool,
    expect: bool,
    web: bool,
}

fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "Invalid local SDK request")
}

pub(super) fn local_host(value: &str, port: u16) -> bool {
    value.eq_ignore_ascii_case(&format!("localhost:{port}"))
        || value == format!("127.0.0.1:{port}")
        || value == format!("[::1]:{port}")
}

#[derive(Default)]
struct Web {
    browser: bool,
    referer: bool,
    origin: bool,
    preflight: bool,
    request_type: bool,
    media: Option<bool>,
}

impl Web {
    fn valid(&self, method: &str, len: usize) -> bool {
        if !self.origin {
            return !self.browser
                && !self.referer
                && !self.preflight
                && !self.request_type
                && method != "OPTIONS";
        }
        if method == "OPTIONS" {
            return self.preflight && len == 0;
        }
        // Only JSON with no credentials. Form submissions and opaque
        // origins cannot register a web session, including on loopback.
        !self.preflight && !self.request_type && (len == 0 || self.media == Some(true))
    }
}

fn header(data: &[u8], port: u16, origin: Option<&str>) -> io::Result<Option<Head>> {
    let mut headers = [EMPTY_HEADER; 40];
    let mut req = Request::new(&mut headers);
    let Status::Complete(size) = req.parse(data).map_err(|_| invalid())? else {
        return if data.len() < HEADER_LIMIT {
            Ok(None)
        } else {
            Err(invalid())
        };
    };
    if size > HEADER_LIMIT {
        return Err(invalid());
    }
    let method = req.method.ok_or_else(invalid)?;
    let path = req.path.ok_or_else(invalid)?;
    if !matches!(method, "GET" | "POST" | "PUT" | "DELETE" | "OPTIONS")
        || !path.starts_with('/')
        || path.len() > 96
    {
        return Err(invalid());
    }
    let mut framing = None;
    let mut host = false;
    let mut close = req.version != Some(1);
    let mut expect = false;
    let mut web = Web::default();
    for field in req.headers.iter() {
        let value = std::str::from_utf8(field.value)
            .map_err(|_| invalid())?
            .trim();
        let name = field.name.to_ascii_lowercase();
        match name.as_str() {
            "host" => {
                if host || !local_host(value, port) {
                    return Err(invalid());
                }
                host = true;
            }
            "transfer-encoding"
                if framing.is_none()
                    && req.version == Some(1)
                    && matches!(method, "POST" | "PUT")
                    && value.eq_ignore_ascii_case("chunked") =>
            {
                framing = Some(Framing::Chunked);
            }
            "transfer-encoding" | "trailer" | "upgrade" | "content-encoding" | "cookie"
            | "authorization" => {
                return Err(invalid());
            }
            "expect" => {
                if expect || req.version != Some(1) || !value.eq_ignore_ascii_case("100-continue") {
                    return Err(invalid());
                }
                expect = true;
            }
            "origin" if !web.origin && origin == Some(value) => web.origin = true,
            "access-control-request-method"
                if !web.preflight && matches!(value, "GET" | "POST" | "PUT" | "DELETE") =>
            {
                web.preflight = true
            }
            "access-control-request-headers"
                if !web.request_type && value.eq_ignore_ascii_case("content-type") =>
            {
                web.request_type = true
            }
            "referer"
                if !web.referer
                    && origin.is_some_and(|site| {
                        value
                            .strip_prefix(site)
                            .is_some_and(|path| path.starts_with('/'))
                    }) =>
            {
                web.referer = true
            }
            "referer"
            | "origin"
            | "access-control-request-method"
            | "access-control-request-headers" => return Err(invalid()),
            key if key.starts_with("access-control-") => return Err(invalid()),
            key if key.starts_with("sec-fetch-") => web.browser = true,
            "content-type" if web.media.is_some() => return Err(invalid()),
            "content-type" => {
                let media = value.split(';').next().unwrap_or("").trim();
                web.media = Some(media.eq_ignore_ascii_case("application/json"));
            }
            "content-length" => {
                if framing.is_some() || !value.bytes().all(|v| v.is_ascii_digit()) {
                    return Err(invalid());
                }
                let n = value.parse::<usize>().map_err(|_| invalid())?;
                if n > BODY_LIMIT {
                    return Err(invalid());
                }
                framing = Some(Framing::Fixed(n));
            }
            "connection" => {
                close |= value
                    .split(',')
                    .any(|s| s.trim().eq_ignore_ascii_case("close"))
            }
            _ => {}
        }
    }
    let framing = framing.unwrap_or(Framing::Fixed(0));
    // Streaming JSON from native clients only. Keep browser requests on
    // the explicit media type and fixed-length path, including OPTIONS.
    let length = match framing {
        Framing::Fixed(n) => n,
        Framing::Chunked if web.origin => return Err(invalid()),
        Framing::Chunked => 0,
    };
    if !host || !web.valid(method, length) {
        return Err(invalid());
    }
    Ok(Some(Head {
        size,
        framing,
        method: method.into(),
        path: path.into(),
        close,
        web: web.origin,
        // .NET clients can set Expect on the whole session, including
        // bodyless heartbeats and DELETE. Reply directly in that case.
        expect: expect && !matches!(framing, Framing::Fixed(0)),
    }))
}

async fn more(
    s: &mut impl super::transport::Stream,
    buf: &mut Vec<u8>,
    block: &mut [u8],
) -> io::Result<()> {
    let n = s.read(block).await?;
    if n == 0 {
        return Err(invalid());
    }
    buf.extend_from_slice(&block[..n]);
    Ok(())
}

// HttpClient.PostAsJsonAsync can stream an unknown-length body. Compact
// strictly framed chunks in place, preserving any subsequent request. Bound
// the framing as well as the payload so tiny chunks cannot exhaust memory.
// No extensions, trailers, chained encodings or LF-only delimiters.
async fn chunks(
    s: &mut impl super::transport::Stream,
    buf: &mut Vec<u8>,
    block: &mut [u8],
    start: usize,
) -> io::Result<(usize, usize)> {
    const OVERHEAD_LIMIT: usize = 64 * 1024;
    let (mut cursor, mut decoded) = (start, start);
    loop {
        let digits = loop {
            let prefix = &buf[cursor..buf.len().min(cursor + 17)];
            if let Some(n) = prefix.iter().position(|b| !b.is_ascii_hexdigit()) {
                if n == 0 || prefix[n] != b'\r' {
                    return Err(invalid());
                }
                break n;
            }
            if prefix.len() > 16 {
                return Err(invalid());
            }
            more(s, buf, block).await?;
        };
        let hex = std::str::from_utf8(&buf[cursor..cursor + digits]).map_err(|_| invalid())?;
        let size = usize::from_str_radix(hex, 16).map_err(|_| invalid())?;
        if size > BODY_LIMIT - (decoded - start) || cursor - decoded + digits + 4 > OVERHEAD_LIMIT {
            return Err(invalid());
        }
        cursor += digits + 2;
        let end = cursor + size;
        while buf.len() < end + 2 {
            more(s, buf, block).await?;
        }
        if buf[cursor - 1] != b'\n' || &buf[end..end + 2] != b"\r\n" {
            return Err(invalid());
        }
        if size == 0 {
            return Ok((decoded, end + 2));
        }
        buf.copy_within(cursor..end, decoded);
        cursor = end + 2;
        decoded += size;
    }
}

async fn read(
    s: &mut impl super::transport::Stream,
    port: u16,
    buf: &mut Vec<u8>,
    origin: Option<&str>,
) -> io::Result<Option<Message>> {
    let mut block = [0u8; 8192];
    let head = loop {
        if let Some(head) = header(buf, port, origin)? {
            break head;
        }
        let size = s.read(&mut block).await?;
        if size == 0 {
            return Ok(None);
        }
        buf.extend_from_slice(&block[..size]);
    };
    // Older .NET clients can wait for acknowledgement before writing.
    let incomplete = match head.framing {
        Framing::Fixed(n) => buf.len() < head.size + n,
        Framing::Chunked => buf.len() == head.size,
    };
    if head.expect && incomplete {
        s.write_all(b"HTTP/1.1 100 Continue\r\n\r\n").await?;
        s.flush().await?;
    }
    let (end, consumed) = match head.framing {
        Framing::Fixed(n) => {
            let end = head.size + n;
            while buf.len() < end {
                more(s, buf, &mut block).await?;
            }
            (end, end)
        }
        Framing::Chunked => chunks(s, buf, &mut block, head.size).await?,
    };
    let body = if end == head.size {
        Value::Null
    } else {
        serde_json::from_slice(&buf[head.size..end]).map_err(|_| invalid())?
    };
    buf.drain(..consumed);
    Ok(Some(Message {
        method: head.method,
        path: head.path,
        body,
        close: head.close,
        origin: origin.filter(|_| head.web).map(Arc::from),
    }))
}

pub(super) async fn respond(
    s: &mut impl super::transport::Stream,
    status: &str,
    body: Value,
    close: bool,
    origin: Option<&str>,
) -> io::Result<()> {
    let headers=origin.map(|site| format!("Access-Control-Allow-Origin: {site}\r\nVary: Origin\r\nAccess-Control-Allow-Methods: GET, POST, PUT, DELETE\r\nAccess-Control-Allow-Headers: Content-Type\r\n")).unwrap_or_default();
    let data = body.to_string();
    let connection = if close { "close" } else { "keep-alive" };
    let message = format!(
        "HTTP/1.1 {status}\r\n{headers}Content-Type: application/json\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nConnection: {connection}\r\nContent-Length: {}\r\n\r\n{data}",
        data.len()
    );
    timeout(IO_LIMIT, s.write_all(message.as_bytes())).await??;
    timeout(IO_LIMIT, s.flush()).await??;
    Ok(())
}

pub(super) async fn handle(
    mut socket: impl super::transport::Stream,
    port: u16,
    origin: Option<&str>,
    mut dispatch: impl FnMut(Message) -> (Value, bool),
) -> io::Result<()> {
    let mut buf = Vec::with_capacity(4096);
    for turn in 1..=1024 {
        let message = match timeout(IO_LIMIT, read(&mut socket, port, &mut buf, origin)).await? {
            Ok(Some(m)) => m,
            Ok(None) => break,
            Err(_) => {
                respond(
                    &mut socket,
                    "400 Bad Request",
                    json!({"result":87}),
                    true,
                    None,
                )
                .await?;
                break;
            }
        };
        let close = message.close || turn == 1024;
        let allowed = message.origin.clone();
        let (reply, end) = if message.method == "OPTIONS" {
            // A CORS preflight must never create or refresh a session.
            (json!({}), false)
        } else {
            dispatch(message)
        };
        respond(
            &mut socket,
            "200 OK",
            reply,
            close || end,
            allowed.as_deref(),
        )
        .await?;
        if close || end {
            break;
        }
    }
    timeout(IO_LIMIT, socket.shutdown()).await??;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test(flavor = "current_thread")]
    async fn streaming_json_accepts_split_chunks_and_preserves_the_next_request() {
        let (mut client, mut socket) = tokio::io::duplex(16);
        let body = b"6\r\n{\"word\r\nA\r\n\":\"hello\"}\r\n0\r\n\r\n";
        let send = async {
            client.write_all(b"POST /razer/chromasdk HTTP/1.1\r\nHost: localhost:54235\r\nTransfer-Encoding: Chunked\r\nExpect: 100-continue\r\n\r\n").await.unwrap();
            let mut ack = [0; 25];
            client.read_exact(&mut ack).await.unwrap();
            assert_eq!(&ack, b"HTTP/1.1 100 Continue\r\n\r\n");
            for byte in body {
                client.write_all(&[*byte]).await.unwrap();
                tokio::task::yield_now().await;
            }
            client
                .write_all(b"GET /razer/chromasdk HTTP/1.1\r\nHost: localhost:54235\r\n\r\n")
                .await
                .unwrap();
            client.shutdown().await.unwrap();
        };
        let receive = async {
            let mut buf = Vec::new();
            let msg = read(&mut socket, 54235, &mut buf, None)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(msg.body, json!({"word":"hello"}));
            assert!(!msg.close);
            let next = read(&mut socket, 54235, &mut buf, None)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(next.method, "GET");
            assert_eq!(next.body, Value::Null);
        };
        timeout(IO_LIMIT, async {
            tokio::join!(send, receive);
        })
        .await
        .unwrap();
    }

    #[tokio::test(flavor = "current_thread")]
    async fn chunk_bounds_and_origin_checks_apply_before_dispatch() {
        let fields = "Host: localhost:54235\r\nTransfer-Encoding: chunked";
        let url = "https://app.example";
        for prefix in [
            "GET / HTTP/1.1",
            "POST / HTTP/1.0",
            "PUT / HTTP/1.1\r\nOrigin: https://app.example\r\nContent-Type: application/json",
        ] {
            assert!(
                header(
                    format!("{prefix}\r\n{fields}\r\n\r\n").as_bytes(),
                    54235,
                    Some(url)
                )
                .is_err()
            );
        }
        let input = format!("PUT /chromasdk/keyboard HTTP/1.1\r\n{fields}\r\n\r\n");
        let mut buf = format!("{input}2\r\n{{}}\r\n0\r\n\r\nNext").into_bytes();
        let (mut eof, _) = tokio::io::duplex(1);
        let msg = read(&mut eof, 54235, &mut buf, None)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(msg.body, json!({}));
        assert_eq!(buf, b"Next");
        for bad in [
            "2\r\n{}\r\n",
            "1\r\n{}\r\n0\r\n\r\n",
            "2\r\n{}\n0\r\n\r\n",
            "2\n{}\r\n0\r\n\r\n",
            "2;tag=x\r\n{}\r\n0\r\n\r\n",
            "0\r\nX: 1\r\n\r\n",
            "\r\n\r\n",
            "+0\r\n\r\n",
            "ffffffffffffffff\r\n",
            "00000000000000000\r\n",
            "2\r\n{}\r\n200000\r\n",
            &"1\r\n \r\n".repeat(13200),
        ] {
            let mut buf = format!("{input}{bad}").into_bytes();
            assert!(read(&mut eof, 54235, &mut buf, None).await.is_err());
        }
    }

    #[test]
    fn only_explicit_loopback_hosts_and_unambiguous_lengths_are_accepted() {
        let parse = |h: &str| {
            header(
                format!("POST /razer/chromasdk HTTP/1.1\r\n{h}\r\n\r\n").as_bytes(),
                54235,
                None,
            )
        };
        let valid = "Host: localhost:54235";
        assert!(parse(valid).unwrap().is_some());
        for bad in [
            "Host: localhost:1234",
            "Host: localhost.evil:54235",
            "Host: untrusted.invalid:54235",
            "Origin: null",
            "Transfer-Encoding: gzip, chunked",
            "Transfer-Encoding: chunked\r\nTransfer-Encoding: chunked",
            "Transfer-Encoding: chunked\r\nContent-Length: 0",
            "Content-Length: 10\r\nTransfer-Encoding: chunked",
            "Transfer-Encoding: chunked\r\nTrailer: field",
            "Content-Length: -1",
            "Content-Length: 10\r\nContent-length: 10",
            "Content-Length: 3000000",
            "Upgrade: websocket",
            "Referer: http://localhost/",
            "Sec-Fetch-Site: cross-site",
            "Expect: 100-continue\r\nTransfer-Encoding: gzip",
            "Expect: unknown\r\nContent-Length: 3",
            "Expect: 100-continue\r\nExpect: 100-continue",
            "Content-Length: 4\r\nExpect: 100-continue\r\nExpect: 100-continue",
        ] {
            assert!(parse(&format!("{valid}\r\n{bad}")).is_err(), "{bad}");
        }
        assert!(parse("Host: example.com:54235").is_err());
        assert!(parse("Host: 127.0.0.1:54235").unwrap().is_some());
        assert!(parse("").is_err());
        assert!(
            header(b"PUT /chromasdk/mouse HTTP/1.1\r\n", 54235, None)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn only_explicit_credential_free_json_or_its_preflight_is_a_web_client() {
        let site = "https://client.test";
        let request = |method: &str, fields: &str, sender| {
            header(format!(
            "{method} /razer/chromasdk HTTP/1.1\r\nHost: localhost:54236\r\n{fields}\r\n\r\n").as_bytes(),54236,sender)
        };
        let origin = format!("Origin: {site}\r\nSec-Fetch-Site: cross-site\r\nReferer: {site}/");
        let json = format!(
            "{origin}\r\nContent-Length: 2\r\nContent-Type: application/json; charset=utf-8"
        );
        let preflight = format!(
            "{origin}\r\nAccess-Control-Request-Method: PUT\r\nAccess-Control-Request-Headers: content-type"
        );
        assert!(request("POST", &json, Some(site)).unwrap().unwrap().web);
        assert!(
            request("OPTIONS", &preflight, Some(site))
                .unwrap()
                .unwrap()
                .web
        );
        assert!(request("POST", &json, None).is_err());
        assert!(request("OPTIONS", &origin, Some(site)).is_err());
        assert!(request("POST", &preflight, Some(site)).is_err());
        for bad in [
            format!("{json}\r\nCookie: secret"),
            format!("{json}\r\nOrigin: {site}"),
            format!("{json}\r\nAuthorization: ignored"),
            format!("{json}\r\nContent-Type: text/plain"),
            json.replace("application/json", "text/plain"),
            json.replace(site, "https://client.test.other"),
            json.replace("Origin: https://client.test", "Origin: null"),
            json.replace(
                &format!("Referer: {site}/"),
                "Referer: https://client.test.evil.test/",
            ),
        ] {
            assert!(request("POST", &bad, Some(site)).is_err(), "{bad}");
        }
    }
}
