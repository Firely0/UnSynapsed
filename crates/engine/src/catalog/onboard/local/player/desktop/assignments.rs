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
    /// Check the expanded program, including calls in a saved macro.
    /// A foreground switch cannot introduce an output that can invoke
    /// its own shortcut or another shortcut in the same workspace.
    pub fn presses(&self, key: u8) -> bool {
        self.0.iter().any(|program| match program {
            Program::Chord(keys) => keys.contains(&key),
            Program::Direct(Key::Keyboard(k)) => *k == key,
            Program::Turbo(keys, _) => keys.contains(&Key::Keyboard(key)),
            Program::Macro(_, _, steps) => steps.iter().any(|step| match step {
                Step::Down(k) => *k == key,
                Step::Text(_) if cfg!(target_os = "linux") => key == PASTE.usage,
                _ => false,
            }),
            _ => false,
        })
    }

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
    pub fn is_macro(&self, i: usize) -> bool {
        matches!(self.0.get(i), Some(Program::Macro(..)))
    }
}
enum Event {
    Edge(usize, bool),
    LayerChanged(u16),
    MapChanged(Arc<[usize]>),
    Interrupt(Arc<[usize]>),
}

// Keep pending and running voices on the same worker as ordinary edges.
// A late physical release must not start the release part of a cancelled
// macro. A fresh press always starts cleanly.
#[derive(Default)]
struct Breaks(std::collections::BTreeSet<usize>);

impl Breaks {
    fn interrupt<S: Sink>(
        &mut self,
        player: &mut Player<S>,
        table: &Actions,
        indices: &[usize],
    ) -> Result<()> {
        for &index in indices {
            ensure!(
                table.is_macro(index) && index < player.voices.len(),
                "Unknown assignment"
            );
        }
        player.queue.retain(|i| !indices.contains(i));
        for &index in indices {
            player.release(index)?;
            self.0.insert(index);
        }
        Ok(())
    }

    fn accept(&mut self, index: usize, down: bool) -> bool {
        if down {
            self.0.remove(&index);
            true
        } else {
            !self.0.contains(&index)
        }
    }
}

#[cfg(target_os = "linux")]
pub(super) enum Mapped {
    X11(Box<x11::Desktop>),
    Wayland(Option<output::Output>),
}
#[cfg(target_os = "linux")]
impl Mapped {
    /// Both linked assignments and analog keyboard depth triggers run
    /// only for a previously approved program, behind the same input guard.
    pub(super) fn game(window: u64, muted: &[u8], programs: &[Program]) -> Result<Self> {
        let first = programs.first().context("Choose an assignment")?;
        if !foreground::LINUX_SESSION.wayland {
            return Ok(Self::X11(Box::new(
                desktop_output(first)?.game(window, muted)?,
            )));
        }
        Self::wayland(window, programs)
    }

    fn wayland(window: u64, programs: &[Program]) -> Result<Self> {
        ensure!(
            window != 0 && foreground::shortcut_window() == Some(window),
            "Select the game window"
        );
        Ok(Self::Wayland(Some(output::Output::open(
            programs.iter().any(Program::pointer),
            programs.iter().any(Program::absolute),
        )?)))
    }
}

#[cfg(target_os = "linux")]
#[test]
fn no_dynamic_output_without_a_focused_wayland_target() {
    assert!(Mapped::wayland(0, &[Program::Disabled]).is_err());
    assert!(Mapped::wayland(412, &[Program::Disabled]).is_err());
}

#[cfg(target_os = "linux")]
impl Sink for Mapped {
    fn send(&mut self, key: Key, down: bool) -> Result<()> {
        match self {
            Self::X11(x) => x.send(key, down),
            Self::Wayland(output) => output.send(key, down),
        }
    }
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
        Self::start_with_sources(
            table,
            target,
            muted,
            layered.into_iter().map(|i| (i, 0)).collect(),
        )
    }

    /// A shared player owns all output keys. Changing one keypad's layer
    /// cancels only that source's toggles and queued actions.
    pub fn start_with_sources(
        table: Actions,
        target: foreground::Target,
        muted: Vec<u8>,
        layered: BTreeMap<usize, u16>,
    ) -> Result<Self> {
        let (channel, input) = mpsc::sync_channel(128);
        let done = Arc::new(AtomicBool::new(false));
        let stop = done.clone();
        let (ready, opened) = mpsc::sync_channel(1);
        let worker = thread::Builder::new().name("assigned-keys".into()).spawn(
            crate::catalog::units::scoped(move || {
                #[cfg(not(target_os = "linux"))]
                let output = {
                    let _ = &muted;
                    desktop_output(table.0.first().context("Choose an assignment")?)?
                };
                #[cfg(target_os = "linux")]
                let output = Mapped::game(target.window, &muted, &table.0)?;
                let active = || can_output(&stop, || target.focused());
                let mut breaks = Breaks::default();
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
                            Ok(Event::LayerChanged(source)) => {
                                player.cancel_switched(|i| layered.get(&i) == Some(&source))?;
                            }
                            Ok(Event::MapChanged(programs)) => {
                                player.cancel_switched(|i| programs.contains(&i))?;
                            }
                            Ok(Event::Edge(i, down)) => {
                                let program = table.0.get(i).context("Unknown assignment")?;
                                if breaks.accept(i, down) {
                                    player.event(i, program, down)?;
                                }
                            }
                            Ok(Event::Interrupt(indices)) => {
                                breaks.interrupt(player, &table, &indices)?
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
    pub fn interrupt(&mut self, indices: Arc<[usize]>) -> bool {
        self.enqueue(Event::Interrupt(indices))
    }
    pub fn layer_changed(&mut self) {
        self.layer_changed_on(0);
    }
    pub fn layer_changed_on(&mut self, source: u16) {
        self.enqueue(Event::LayerChanged(source));
    }
    pub fn map_changed(&mut self, programs: Arc<[usize]>) {
        self.enqueue(Event::MapChanged(programs));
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
fn interrupt_clears_queued_and_held_macro_voices_without_touching_other_keys() -> Result<()> {
    use Key::Keyboard;
    struct Trace(Vec<(Key, bool)>);
    impl Sink for &mut Trace {
        fn send(&mut self, k: Key, down: bool) -> Result<()> {
            self.0.push((k, down));
            Ok(())
        }
    }
    let mut trace = Trace(vec![]);
    let table = Actions(vec![
        Program::Macro(ActionKind::MacroHeld, 1, vec![]),
        Program::Macro(ActionKind::MacroQueue, 1, vec![]),
        Program::Chord(vec![224]),
    ]);
    let mut interrupts = Breaks::default();
    let mut player = Player::new(&mut trace, 3);
    player.event(2, &table.0[2], true)?;
    player.event(1, &table.0[1], true)?;
    player.change(0, Keyboard(224), true)?;
    player.change(0, Keyboard(4), true)?;
    assert!(interrupts.interrupt(&mut player, &table, &[2]).is_err());
    interrupts.interrupt(&mut player, &table, &[0, 1])?;
    assert!(player.queue.is_empty());
    assert!(!interrupts.accept(0, false));
    assert!(interrupts.accept(0, true));
    assert!(interrupts.accept(0, false));
    assert_eq!(player.voices[2].held, [Keyboard(224)]);
    player.release_all()?;
    drop(player);
    assert_eq!(
        trace.0,
        [
            (Keyboard(224), true),
            (Keyboard(4), true),
            (Keyboard(4), false),
            (Keyboard(224), false)
        ]
    );
    Ok(())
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
