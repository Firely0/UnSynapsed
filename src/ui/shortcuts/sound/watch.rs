//! Pair consent belongs to the computer. The profile alone cannot authorize
//! a listener. Replacing a profile drops its receiver and queued presses.
use super::*;
use crate::catalog::levels::outputs::{Pair, ROUTE};
use std::sync::mpsc::{self, Receiver, Sender};

#[derive(Default)]
pub(in crate::ui::shortcuts) struct Watch(BTreeMap<Pair, Listener>);
impl Watch {
    pub(in crate::ui::shortcuts) fn discard_pending(&mut self) {
        for listener in self.0.values_mut() {
            listener.poll(true);
        }
    }
}

struct Listener {
    _stop: Sender<()>,
    events: Receiver<Result<PressTime, String>>,
    error: Option<String>,
}
const MAX_AGE: Duration = Duration::from_millis(250);

impl Listener {
    fn start(ctx: Context, pair: Pair) -> Self {
        let (stop, shutdown) = mpsc::channel();
        let (send, events) = mpsc::sync_channel(2);
        let handle = std::thread::Builder::new()
            .name("speaker-switch".into())
            .spawn(move || {
                let run = || -> anyhow::Result<()> {
                    let dev = crate::catalog::onboard::local::SpeakerInput::open(pair.pid)?;
                    let mut last = None::<PressTime>;
                    while matches!(
                        shutdown.recv_timeout(Duration::from_millis(18)),
                        Err(mpsc::RecvTimeoutError::Timeout)
                    ) {
                        if dev.switched()? {
                            let now = PressTime::now();
                            let repeated = last
                                .replace(now)
                                .is_some_and(|t| t.age_at(now) < Duration::from_millis(150));
                            if !repeated && send.try_send(Ok(now)).is_ok() {
                                ctx.request_repaint()
                            }
                        }
                    }
                    Ok(())
                };
                if let Err(e) = run() {
                    let _ = send.try_send(Err(format!("{e:#}")));
                    ctx.request_repaint();
                }
            });
        Self {
            _stop: stop,
            events,
            error: handle.err().map(|e| e.to_string()),
        }
    }
    fn poll(&mut self, blocked: bool) -> bool {
        if self.error.is_some() {
            return false;
        }
        let mut pressed = false;
        loop {
            match self.events.try_recv() {
                Ok(Ok(time)) => pressed |= !blocked && time.elapsed() <= MAX_AGE,
                Ok(Err(e)) => {
                    self.error = Some(e);
                    return false;
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.error = Some("Speaker listener stopped.".into());
                    return false;
                }
                Err(mpsc::TryRecvError::Empty) => return pressed,
            }
        }
    }
}

impl App {
    pub(in crate::ui) fn speaker_listener_error(&self, pair: Pair) -> Option<&str> {
        self.shortcuts.speaker_watch.0.get(&pair)?.error.as_deref()
    }
    pub(in crate::ui) fn retry_speaker(&mut self, pid: u16) {
        self.shortcuts.speaker_watch.0.retain(|p, _| p.pid != pid);
    }
    pub(in crate::ui::shortcuts) fn poll_speakers(&mut self, ctx: &Context, blocked: bool) {
        let live =
            self.authorized_speakers()
                .iter()
                .copied()
                .filter(|p| {
                    self.hardware.connected.contains(&p.pid)&&PRODUCTS.get(&p.pid)
        .and_then(|desc| self.library.products.get(&desc.model))
        .and_then(|set| set.preferences.get(&set.selected))
        .is_some_and(|prefs| matches!(prefs.get(ROUTE),Some(crate::product::Preference::SpeakerPair(pair))if *pair==*p))
                })
                .collect::<BTreeSet<_>>();
        let watch = &mut self.shortcuts.speaker_watch.0;
        watch.retain(|p, _| live.contains(p));
        let mut switch = None;
        for pair in live {
            let listener = watch
                .entry(pair)
                .or_insert_with(|| Listener::start(ctx.clone(), pair));
            if listener.poll(blocked || self.pending.is_some() || switch.is_some()) {
                switch = Some(pair);
            }
        }
        if let Some(pair) = switch {
            self.send(Job::Speakers(Some(Action::Speaker(pair))))
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn modal_and_delayed_presses_cannot_switch_audio_later() {
        let (_stop, _rx) = mpsc::channel();
        let (tx, events) = mpsc::channel();
        let pair = Pair {
            pid: 0x532,
            first: [1; 32],
            second: [2; 32],
        };
        let mut watch = Watch::default();
        watch.0.insert(
            pair,
            Listener {
                _stop,
                events,
                error: None,
            },
        );
        tx.send(Ok(PressTime::now())).unwrap();
        watch.discard_pending();
        let l = watch.0.get_mut(&pair).unwrap();
        assert!(!l.poll(false));
        tx.send(Ok(PressTime::now())).unwrap();
        assert!(!l.poll(true));
        assert!(!l.poll(false));
        tx.send(Ok(
            (std::time::Instant::now() - Duration::from_secs(1)).into()
        ))
        .unwrap();
        assert!(!l.poll(false));
        tx.send(Ok(PressTime::now())).unwrap();
        assert!(l.poll(false));
        tx.send(Ok(PressTime::now())).unwrap();
        drop(tx);
        assert!(!l.poll(false));
        assert!(l.error.is_some());
    }
}
