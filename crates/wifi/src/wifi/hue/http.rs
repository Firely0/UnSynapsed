//! One request per pinned TLS socket. No DNS, proxies, redirects or retries.
//! Keep the application key out of URLs, logs and error chains.
use anyhow::{Context, Result, bail, ensure};
use std::{
    io::{Read, Write},
    net::Ipv4Addr,
};
use zeroize::Zeroizing;

const LIMIT: usize = 1024 * 1024;

pub(super) fn exchange(
    stream: &mut (impl Read + Write),
    ip: Ipv4Addr,
    key: Option<&str>,
    path: &str,
    body: Option<&str>,
) -> Result<Zeroizing<Vec<u8>>> {
    submit(stream, ip, key, path, body)?;
    finish(stream)
}
// After write_all the complete request may have reached the bridge,
// even if flush or the response fails.
pub(super) fn submit(
    stream: &mut impl Write,
    ip: Ipv4Addr,
    key: Option<&str>,
    path: &str,
    body: Option<&str>,
) -> Result<()> {
    let method = match (key, body) {
        (None, Some(_)) if path == "/api" => "POST",
        (Some(_), None) => "GET",
        (Some(_), Some(_)) => "PUT",
        _ => bail!("Invalid Hue operation"),
    };
    let body = body.unwrap_or_default();
    let mut request = Zeroizing::new(Vec::with_capacity(640));
    write!(
        request,
        "{method} {path} HTTP/1.1\r\nHost: {ip}\r\nConnection: close\r\nAccept: application/json\r\n"
    )?;
    if let Some(key) = key {
        ensure!(super::valid_key(key), "Invalid Hue application key");
        write!(request, "hue-application-key: {key}\r\n")?;
    }
    if !body.is_empty() {
        write!(
            request,
            "Content-Type: application/json\r\nContent-Length: {}\r\n",
            body.len()
        )?;
    }
    write!(request, "\r\n{body}")?;
    stream.write_all(&request)?;
    Ok(())
}

pub(super) fn finish(stream: &mut (impl Read + Write)) -> Result<Zeroizing<Vec<u8>>> {
    stream.flush()?;
    response(stream)
}

fn until(stream: &mut impl Read, end: &[u8], max: usize) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    while !bytes.ends_with(end) {
        ensure!(bytes.len() < max, "Hue response header too large");
        let mut byte = [0];
        stream.read_exact(&mut byte)?;
        bytes.push(byte[0]);
    }
    Ok(bytes)
}

fn parse<'a>(header: &'a [u8], headers: &mut [httparse::Header<'a>]) -> Result<usize> {
    let mut parsed = httparse::Response::new(headers);
    ensure!(
        parsed
            .parse(header)
            .is_ok_and(|status| status.is_complete()),
        "Incomplete Hue response"
    );
    match parsed.code {
        Some(200 | 201) => (),
        Some(401 | 403) => bail!(super::Refused(
            "Hue access denied. Pair with the bridge again"
        )),
        Some(400..=499) => bail!(super::Refused("Hue did not accept the request")),
        _ => bail!("Hue did not accept the request"),
    }
    Ok(parsed.headers.len())
}

// The application ID is distinct from the API key. It must be read from
// the paired bridge before comparing ownership of an Entertainment area.
pub(super) fn application(
    stream: &mut (impl Read + Write),
    ip: Ipv4Addr,
    key: &str,
) -> Result<String> {
    submit(stream, ip, Some(key), "/auth/v1", None)?;
    stream.flush()?;
    let header = until(stream, b"\r\n\r\n", 16 * 1024)?;
    let mut headers = [httparse::EMPTY_HEADER; 64];
    let n = parse(&header, &mut headers)?;
    let mut ids = headers[..n]
        .iter()
        .filter(|h| h.name.eq_ignore_ascii_case("hue-application-id"));
    let raw = ids
        .next()
        .context("This bridge did not return a Hue application ID")?;
    let value = std::str::from_utf8(raw.value)?.trim();
    ensure!(
        ids.next().is_none() && super::valid_id(value),
        "Unexpected Hue application ID"
    );
    Ok(value.to_owned())
}

fn response(stream: &mut impl Read) -> Result<Zeroizing<Vec<u8>>> {
    let header = until(stream, b"\r\n\r\n", 16 * 1024)?;
    let mut headers = [httparse::EMPTY_HEADER; 64];
    let n = parse(&header, &mut headers)?;
    let mut length = None;
    let mut chunked = false;
    for h in &headers[..n] {
        if h.name.eq_ignore_ascii_case("Content-Length") {
            ensure!(length.is_none(), "Ambiguous Hue response");
            length = Some(std::str::from_utf8(h.value)?.trim().parse::<usize>()?);
        } else if h.name.eq_ignore_ascii_case("Transfer-Encoding") {
            ensure!(
                !chunked && h.value.eq_ignore_ascii_case(b"chunked"),
                "Unsupported Hue encoding"
            );
            chunked = true;
        }
    }
    let mut data = Zeroizing::new(Vec::new());
    if let Some(len) = length {
        ensure!(!chunked && len <= LIMIT, "Invalid Hue response length");
        data.resize(len, 0);
        stream.read_exact(&mut data)?;
        return Ok(data);
    }
    ensure!(chunked, "Missing Hue response length");
    for _ in 0..4096 {
        let line = until(stream, b"\r\n", 32)?;
        let size = std::str::from_utf8(&line)?.trim();
        ensure!(
            size.bytes().all(|b| b.is_ascii_hexdigit()),
            "Invalid Hue chunk"
        );
        let n = usize::from_str_radix(size, 16).context("Invalid Hue chunk")?;
        let start = data.len();
        ensure!(n <= LIMIT - start, "Hue response too large");
        data.resize(start + n, 0);
        stream.read_exact(&mut data[start..])?;
        let mut end = [0; 2];
        stream.read_exact(&mut end)?;
        ensure!(end == *b"\r\n", "Invalid Hue chunk ending");
        if n == 0 {
            return Ok(data);
        }
    }
    bail!("Too many Hue chunks")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn application_key_is_only_in_the_authenticated_header() {
        struct Fixture {
            sent: Vec<u8>,
            incoming: &'static [u8],
        }
        impl Read for Fixture {
            fn read(&mut self, data: &mut [u8]) -> std::io::Result<usize> {
                self.incoming.read(data)
            }
        }
        impl Write for Fixture {
            fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
                self.sent.extend_from_slice(data);
                Ok(data.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let mut request = Fixture {
            sent: Vec::new(),
            incoming: b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n{}",
        };
        let ip = Ipv4Addr::new(192, 168, 1, 5);
        let sample = "A".repeat(40);
        let path = "/clip/v2/resource/light";
        assert!(exchange(&mut request, ip, Some("bad\r\nkey"), path, None).is_err());
        assert!(request.sent.is_empty());
        exchange(&mut request, ip, Some(&sample), path, None).unwrap();
        let text = String::from_utf8(request.sent).unwrap();
        assert!(text.starts_with("GET /clip/v2/resource/light HTTP/1.1\r\nHost: 192.168.1.5\r\n"));
        assert_eq!(text.matches(&sample).count(), 1);
        assert!(text.contains(&format!("\r\nhue-application-key: {sample}\r\n")));
    }

    #[test]
    fn requires_success_and_bounded_unambiguous_framing() {
        let parse = |input: &str| response(&mut input.as_bytes());
        let fixed = "HTTP/1.1 200 OK\r\nContent-Length: 4\r\n\r\ntest";
        let chunked =
            "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n2\r\nte\r\n2\r\nst\r\n0\r\n\r\n";
        for valid in [fixed, chunked] {
            assert_eq!(&**parse(valid).unwrap(), b"test");
            assert!(parse(&valid[..valid.len() - 1]).is_err());
        }
        for invalid in [
            "HTTP/1.1 302 Redirect\r\nLocation: https://example.org\r\nContent-Length: 0\r\n\r\n",
            "HTTP/1.1 200 OK\r\nContent-Length: 0\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n\r\n",
            "HTTP/1.1 200 OK\r\nContent-Length: 0\r\nContent-Length: 0\r\n\r\n",
            "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\nffffffffffff\r\n",
            "HTTP/1.1 200 OK\r\nContent-Length: 1048577\r\n\r\n",
        ] {
            assert!(parse(invalid).is_err());
        }
    }
}
