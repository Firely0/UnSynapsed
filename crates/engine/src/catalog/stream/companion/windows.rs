//! Direct loopback transport for one reviewed operation. No redirects,
//! proxies, arbitrary ports or long-lived subscription.
use super::*;
use crate::catalog::units;
use serde_json::Value;
use std::{
    io::{self, Read, Write},
    net::{Ipv4Addr, SocketAddr, TcpStream},
    sync::atomic::Ordering,
};
use tokio_tungstenite::tungstenite::{
    Message, WebSocket, client::client_with_config, protocol::WebSocketConfig,
};

mod discovery;

const FRAME: usize = 256 * 1024;
const REQUEST: usize = 8 * 1024;
struct Connection<'a> {
    tcp: TcpStream,
    until: Instant,
    remaining: usize,
    canceled: &'a AtomicBool,
}
impl Connection<'_> {
    fn timeout(&self) -> io::Result<Duration> {
        if self.canceled.load(Ordering::Acquire) {
            return Err(io::ErrorKind::ConnectionAborted.into());
        }
        self.until
            .checked_duration_since(Instant::now())
            .filter(|d| !d.is_zero())
            .map(|d| d.min(Duration::from_secs(1)))
            .ok_or(io::ErrorKind::TimedOut.into())
    }
}
impl Read for Connection<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.tcp.set_read_timeout(Some(self.timeout()?))?;
        let capacity = buf.len().min(self.remaining);
        if capacity == 0 {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let n = self.tcp.read(&mut buf[..capacity])?;
        self.remaining -= n;
        Ok(n)
    }
}
impl Write for Connection<'_> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.tcp.set_write_timeout(Some(self.timeout()?))?;
        self.tcp.write(buf)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.tcp.flush()
    }
}

fn limits() -> WebSocketConfig {
    WebSocketConfig::default()
        .read_buffer_size(8192)
        .write_buffer_size(0)
        .max_write_buffer_size(REQUEST * 2)
        .max_message_size(Some(FRAME))
        .max_frame_size(Some(FRAME))
}
fn session<T: Read + Write>(socket: T, service: Endpoint) -> Result<WebSocket<T>> {
    let config = limits();
    let url = format!("ws://127.0.0.1:{}/synapse", service.port);
    client_with_config(url, socket, Some(config))
        .map(|(ws, _)| ws)
        .map_err(|_| Problem::Service)
}

fn exchange<T: Read + Write>(ws: &mut WebSocket<T>, request: Value) -> Result<Value> {
    let body = request.to_string();
    if body.len() > REQUEST {
        return Err(Problem::Unreadable);
    }
    ws.send(Message::Text(body.into()))
        .map_err(|_| Problem::Service)?;
    for _ in 0..4 {
        match ws.read().map_err(|_| Problem::Service)? {
            Message::Text(text) if text.len() <= FRAME => {
                return serde_json::from_str(&text).map_err(|_| Problem::Unreadable);
            }
            Message::Ping(_) | Message::Pong(_) => {}
            _ => return Err(Problem::Unreadable),
        }
    }
    Err(Problem::Service)
}

pub(super) struct Client<'a> {
    endpoint: Endpoint,
    unit: Unit,
    canceled: &'a AtomicBool,
    ws: Option<WebSocket<Connection<'a>>>,
}

fn selected(unit: Unit, canceled: &AtomicBool) -> Result<()> {
    if crate::TEST_SUPPORT
        || canceled.load(Ordering::Acquire)
        || !units::sole_usb(unit).unwrap_or(false)
    {
        return Err(Problem::Controller);
    }
    Ok(())
}

impl<'a> Client<'a> {
    pub(super) fn connect(unit: Unit, canceled: &'a AtomicBool) -> Result<Self> {
        selected(unit, canceled)?;
        let endpoint = discovery::discover()?;
        let mut client = Self {
            endpoint,
            unit,
            canceled,
            ws: None,
        };
        client.open()?;
        Ok(client)
    }

    fn open(&mut self) -> Result<()> {
        let address = SocketAddr::from((Ipv4Addr::LOCALHOST, self.endpoint.port));
        let tcp = TcpStream::connect_timeout(&address, Duration::from_millis(600))
            .map_err(|_| Problem::Service)?;
        let local = tcp.local_addr().map_err(|_| Problem::Service)?;
        if !local.ip().is_loopback() || tcp.peer_addr().ok() != Some(address) {
            return Err(Problem::Service);
        }
        // The listening socket could have changed since discovery. Verify
        // the actual connection owner before sending even the handshake.
        discovery::verify(self.endpoint, local.port())?;
        let socket = Connection {
            tcp,
            canceled: self.canceled,
            until: Instant::now() + Duration::from_secs(4),
            remaining: FRAME * 3,
        };
        self.ws = Some(session(socket, self.endpoint)?);
        Ok(())
    }
}

impl protocol::Link for Client<'_> {
    fn endpoint(&self) -> Endpoint {
        self.endpoint
    }
    fn check(&self) -> Result<()> {
        let conn = self.ws.as_ref().ok_or(Problem::Service)?.get_ref();
        let local = conn.tcp.local_addr().map_err(|_| Problem::Service)?;
        selected(self.unit, self.canceled)?;
        discovery::verify(self.endpoint, local.port())
    }
    fn exchange(&mut self, request: Value) -> Result<Value> {
        exchange(self.ws.as_mut().ok_or(Problem::Service)?, request)
    }
    fn reconnect(&mut self) -> Result<()> {
        self.ws = None;
        selected(self.unit, self.canceled)?;
        if discovery::discover()? != self.endpoint {
            return Err(Problem::Changed);
        }
        self.open()
    }
}

#[cfg(test)]
#[test]
fn only_bounded_json_text_replies_from_the_companion_are_accepted() {
    use tokio_tungstenite::tungstenite::protocol::Role;
    struct Mock<'a>(&'a [u8]);
    impl Read for Mock<'_> {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            self.0.read(buf)
        }
    }
    impl Write for Mock<'_> {
        fn write(&mut self, data: &[u8]) -> io::Result<usize> {
            Ok(data.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let read = |bytes: &[u8]| {
        let mut ws = WebSocket::from_raw_socket(Mock(bytes), Role::Client, Some(limits()));
        exchange(&mut ws, serde_json::json!({}))
    };
    assert_eq!(read(b"\x81\x02{}"), Ok(serde_json::json!({})));
    assert!(read(b"\x82\x02{}").is_err());
    assert!(read(b"\x81\x02{!").is_err());
    assert!(read(b"\x81\x7f\x00\x00\x00\x00\x00\x04\x00\x01").is_err());
    assert!(read(b"\x89\x00\x89\x00\x89\x00\x89\x00\x81\x02{}").is_err());
}
