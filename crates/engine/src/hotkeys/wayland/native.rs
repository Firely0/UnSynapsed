//! Additional capabilities for the explicitly selected USB route only.
//! The compositor must expose one seat. A virtual absolute mouse requires
//! a single output so a click cannot land on a different monitor. A text
//! action owns a fresh clipboard source and never requests anyone's data.
use super::clipboard::{DENIED, FORMATS, Text};
use crate::wayland::{self, Queue};
use anyhow::{Context as _, Result, ensure};
use std::{
    sync::{Arc, mpsc},
    time::{Duration, Instant},
};
use tokio::sync::{Semaphore, mpsc as channel};
use wayland_client::{
    Connection, Dispatch, QueueHandle, delegate_noop, event_created_child,
    protocol::{wl_callback, wl_registry, wl_seat::WlSeat},
};

const TIMEOUT: Duration = Duration::from_millis(750);

#[derive(Clone)]
pub(super) struct Session {
    tx: channel::Sender<Request>,
    absolute: bool,
    selection: bool,
}
struct Request {
    body: Text,
    started: Instant,
    done: mpsc::SyncSender<()>,
}

impl Session {
    pub(super) async fn open(text: bool) -> Option<Self> {
        if crate::TEST_SUPPORT || crate::foreground::LINUX_SESSION.inherited_socket {
            return None;
        }
        tokio::time::timeout(TIMEOUT, Self::setup(text))
            .await
            .ok()?
            .ok()
    }
    async fn setup(text: bool) -> Result<Self> {
        let path = wayland::display().context(DENIED)?;
        let (socket, _) = wayland::connect(&path).await?;
        let mut client = Queue::open(socket, Desktop::default())?;
        sync(&mut client).await?;
        let d = &client.state;
        let [(registry, name)] = d.seats.as_slice() else {
            anyhow::bail!(DENIED)
        };
        let absolute = d.outputs == 1;
        let q = client.handle();
        let owner = if text {
            let seat = registry.bind::<WlSeat, _, _>(*name, 1, &q, ());
            match (d.ext, d.wlr) {
                (Some(id), _) => Some(Owner::Ext(ext::Owner::new(registry, id, &seat, &q))),
                (_, Some(id)) => Some(Owner::Wlr(wlr::Owner::new(registry, id, &seat, &q))),
                _ => None,
            }
        } else {
            None
        };
        client.state.ready = true;
        sync(&mut client).await?;
        let (tx, rx) = channel::channel(1);
        let result = Self {
            tx,
            absolute,
            selection: owner.is_some(),
        };
        tokio::spawn(async move {
            let _ = run(&mut client, owner, rx).await;
        });
        Ok(result)
    }
    pub(super) fn text(&self) -> bool {
        self.selection && !self.tx.is_closed()
    }
    pub(super) fn pointer(&self) -> bool {
        self.absolute && !self.tx.is_closed()
    }
    // Only the playback worker waits here. Paste must not race the
    // compositor installing the new source and expose an older clipboard.
    pub(super) fn offer(&self, body: Text) -> Result<()> {
        let (tx, rx) = mpsc::sync_channel(1);
        ensure!(self.text() && body.active(), DENIED);
        self.tx
            .try_send(Request {
                body,
                started: Instant::now(),
                done: tx,
            })
            .map_err(|_| anyhow::anyhow!(DENIED))?;
        rx.recv_timeout(TIMEOUT).context(DENIED)
    }
}

async fn sync(client: &mut Queue<Desktop>) -> Result<()> {
    client.state.synced = false;
    client.bus.display().sync(&client.handle(), ());
    while !client.state.synced {
        client.dispatch().await?;
        ensure!(!client.state.changed, DENIED);
    }
    Ok(())
}
async fn run(
    client: &mut Queue<Desktop>,
    owner: Option<Owner>,
    mut rx: channel::Receiver<Request>,
) -> Result<()> {
    while !client.state.changed {
        tokio::select! {
            biased;
            result=client.dispatch()=>result?,
            request=rx.recv()=>{
                let Some(req)=request else {break};
                let Some(remaining)=TIMEOUT.checked_sub(req.started.elapsed()) else {continue};
                if !req.body.active(){continue;}
                let q=client.handle();
                match owner.as_ref().context(DENIED)? {
                    Owner::Ext(v)=>v.set(req.body.clone(),&q),
                    Owner::Wlr(v)=>v.set(req.body.clone(),&q),
                }
                tokio::time::timeout(remaining,sync(client)).await??;
                if req.body.active() {let _=req.done.send(());}
            }
        }
    }
    Ok(())
}
enum Owner {
    Ext(ext::Owner),
    Wlr(wlr::Owner),
}
#[derive(Default)]
struct Desktop {
    seats: Vec<(wl_registry::WlRegistry, u32)>,
    outputs: usize,
    ext: Option<u32>,
    wlr: Option<u32>,
    watched: Vec<u32>,
    ready: bool,
    changed: bool,
    synced: bool,
    transfers: Option<Arc<Semaphore>>,
}
delegate_noop!(Desktop: ignore WlSeat);
impl Dispatch<wl_callback::WlCallback, ()> for Desktop {
    fn event(
        s: &mut Self,
        _: &wl_callback::WlCallback,
        _: wl_callback::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        s.synced = true;
    }
}
impl Dispatch<wl_registry::WlRegistry, ()> for Desktop {
    fn event(
        s: &mut Self,
        r: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            wl_registry::Event::Global {
                name, interface, ..
            } => {
                match interface.as_str() {
                    "wl_seat" => s.seats.push((r.clone(), name)),
                    "wl_output" => s.outputs += 1,
                    "ext_data_control_manager_v1" => s.ext = Some(name),
                    "zwlr_data_control_manager_v1" => s.wlr = Some(name),
                    _ => return,
                }
                s.watched.push(name);
                s.changed |= s.ready;
            }
            wl_registry::Event::GlobalRemove { name } if s.watched.contains(&name) => {
                s.changed = true
            }
            _ => {}
        }
    }
}

// ext-data-control-v1 and the older wlr-data-control-v1 have matching
// selection requests. Bind only one, at v1. Do not handle primary selection.
macro_rules! selection {
    ($mgr:ident, $dev:ident, $src:ident, $offer:ident) => {
        use super::*;
        use manager::$mgr as Manager;
        use device::$dev as Device;
        use source::$src as Source;
        use offer::$offer as Offer;
        pub(super) struct Owner(Manager,Device);
        impl Owner {
            pub(super) fn new(r:&wl_registry::WlRegistry,id:u32,seat:&WlSeat,q:&QueueHandle<Desktop>)->Self{
                let m=r.bind::<Manager,_,_>(id,1,q,());
                let dev=m.get_data_device(seat,q,());
                Self(m,dev)
            }
            pub(super) fn set(&self,body:Text,q:&QueueHandle<Desktop>){
                let src=self.0.create_data_source(q,body);
                for mime in FORMATS{src.offer(mime.to_owned());}
                self.1.set_selection(Some(&src));
            }
        }
        delegate_noop!(Desktop: ignore Manager);
        delegate_noop!(Desktop: ignore Offer);
        impl Dispatch<Device,()> for Desktop {
            event_created_child!(Desktop,Device,[device::EVT_DATA_OFFER_OPCODE=>(Offer,())]);
            fn event(s:&mut Self,_:&Device,e:device::Event,_:&(),_:&Connection,_:&QueueHandle<Self>){
                match e {
                    device::Event::DataOffer{id}=>id.destroy(),
                    device::Event::Finished=>s.changed=true,
                    _=>{}
                }
            }
        }
        impl Dispatch<Source,Text> for Desktop {
            fn event(s:&mut Self,src:&Source,e:source::Event,body:&Text,_:&Connection,_:&QueueHandle<Self>){
                match e {
                    source::Event::Send{mime_type,fd} if body.accepts(&mime_type) && body.active()=>{
                        let capacity=s.transfers.get_or_insert_with(|| Arc::new(Semaphore::new(8)));
                        let Ok(permit)=capacity.clone().try_acquire_owned() else {return};
                        let body=body.clone();
                        tokio::spawn(async move {let _permit=permit;let _=body.send(fd).await;});
                    }
                    source::Event::Cancelled=>src.destroy(),
                    _=>{}
                }
            }
        }
    };
}
mod ext {
    use wayland_protocols::ext::data_control::v1::client::{
        ext_data_control_device_v1 as device, ext_data_control_manager_v1 as manager,
        ext_data_control_offer_v1 as offer, ext_data_control_source_v1 as source,
    };
    selection!(
        ExtDataControlManagerV1,
        ExtDataControlDeviceV1,
        ExtDataControlSourceV1,
        ExtDataControlOfferV1
    );
}
mod wlr {
    use wayland_protocols_wlr::data_control::v1::client::{
        zwlr_data_control_device_v1 as device, zwlr_data_control_manager_v1 as manager,
        zwlr_data_control_offer_v1 as offer, zwlr_data_control_source_v1 as source,
    };
    selection!(
        ZwlrDataControlManagerV1,
        ZwlrDataControlDeviceV1,
        ZwlrDataControlSourceV1,
        ZwlrDataControlOfferV1
    );
}
