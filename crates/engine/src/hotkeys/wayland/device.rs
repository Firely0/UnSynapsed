//! A session-only alternative selected in App Shortcuts. No desktop
//! shortcut service, no hook and no exclusive grab. Only the chosen USB
//! function keys can trigger actions. They still reach the desktop.
use super::*;
use crate::catalog::onboard::{local::physical::function::Keys, output};

pub const FUNCTION_ONLY: &str = "USB shortcuts need an unused F13–F24 key without modifiers.";
pub(super) const ENDED: &str = "USB shortcut access ended. Review the device and retry.";
pub fn trigger(key: Chord) -> bool {
    key.mods == 0 && (104..=115).contains(&key.usage)
}

#[derive(Clone)]
pub(super) struct Output(Arc<Mutex<output::Output>>);
impl Output {
    pub(super) fn send(&self, send: impl FnOnce(&mut output::Output) -> Result<()>) -> Result<()> {
        let mut guard = self.0.lock().map_err(|_| anyhow::anyhow!(ENDED))?;
        send(&mut guard)
    }
}

fn bindings(keys: &Routes, map: &Keymap, state: &State) -> BTreeSet<Chord> {
    // A physical trigger does not require desktop reservation but it
    // still must not accidentally activate a known system action.
    let excluded: BTreeSet<_> = (58..=68)
        .chain(104..=115)
        .filter(|&u| u < 104 || !map.known(u) || map.trigger(Chord { usage: u, mods: 0 }).is_none())
        .collect();
    let bound = keys
        .keys()
        .filter(|&&key| trigger(key) && !excluded.contains(&key.usage))
        .copied()
        .collect();
    let _ = state.unavailable.set(excluded);
    bound
}

fn edge(state: &State, bound: &BTreeSet<Chord>, usage: u8, down: bool, events: &Events) {
    let key = Chord { usage, mods: 0 };
    let at = PressTime::now();
    if !state.closed.load(Ordering::SeqCst)
        && bound.contains(&key)
        && state.update(key, down, at.instant())
    {
        events.notify_at(key, at);
    }
}

pub(super) async fn listen(
    unit: Unit,
    keys: &Routes,
    events: &Events,
    state: &Arc<State>,
) -> Result<()> {
    ensure!(
        !crate::TEST_SUPPORT && crate::screencast::available(),
        "Could not verify an unlocked desktop session."
    );
    let map = Keymap::current().await;
    let bound = bindings(keys, &map, state);
    ensure!(!bound.is_empty(), FUNCTION_ONLY);
    let needs = Needs::routes(keys, &bound);
    let needs_input = needs.input != 0;
    let watch = bound.iter().any(|key| keys[key].windowed());
    if watch && crate::games::wayland::available() {
        crate::foreground::shortcut_window();
    }
    unlocked(async {
        // Failure to open uinput only disables actions that produce input.
        // A recording trigger, a launch or a profile link never needs it.
        let playback = if needs_input {
            prepare_output(needs, state)
                .await
                .map(Some)
                .map_err(|e| format!("{e:#}"))
        } else {
            Ok(None)
        };
        let mut source = Keys::open(unit, &bound.iter().map(|key| key.usage).collect())?;
        *state.status.lock().unwrap() = Some(Ok(Grant {
            bound: bound.clone(),
            playback,
        }));
        events.wake.now();
        let mut tick = tokio::time::interval(Duration::from_secs(2));
        let mut check = tokio::time::interval(Duration::from_millis(250));
        loop {
            tokio::select! {
                _=check.tick()=>ensure!(source.current(), ENDED),
                _=tick.tick(), if watch=>{
                    // Warm up the trusted focus feed. The output path must
                    // still match the window captured on this exact press.
                    crate::foreground::shortcut_window();
                }
                event=source.next()=>if let Some((usage,down))=event? {
                    edge(state,&bound,usage,down,events);
                }
            }
        }
    })
    .await
}

pub(super) async fn unlocked(session: impl Future<Output = Result<()>>) -> Result<()> {
    let lock = tokio::time::timeout(
        Duration::from_secs(2),
        crate::screencast::login_monitor(false, false),
    )
    .await??
    .context("Could not verify an unlocked desktop session.")?;
    tokio::pin!(lock);
    tokio::select! {
        biased;
        _=&mut lock=>bail!(ENDED),
        result=session=>result,
    }
}

pub(super) async fn prepare_output(needs: Needs, state: &Arc<State>) -> Result<Access> {
    ensure!(
        crate::games::wayland::available(),
        "Wayland needs a compatible focus provider. On GNOME or KDE, enable UnSynapsed Focus."
    );
    let Needs {
        input,
        absolute,
        text,
    } = needs;
    let pointer = input & routes::POINTER != 0;
    let seat = if absolute || text {
        native::Session::open(text).await
    } else {
        None
    };
    let display = seat
        .as_ref()
        .filter(|s| absolute && s.pointer())
        .cloned()
        .map(pointer::Position::Seat);
    let clipboard = seat
        .filter(|s| text && s.text())
        .map(clipboard::Offer::native);
    let output = output::Output::open(pointer, display.is_some())?;
    // The compositor needs time to discover the virtual devices. No key
    // from the setup period may start a shortcut after the wait.
    tokio::time::sleep(Duration::from_millis(120)).await;
    Ok(Access {
        state: Arc::downgrade(state),
        transport: Transport::Usb(Output(Arc::new(Mutex::new(output)))),
        activation: None,
        window: None,
        input,
        display,
        clipboard,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn f(usage: u8) -> Chord {
        Chord { usage, mods: 0 }
    }
    #[test]
    fn explicit_function_keys_only_and_never_the_typing_row() {
        for usage in 0..=255 {
            assert_eq!(trigger(f(usage)), (104..=115).contains(&usage));
            assert!(!trigger(Chord { usage, mods: 1 }));
        }
        let mut registry = Registry::default();
        let (events, rx) = registry.channel(&Wake::default());
        let bound = BTreeSet::from([f(104)]);
        let s = State::default();
        for (key, down) in [
            (4, true),
            (105, true),
            (104, false),
            (104, true),
            (104, true),
            (104, false),
            (104, true),
        ] {
            edge(&s, &bound, key, down, &events);
        }
        let sent: Vec<_> = rx.try_iter().collect();
        assert_eq!(sent.len(), 2);
        let press = sent[1];
        assert_eq!(press.key, f(104));
        assert!(s.pressed(press.key, Some((press.key, press.at.instant()))));
        s.closed.store(true, Ordering::SeqCst);
        edge(&s, &bound, 104, false, &events);
        edge(&s, &bound, 104, true, &events);
        assert!(!s.playable());
        assert!(rx.try_recv().is_err());
    }
    #[test]
    fn usb_never_guesses_keys_when_the_compositor_map_is_missing() {
        let s = State::default();
        let keys = Routes::from([(f(104), Kind::Macro), (f(63), Kind::Media)]);
        assert!(bindings(&keys, &Keymap::default(), &s).is_empty());
        assert!(s.unavailable.get().unwrap().contains(&104));
    }
}
