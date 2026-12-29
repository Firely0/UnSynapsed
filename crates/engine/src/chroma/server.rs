//! Chroma discovery on localhost:54235, followed by one local instance
//! port per application. All networking runs on a single opt-in thread.
use super::{
    Feed,
    api::{EXPIRY, Session},
    http::{self, Message},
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
const ROOT: &str = "/razer/chromasdk";
pub(super) const MAX_APPS: usize = 8;
// Retain the shared limit until the socket itself closes. A client
// repeatedly deleting and registering cannot strand unbounded readers.
const MAX_CONNECTIONS: usize = 32;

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
        let discovery = port == DISCOVERY;
        let ipv4 = bind(Ipv4Addr::LOCALHOST.into(), port)?;
        let port = ipv4.local_addr()?.port();
        // Older systems have IPv6 disabled. Instance URIs always use v4.
        let ipv6 = if discovery {
            match bind(Ipv6Addr::LOCALHOST.into(), port) {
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
            }
        } else {
            None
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
    limit: &Arc<Semaphore>,
    total: &Arc<Semaphore>,
    callback: impl FnMut(Message) -> (Value, bool) + 'static,
) {
    if let Ok(permit) = limit.clone().try_acquire_owned()
        && let Ok(shared) = total.clone().try_acquire_owned()
    {
        spawn_local(async move {
            let _permits = (permit, shared);
            let _ = http::handle(socket, callback).await;
        });
    }
}

async fn instance(socket: Listener, session: Session, total: Arc<Semaphore>) {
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
                connection(stream,&limit,&total,move |msg|{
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

fn initialize(feed: &Feed, request: Message, total: &Arc<Semaphore>) -> (Value, bool) {
    if request.path.trim_end_matches('/') != ROOT {
        return (json!({"result":87}), true);
    }
    if request.method == "GET" {
        return (json!({"version":"4.0.0","provider":"UnSynapsed"}), false);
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
    let Ok(listener) = Listener::bind(0) else {
        return (json!({"result":1}), true);
    };
    let uri = format!("http://127.0.0.1:{}/chromasdk", listener.port);
    let info = json!({"sessionid":listener.port,"uri":uri});
    spawn_local(instance(listener, session, total.clone()));
    (info, false)
}

async fn listen(socket: Listener, feed: Feed, mut stop: oneshot::Receiver<()>) -> io::Result<()> {
    let limit = Arc::new(Semaphore::new(8));
    let total = Arc::new(Semaphore::new(MAX_CONNECTIONS));
    feed.state().listening = true;
    loop {
        tokio::select! {
            biased;
            _=&mut stop=>return Ok(()),
            stream=socket.accept()=>{
                let f=feed.clone();
                let capacity=total.clone();
                connection(stream?,&limit,&total,move |msg| initialize(&f,msg,&capacity));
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
        listen(socket, feed, stop).await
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
    ready: std::sync::mpsc::Sender<u16>,
    stop: oneshot::Receiver<()>,
) {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    LocalSet::new().block_on(&runtime, async {
        let socket = Listener::bind(0).unwrap();
        ready.send(socket.port).unwrap();
        listen(socket, feed, stop).await.unwrap();
    });
}
