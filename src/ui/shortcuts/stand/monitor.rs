use super::*;
use crate::catalog::levels::{
    Flow,
    outputs::{
        List,
        routing::{self, Change, Command},
    },
};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
#[cfg(test)]
mod approvals;

type Reading = (PressTime, StandEvent, Option<Window>);
pub(super) struct Watch {
    _stop: Sender<()>,
    status: Receiver<Result<Option<Reading>, String>>,
    pub error: Option<String>,
    pub ready: bool,
}
impl Watch {
    pub fn start(ctx: Context) -> Self {
        let (quit, shutdown) = mpsc::channel();
        let (report, status) = mpsc::sync_channel(4);
        let handle = std::thread::Builder::new()
            .name("stand sensor".into())
            .spawn(crate::catalog::units::scoped(move || {
                let run = || -> anyhow::Result<()> {
                    let mut sensor = StandInput::open()?;
                    let _ = report.try_send(Ok(None));
                    ctx.request_repaint();
                    let mut last = None::<(PressTime, StandEvent)>;
                    while matches!(
                        shutdown.recv_timeout(Duration::from_millis(20)),
                        Err(mpsc::RecvTimeoutError::Timeout)
                    ) {
                        let Some(action) = sensor.poll()? else {
                            continue;
                        };
                        let now = PressTime::now();
                        if last.is_some_and(|(t, k)| {
                            k == action && t.age_at(now) < Duration::from_millis(300)
                        }) {
                            continue;
                        }
                        last = Some((now, action));
                        // Capture the original window on the edge. A delayed
                        // UI tick must never redirect input to a new app.
                        let reading = (now, action, crate::foreground::target());
                        if report.try_send(Ok(Some(reading))).is_ok() {
                            ctx.request_repaint()
                        }
                    }
                    Ok(())
                };
                if let Err(e) = run() {
                    let _ = report.try_send(Err(format!("{e:#}")));
                    ctx.request_repaint()
                }
            }));
        Self {
            _stop: quit,
            status,
            ready: false,
            error: handle.err().map(|e| e.to_string()),
        }
    }
    pub fn read(&mut self, blocked: bool) -> Option<Reading> {
        if self.error.is_some() {
            return None;
        }
        let mut latest = None;
        loop {
            match self.status.try_recv() {
                Ok(Ok(None)) => self.ready = true,
                Ok(Ok(Some((time, e, window))))
                    if !blocked && time.elapsed() <= Duration::from_millis(500) =>
                {
                    latest = Some((time, e, window))
                }
                Ok(Ok(_)) => {}
                Ok(Err(e)) => {
                    self.error = Some(e);
                    return None;
                }
                Err(TryRecvError::Empty) => return latest,
                Err(TryRecvError::Disconnected) => {
                    self.error = Some("Stand sensor disconnected.".into());
                    return None;
                }
            }
        }
    }
}

#[derive(Default)]
pub(super) struct Audio {
    pub lists: BTreeMap<Flow, Result<List, String>>,
    before: BTreeMap<Flow, Change>,
    reading: BTreeMap<Flow, Receiver<Result<routing::Reply, String>>>,
    pub error: Option<String>,
}
impl Audio {
    pub fn start(&mut self, ctx: &Context, flow: Flow, request: Command) {
        if self.reading.contains_key(&flow) {
            return;
        }
        self.error = None;
        let (send, recv) = mpsc::channel();
        let ctx = ctx.clone();
        match std::thread::Builder::new()
            .name("stand audio".into())
            .spawn(crate::catalog::units::scoped(move || {
                let reply = routing::route(flow, request).map_err(|e| format!("{e:#}"));
                let _ = send.send(reply);
                ctx.request_repaint();
            })) {
            Ok(_) => {
                self.reading.insert(flow, recv);
            }
            Err(e) => {
                self.lists.insert(flow, Err(e.to_string()));
                self.error = Some(e.to_string());
            }
        }
    }
    pub fn pending(&self, flow: Flow) -> bool {
        self.reading.contains_key(&flow)
    }
    pub fn route(&mut self, ctx: &Context, flow: Flow, side: StandEvent, action: &Action) {
        let previous = self.before.remove(&flow);
        match action {
            Action::Restore if side == StandEvent::Return => {
                if let Some(last) = previous {
                    self.start(ctx, flow, Command::Restore(last))
                }
            }
            Action::Endpoint(k, _) => self.start(ctx, flow, Command::Select(*k)),
            _ => {}
        }
    }
    pub fn poll(&mut self, ctx: &Context) {
        self.reading.retain(|&flow, pending| {
            let result = match pending.try_recv() {
                Ok(v) => v,
                Err(TryRecvError::Empty) => {
                    ctx.request_repaint_after(Duration::from_millis(60));
                    return true;
                }
                Err(TryRecvError::Disconnected) => Err("Audio selector stopped.".into()),
            };
            match result {
                Ok(r) => {
                    if let Some(change) = r.change {
                        self.before.insert(flow, change);
                    }
                    self.lists.insert(flow, Ok(r.list));
                }
                Err(e) => {
                    self.error = Some(e.clone());
                    self.lists.insert(flow, Err(e));
                }
            }
            false
        })
    }
}

#[cfg(test)]
#[test]
fn stand_drops_blocked_stale_or_disconnected_events() {
    let (_stop, _wait) = mpsc::channel();
    let (tx, status) = mpsc::channel();
    let mut state = State {
        watcher: Some(Watch {
            _stop,
            status,
            ready: true,
            error: None,
        }),
        ..Default::default()
    };
    let approval = state.approval();
    state.queue.push_back(Task {
        time: PressTime::now(),
        event: StandEvent::Lift,
        window: None,
        kind: Kind::Macro,
        action: Action::Pause,
    });
    tx.send(Ok(Some((PressTime::now(), StandEvent::Lift, None))))
        .unwrap();
    state.discard_pending();
    assert!(state.queue.is_empty() && approval.upgrade().is_none());
    let w = state.watcher.as_mut().unwrap();
    assert!(w.ready && w.read(false).is_none());
    tx.send(Ok(Some((PressTime::now(), StandEvent::Lift, None))))
        .unwrap();
    assert_eq!(w.read(true), None);
    let stale = Instant::now() - Duration::from_secs(1);
    tx.send(Ok(Some((stale.into(), StandEvent::Return, None))))
        .unwrap();
    assert_eq!(w.read(false), None);
    let last = (PressTime::now(), StandEvent::Return, None);
    tx.send(Ok(Some((last.0, StandEvent::Lift, None)))).unwrap();
    tx.send(Ok(Some(last.clone()))).unwrap();
    assert_eq!(w.read(false), Some(last));
    tx.send(Ok(Some((PressTime::now(), StandEvent::Lift, None))))
        .unwrap();
    drop(tx);
    assert_eq!(w.read(false), None);
    assert!(w.error.is_some());
}
