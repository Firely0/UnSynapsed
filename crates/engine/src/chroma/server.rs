//! Chroma discovery on localhost:54235, followed by one local instance
//! port per application. All networking runs on a single opt-in thread.
use super::{
    Feed,
    api::{EXPIRY, Session},
    http::{self, Message},
    transport::Transport,
    websocket,
};
use serde_json::{Value, json};
use std::{
    cell::RefCell,
    io,
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    rc::Rc,
    sync::Arc,
    time::Instant,
};
use tokio::{
    net::{TcpListener, TcpStream},
    sync::{Notify, Semaphore, oneshot},
    task::{LocalSet, spawn_local},
};

pub const DISCOVERY: u16 = 54235;
pub const WS_PORT: u16 = 13337;
pub const WSS_PORT: u16 = 13339;

pub const SECURE_PORT: u16 = 54236;

#[derive(Default, Clone, Copy, Debug)]
pub struct Ports {
    pub websocket: bool,
    pub https: bool,
    pub tls_requested: bool,
    pub wss: bool,
    pub browser: bool,
}

pub(super) const ROOT: &str = "/razer/chromasdk";
pub(super) const MAX_APPS: usize = 8;
// Retain the shared limit until the socket itself closes. A client
// repeatedly deleting and registering cannot strand unbounded readers.
const MAX_CONNECTIONS: usize = 32;
#[cfg(test)]
mod secure;

struct Listener {
    ipv4: TcpListener,
    ipv6: Option<TcpListener>,
    port: u16,
}
impl Listener {
    fn bind(port: u16) -> io::Result<Self> {
        let bind = |ip: IpAddr, port| -> io::Result<_> {
            let listener = std::net::TcpListener::bind(SocketAddr::new(ip, port))?;
            listener.set_nonblocking(true)?;
            TcpListener::from_std(listener)
        };
        let ipv4 = bind(Ipv4Addr::LOCALHOST.into(), port)?;
        let port = ipv4.local_addr()?.port();
        // HTTPS uses localhost on both discovery and session ports.
        // An occupied v6 loopback is a conflict, not an IPv4-only system.
        let ipv6 = match bind(Ipv6Addr::LOCALHOST.into(), port) {
            Ok(v6) => Some(v6),
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::AddrInUse | io::ErrorKind::PermissionDenied
                ) =>
            {
                return Err(e);
            }
            Err(_) => None,
        };
        Ok(Self { ipv4, ipv6, port })
    }
    async fn accept(&self) -> io::Result<TcpStream> {
        let stream = if let Some(v6) = &self.ipv6 {
            tokio::select! {v=self.ipv4.accept()=>v, v=v6.accept()=>v}
        } else {
            self.ipv4.accept().await
        };
        stream.map(|(socket, _)| socket)
    }
}

fn connection(
    socket: TcpStream,
    transport: Transport,
    limit: &Arc<Semaphore>,
    total: &Arc<Semaphore>,
    origin: Option<Arc<str>>,
    callback: impl FnMut(Message) -> (Value, bool) + 'static,
) {
    if let Ok(permit) = limit.clone().try_acquire_owned()
        && let Ok(shared) = total.clone().try_acquire_owned()
    {
        spawn_local(async move {
            let _permits = (permit, shared);
            let Ok(local) = socket.local_addr() else {
                return;
            };
            if let Ok(stream) = transport.accept(socket).await {
                let origin = origin.as_deref().filter(|_| transport.secure());
                let _ = http::handle(stream, local.port(), origin, callback).await;
            }
        });
    }
}

async fn instance(
    socket: Listener,
    transport: Transport,
    session: Session,
    total: Arc<Semaphore>,
    origin: Option<Arc<str>>,
) {
    let session = Rc::new(RefCell::new(session));
    let limit = Arc::new(Semaphore::new(6));
    let stop = Rc::new(Notify::new());
    loop {
        let deadline = session.borrow().last + EXPIRY;
        tokio::select! {
            biased;
            _ = stop.notified()=>break,
            _ = tokio::time::sleep_until(deadline.into())=>{
                if session.borrow().expired(Instant::now()){break;}
            }
            stream = socket.accept()=>{
                let Ok(stream)=stream else {break};
                let state=session.clone();
                let stop=stop.clone();
                let registered=origin.clone();
                connection(stream,transport.clone(),&limit,&total,origin.clone(),move |msg|{
                    // Keep web sessions scoped to the registering origin. The
                    // local client kit's device inventory is never a web API.
                    if msg.origin != registered || (registered.is_some() && msg.method == "GET") {
                        return (json!({"result":87}),true);
                    }
                    let mut state=state.borrow_mut();
                    let result=state.command(&msg.method,&msg.path,&msg.body);
                    let end=state.expired(Instant::now());
                    if end{stop.notify_one();}
                    (result,end)
                });
            }
        }
    }
    // Old keep-alive connections cannot resurrect a deleted or expired client.
    session.borrow_mut().close();
}

fn initialize(
    feed: &Feed,
    request: Message,
    transport: &Transport,
    total: &Arc<Semaphore>,
) -> (Value, bool) {
    if request.path.trim_end_matches('/') != ROOT {
        return (json!({"result":87}), true);
    }
    if request.method == "GET" {
        // Some native SDK clients check all three protocol revisions before
        // registering. Identify the provider separately from the wire format.
        const VERSION: &str = "4.0.0";
        return (
            json!({
                "version": VERSION, "core": VERSION, "device": VERSION, "provider": "UnSynapsed"
            }),
            false,
        );
    }
    if request.method != "POST" {
        return (json!({"result":87}), true);
    }
    if feed.state().clients.len() >= MAX_APPS {
        return (json!({"result":8}), true);
    }
    let Some(session) = Session::open(feed, &request.body) else {
        return (json!({"result":87}), true);
    };
    // This local extension is deliberately unavailable to web and
    // WebSocket clients. Only a user gesture can grant a transfer.
    if request.origin.is_none()
        && request.body["unsynapsed_editor"].as_u64() == Some(1)
        && let Some(client) = feed.state().clients.get_mut(&session.id)
    {
        client.editor_source = true;
    }
    let Some(listener) = (0..4).find_map(|_| Listener::bind(0).ok()) else {
        return (json!({"result":1}), true);
    };
    let scheme = if transport.secure() {
        "https://localhost"
    } else {
        "http://127.0.0.1"
    };
    let uri = format!("{scheme}:{}/chromasdk", listener.port);
    let mut info = json!({"sessionid":listener.port,"uri":uri});
    // This flag permits submitting a color and duration. The desktop
    // still has to authorize the live registration for each run.
    if request.origin.is_none()
        && request.body["unsynapsed_reactive"].as_u64() == Some(1)
        && let Some(client) = feed.state().clients.get_mut(&session.id)
        && client.registered
            & (super::Kind::Keyboard.bit() | super::Kind::Mouse.bit() | super::Kind::Keypad.bit())
            != 0
    {
        client.reactive.eligible = true;
        info["unsynapsed_reactive"] = 1.into();
    }
    // Never offer haptics to browser or WebSocket clients. A native
    // game must opt in, and the desktop must separately grant access
    // to its exact live registration and a specific USB arrival.
    if request.origin.is_none()
        && request.body["unsynapsed_haptics"].as_u64() == Some(1)
        && let Some(client) = feed.state().clients.get_mut(&session.id)
        && client.game
    {
        client.haptic_source = true;
        info["unsynapsed_haptics"] = 1.into();
    }
    spawn_local(instance(
        listener,
        transport.clone(),
        session,
        total.clone(),
        request.origin,
    ));
    (info, false)
}

fn discovery(
    stream: TcpStream,
    feed: Feed,
    transport: &Transport,
    limit: &Arc<Semaphore>,
    total: &Arc<Semaphore>,
    origin: Option<Arc<str>>,
) {
    let capacity = total.clone();
    let protocol = transport.clone();
    connection(
        stream,
        transport.clone(),
        limit,
        total,
        origin,
        move |msg| initialize(&feed, msg, &protocol, &capacity),
    );
}

// Optional endpoints have separate connection budgets. A long-lived
// WebSocket must not tie up a REST registration slot or an instance socket.
struct Extras {
    ws: Option<Listener>,
    wss: Option<Listener>,
    https: Option<Listener>,
    transport: Transport,
    origin: Option<Arc<str>>,
    tls_requested: bool,
}
impl Extras {
    fn bind() -> Self {
        let tls = Transport::configured();
        let tls_requested = !matches!(&tls, Ok(t) if !t.secure());
        // Fail closed for secure clients. Bad certificate settings must
        // never result in a plaintext WebSocket on the requested WSS port.
        let ws = tls.as_ref().ok().and_then(|_| Listener::bind(WS_PORT).ok());
        let transport = tls.unwrap_or_default();
        let secure_listener = |port| {
            transport
                .secure()
                .then(|| Listener::bind(port).ok())
                .flatten()
        };
        let wss = secure_listener(WSS_PORT);
        let https = secure_listener(SECURE_PORT);
        let origin = if transport.secure() {
            std::env::var("UNSYNAPSED_CHROMA_WEB_ORIGIN")
                .ok()
                .as_deref()
                .and_then(websocket::website)
                .map(Arc::from)
        } else {
            None
        };
        Self {
            ws,
            wss,
            https,
            transport,
            origin,
            tls_requested,
        }
    }
    fn ports(&self) -> Ports {
        Ports {
            websocket: self.ws.is_some(),
            https: self.https.is_some(),
            wss: self.wss.is_some(),
            browser: (self.wss.is_some() || self.https.is_some()) && self.origin.is_some(),
            tls_requested: self.tls_requested,
        }
    }
}

async fn accept(listener: &Option<Listener>) -> io::Result<TcpStream> {
    match listener {
        Some(l) => l.accept().await,
        None => std::future::pending().await,
    }
}

// Both listeners share one bounded client pool. Only the encrypted one
// may accept a web origin, even if the same browser was approved for HTTPS.
fn open_socket(
    stream: TcpStream,
    feed: Feed,
    protocol: Transport,
    limit: &Arc<Semaphore>,
    origin: Option<Arc<str>>,
) {
    let Ok(permit) = limit.clone().try_acquire_owned() else {
        return;
    };
    let Ok(address) = stream.local_addr() else {
        return;
    };
    spawn_local(async move {
        let _permit = permit;
        let origin = origin.as_deref().filter(|_| protocol.secure());
        if let Ok(stream) = protocol.accept(stream).await {
            let _ = websocket::handle(stream, address.port(), feed, origin).await;
        }
    });
}

async fn listen(
    socket: Listener,
    mut extras: Extras,
    feed: Feed,
    mut stop: oneshot::Receiver<()>,
    ready: impl FnOnce(),
) -> io::Result<()> {
    let limit = Arc::new(Semaphore::new(8));
    let web_limit = Arc::new(Semaphore::new(MAX_APPS + 2));
    let total = Arc::new(Semaphore::new(MAX_CONNECTIONS));
    {
        let mut s = feed.state();
        s.generation = s.generation.wrapping_add(1);
        s.listening = true;
        s.ports = extras.ports();
    }
    // A consumer can request a session-scoped grant as soon as it learns
    // the ports. Publish the generation before waking that consumer.
    ready();
    loop {
        tokio::select! {
            _=&mut stop=>return Ok(()),
            stream=socket.accept()=>discovery(stream?,feed.clone(),&Transport::default(),&limit,&total,None),
            stream=accept(&extras.https)=>match stream{
                Ok(stream)=>discovery(stream,feed.clone(),&extras.transport,&limit,&total,extras.origin.clone()),
                Err(_)=>{extras.https=None;feed.state().ports=extras.ports();}
            },
            stream=accept(&extras.ws)=>match stream{
                Ok(stream)=>open_socket(stream,feed.clone(),Transport::default(),&web_limit,None),
                Err(_)=>{extras.ws=None;feed.state().ports=extras.ports();}
            },
            stream=accept(&extras.wss)=>match stream{
                Ok(stream)=>open_socket(stream,feed.clone(),extras.transport.clone(),&web_limit,extras.origin.clone()),
                Err(_)=>{extras.wss=None;feed.state().ports=extras.ports();}
            }
        }
    }
}

fn discovery_error(error: io::Error) -> io::Error {
    let message = match error.kind() {
        io::ErrorKind::AddrInUse => {
            "Port 54235 is in use. Close the other Chroma server, then turn game lighting off and on."
        }
        io::ErrorKind::PermissionDenied => {
            "Access to local port 54235 was denied. Close other Chroma servers and check for a reserved port before restarting game lighting. Ambient works independently."
        }
        _ => return error,
    };
    io::Error::new(error.kind(), message)
}

pub(super) fn serve(feed: Feed, stop: oneshot::Receiver<()>) -> io::Result<()> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    LocalSet::new().block_on(&runtime, async {
        let socket = Listener::bind(DISCOVERY).map_err(discovery_error)?;
        listen(socket, Extras::bind(), feed, stop, || {}).await
    })
}

#[test]
fn discovery_denial_explains_the_reserved_port_without_assuming_a_conflict() {
    for kind in [io::ErrorKind::PermissionDenied, io::ErrorKind::AddrInUse] {
        let error = discovery_error(kind.into());
        assert_eq!(error.kind(), kind);
        assert!(error.to_string().contains(&DISCOVERY.to_string()));
        assert_eq!(
            error.to_string().contains("Ambient"),
            kind == io::ErrorKind::PermissionDenied
        );
    }
    let original = io::Error::from_raw_os_error(1234);
    assert_eq!(discovery_error(original).raw_os_error(), Some(1234));
}

#[cfg(any(test, feature = "test-support"))]
pub(super) fn test_server(
    feed: Feed,
    ready: std::sync::mpsc::Sender<(u16, u16)>,
    stop: oneshot::Receiver<()>,
) {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    LocalSet::new().block_on(&runtime, async {
        let socket = Listener::bind(0).unwrap();
        let ws = Listener::bind(0).unwrap();
        let ports = (socket.port, ws.port);
        let extras = Extras {
            ws: Some(ws),
            wss: None,
            https: None,
            transport: Transport::default(),
            origin: None,
            tls_requested: false,
        };
        listen(socket, extras, feed, stop, || ready.send(ports).unwrap())
            .await
            .unwrap();
    });
}
