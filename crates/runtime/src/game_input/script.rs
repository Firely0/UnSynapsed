//! Simulate the foreground input filter only on this test thread.
//! Press the first key of the reviewed pair and keep it held until
//! the real session hands off its filter. Never install an OS listener.
use super::*;
use std::cell::RefCell;

#[derive(Default)]
struct Playback {
    filter: Option<(String, State)>,
    events: Vec<(u8, bool)>,
    fail: bool,
    fail_finish: bool,
}

thread_local! {
    static PLAYBACK: RefCell<Option<Playback>> = const { RefCell::new(None) };
}

pub fn with_held_key(run: impl FnOnce() -> Result<()>) -> Result<Vec<(u8, bool)>> {
    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) {
            PLAYBACK.take();
        }
    }
    PLAYBACK.with_borrow_mut(|slot| {
        assert!(slot.is_none());
        *slot = Some(Playback::default());
    });
    let _reset = Reset;
    run()?;
    let playback = PLAYBACK.take().unwrap();
    assert!(playback.filter.is_none(), "foreground filter still active");
    Ok(playback.events)
}

pub fn fail_next_poll() {
    PLAYBACK.with_borrow_mut(|slot| slot.as_mut().unwrap().fail = true);
}

pub fn fail_next_finish() {
    PLAYBACK.with_borrow_mut(|slot| slot.as_mut().unwrap().fail_finish = true);
}

pub(super) fn poll(session: &mut Session) -> Option<Result<()>> {
    PLAYBACK.with_borrow_mut(|slot| {
        let playback = slot.as_mut()?;
        if !session.active() {
            assert!(playback.filter.is_none(), "previous game still owns a key");
            let mut filter = State::new(&session.config);
            let key = session.config.pairs[0][0];
            assert_eq!(filter.change(key, true), Change::Pass);
            playback.events.push((key, true));
            playback.filter = Some((session.profile.clone(), filter));
            session.active = Some((
                Target {
                    window: 1,
                    app: session.game.clone(),
                },
                None,
            ));
        }
        Some(if std::mem::take(&mut playback.fail) {
            Err(anyhow::anyhow!("Simulated playback interruption"))
        } else {
            Ok(())
        })
    })
}

pub(super) fn finish(profile: &str) -> Result<()> {
    PLAYBACK.with_borrow_mut(|slot| {
        let Some(playback) = slot else { return Ok(()) };
        let (owner, mut filter) = playback.filter.take().unwrap();
        assert_eq!(owner, profile);
        filter.finish_output(None, |key| {
            playback.events.push((key, false));
            Ok(())
        })?;
        anyhow::ensure!(
            !std::mem::take(&mut playback.fail_finish),
            "Simulated key release failure"
        );
        Ok(())
    })
}
