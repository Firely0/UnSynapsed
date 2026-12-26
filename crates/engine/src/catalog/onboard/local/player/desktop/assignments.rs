//! Run the already-reviewed programs outside the native input callback.
//! Only key edges and layer changes cross the channel.
use super::*;
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread::{self, JoinHandle},
};

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
pub struct Actions(Vec<Program>);
impl Actions {
    pub fn insert(&mut self, a: &Assignment, library: &[Sequence], pulse: bool) -> Result<usize> {
        let program = Program::compile(a, library)?;
        program.check_trigger(pulse)?;
        let index = self.0.len();
        self.0.push(program);
        Ok(index)
    }
    pub fn append(&mut self, mut other: Self) -> usize {
        let index = self.0.len();
        self.0.append(&mut other.0);
        index
    }
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}
enum Event {
    Edge(usize, bool),
    LayerChanged,
}

pub struct OutputBank {
    worker: Option<JoinHandle<Result<()>>>,
    done: Arc<AtomicBool>,
    channel: mpsc::SyncSender<Event>,
    stalled: bool,
}
fn can_output(stop: &AtomicBool, focused: impl FnOnce() -> bool) -> bool {
    !stop.load(Ordering::Acquire) && focused() && !stop.load(Ordering::Acquire)
}
impl OutputBank {
    pub fn start(
        table: Actions,
        target: foreground::Target,
        muted: Vec<u8>,
        layered: Vec<usize>,
    ) -> Result<Self> {
        let (channel, input) = mpsc::sync_channel(128);
        let done = Arc::new(AtomicBool::new(false));
        let stop = done.clone();
        let (ready, opened) = mpsc::sync_channel(1);
        let worker = thread::Builder::new().name("assigned-keys".into()).spawn(
            crate::catalog::units::scoped(move || {
                let first = table.0.first().context("Choose an assignment")?;
                let _ = &muted;
                let output = desktop_output(first)?;
                #[cfg(target_os = "linux")]
                let output = output.game(target.window, &muted)?;
                let active = || can_output(&stop, || target.focused());
                Player::new(guard::output(output, active), table.0.len()).run_checked(|player| {
                    if ready.send(()).is_err() {
                        return Ok(());
                    }
                    loop {
                        let delay = if !player.queue.is_empty()
                            || player.voices.iter().any(|v| v.running)
                        {
                            1
                        } else {
                            20
                        };
                        let recv = input.recv_timeout(Duration::from_millis(delay));
                        if !active() {
                            return Ok(());
                        }
                        match recv {
                            Ok(Event::LayerChanged) => {
                                player.cancel_switched(|i| layered.contains(&i))?;
                            }
                            Ok(Event::Edge(i, down)) => {
                                let program = table.0.get(i).context("Unknown assignment")?;
                                player.event(i, program, down)?;
                            }
                            Err(mpsc::RecvTimeoutError::Timeout) => (),
                            Err(mpsc::RecvTimeoutError::Disconnected) => return Ok(()),
                        }
                        let now = Instant::now();
                        for (i, program) in table.0.iter().enumerate() {
                            if player.voices[i].running || player.queue.front() == Some(&i) {
                                if !active() {
                                    return Ok(());
                                }
                                player.tick(i, program, now)?;
                            }
                        }
                    }
                })
            }),
        )?;
        if opened.recv().is_err() {
            worker
                .join()
                .map_err(|_| anyhow::anyhow!("Playback thread stopped"))??;
            bail!("Could not open key playback")
        }
        Ok(Self {
            worker: Some(worker),
            done,
            channel,
            stalled: false,
        })
    }
    pub fn send(&mut self, index: usize, down: bool) -> bool {
        self.enqueue(Event::Edge(index, down))
    }
    pub fn layer_changed(&mut self) {
        self.enqueue(Event::LayerChanged);
    }
    fn enqueue(&mut self, event: Event) -> bool {
        if self.done.load(Ordering::Acquire) {
            return false;
        }
        if let Err(error) = self.channel.try_send(event) {
            // Losing focus can close the worker before the input callback
            // detaches. Only a full channel means playback fell behind.
            self.stalled = matches!(error, mpsc::TrySendError::Full(_));
            self.cancel();
            return false;
        }
        true
    }
    pub fn healthy(&self) -> bool {
        !self.done.load(Ordering::Acquire) && self.worker.as_ref().is_some_and(|w| !w.is_finished())
    }
    /// Signal from the input callback without waiting for output or cleanup.
    /// The owner still joins the worker and checks releases in finish().
    pub fn cancel(&self) {
        self.done.store(true, Ordering::Release);
    }
    pub fn finish(&mut self) -> Result<()> {
        self.cancel();
        if let Some(t) = self.worker.take() {
            guard::finish(
                t.join()
                    .map_err(|_| anyhow::anyhow!("Assignment playback stopped"))?,
            )?;
        }
        ensure!(!self.stalled, "Key output fell behind. Playback stopped.");
        Ok(())
    }
}
impl Drop for OutputBank {
    fn drop(&mut self) {
        let _ = self.finish();
    }
}

#[test]
fn cancelled_assignment_releases_alt_and_rejects_scroll_even_if_focus_returns() -> Result<()> {
    use Key::{Keyboard, Mouse};
    struct Trace(Vec<(Key, bool)>);
    impl Sink for &mut Trace {
        fn send(&mut self, key: Key, down: bool) -> Result<()> {
            self.0.push((key, down));
            Ok(())
        }
    }
    let (channel, _input) = mpsc::sync_channel(1);
    let stop = Arc::new(AtomicBool::new(false));
    let mut bank = OutputBank {
        worker: None,
        done: stop.clone(),
        channel,
        stalled: false,
    };
    let mut trace = Trace(vec![]);
    let output = guard::output(&mut trace, || can_output(&stop, || true));
    let run = Player::new(output, 1).run_checked(|player| {
        player.event(0, &Program::Chord(vec![226, 91]), true)?;
        bank.cancel();
        assert!(!bank.send(0, true));
        player.change(0, Mouse(104), true)
    });
    assert!(run.is_err());
    guard::finish(run)?;
    bank.finish()?;
    assert_eq!(
        trace.0,
        [
            (Keyboard(226), true),
            (Keyboard(91), true),
            (Keyboard(91), false),
            (Keyboard(226), false),
        ]
    );
    Ok(())
}

#[test]
fn focus_disconnect_is_quiet_but_a_full_output_queue_is_reported() {
    for disconnect in [true, false] {
        let (channel, input) = mpsc::sync_channel(1);
        let mut bank = OutputBank {
            worker: None,
            done: Arc::new(AtomicBool::new(false)),
            channel,
            stalled: false,
        };
        assert!(bank.send(0, true));
        if disconnect {
            drop(input);
        }
        assert!(!bank.send(0, false));
        assert!(!bank.send(1, true));
        assert!(bank.done.load(Ordering::Acquire));
        for _ in 0..2 {
            assert_eq!(bank.finish().is_ok(), disconnect);
        }
    }
}
