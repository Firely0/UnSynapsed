//! Foreground input on Wayland. Switch ownership is established by the
//! reviewed plan, never by a title or by whichever keyboard typed last.
use super::*;
use crate::catalog::onboard::local::physical::{Inputs, Route, SLEEP, Switch};
use blocking::{Held, Keys};
use std::sync::{
    Arc, Weak,
    atomic::{AtomicBool, Ordering},
};

/// The analog sensor is a different interface from evdev. Hold no
/// ownership of the filter here. A stopped filter also stops the sensor.
#[derive(Clone)]
pub(in crate::game_input) struct Filter(Weak<AtomicBool>);
impl Filter {
    pub(in crate::game_input) fn ready(&self) -> bool {
        self.0.upgrade().is_some_and(|f| f.load(Ordering::Acquire))
    }
}

#[derive(Default)]
pub(in crate::game_input) struct Mask {
    keys: Keys,
    held: Held,
    alt: u8,
}
impl Mask {
    pub(in crate::game_input) fn new(keys: Keys) -> Self {
        Self {
            keys,
            ..Self::default()
        }
    }
    pub(in crate::game_input) fn sources(keys: Keys) -> impl Iterator<Item = u8> {
        let alt = keys.tab || keys.close || keys.space;
        keys.sources()
            .chain([0xe2, 0xe6].into_iter().filter(move |_| alt))
            .chain(keys.sleep.then_some(SLEEP))
    }
    pub(in crate::game_input) fn blocked(&mut self, u: u8, down: bool) -> bool {
        let k = self.keys;
        if matches!(u, 0xe2 | 0xe6) {
            let bit = if u == 0xe2 { 1 } else { 2 };
            if down {
                self.alt |= bit
            } else {
                self.alt &= !bit
            }
            return false;
        }
        let (bit, stop) = match u {
            0xe3 => (1, k.meta),
            0xe7 => (2, k.meta),
            0x65 => (4, k.menu),
            0x2b => (8, k.tab && self.alt != 0),
            0x3d => (16, k.close && self.alt != 0),
            0x2c => (32, k.space && self.alt != 0),
            SLEEP => (64, k.sleep),
            _ => return false,
        };
        self.held.stop(bit, down, stop)
    }
}

fn owners(c: &Config) -> Result<BTreeMap<u8, u16>> {
    let mut result = BTreeMap::new();
    for &u in c.sources() {
        let pid = c
            .owners
            .get(&u)
            .copied()
            .or(c.keyboard)
            .context("Choose a local input profile")?;
        result.insert(u, pid);
    }
    for u in Mask::sources(c.block.keys()) {
        let pid = c
            .owners
            .get(&u)
            .copied()
            .or(c.keyboard)
            .context("Choose a local input profile")?;
        ensure!(
            result.insert(u, pid).is_none_or(|existing| existing == pid),
            "Two devices use the same source key"
        );
    }
    Ok(result)
}

pub(super) struct Mappings {
    target: Target,
    inputs: Inputs,
    filtering: Arc<AtomicBool>,
    state: State,
    mask: Mask,
}

fn dispatch(state: &mut State, mask: &mut Mask, event: Switch) -> Route {
    let action = match event {
        Switch::Key(u, down) if mask.blocked(u, down) => Change::Consume,
        Switch::Key(u, down) => state.change(u, down),
        Switch::Wheel {
            horizontal,
            delta,
            tick,
        } => state.scroll(horizontal, delta, tick),
        Switch::Duplicate(u) if state.routing.applies(u) => Change::Consume,
        Switch::Duplicate(_) => Change::Pass,
    };
    match action {
        Change::Pass => Route::Pass,
        Change::Consume => Route::Consume,
        Change::Swap { up, down } => Route::Swap { up, down },
    }
}
impl Mappings {
    pub(super) fn open(target: &Target, c: &Config) -> Result<Self> {
        ensure!(target.focused(), "Select the game window");
        let inputs = Inputs::prepare(&owners(c)?, &c.pairs)?;
        let state = State::open(c, target)?;
        Ok(Self {
            target: target.clone(),
            inputs,
            filtering: Arc::default(),
            state,
            mask: Mask::new(c.block.keys()),
        })
    }
    pub(super) fn filter(&self) -> Filter {
        Filter(Arc::downgrade(&self.filtering))
    }
    pub(super) fn native_macros(&self) -> bool {
        self.inputs.native_macros()
    }
    pub(super) fn run(mut self, rx: mpsc::Receiver<()>) -> Result<()> {
        let result = self.listen(rx);
        self.filtering.store(false, Ordering::Release);
        let releases = self.state.routing.finish();
        self.inputs.finish().and(releases).and(result)
    }
    fn listen(&mut self, rx: mpsc::Receiver<()>) -> Result<()> {
        let mut seen = Instant::now();
        while self.target.focused() && self.state.routing.healthy() {
            match rx.recv_timeout(Duration::from_millis(2)) {
                Ok(()) => seen = Instant::now(),
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
                Err(mpsc::RecvTimeoutError::Timeout) if seen.elapsed() > Duration::from_secs(4) => {
                    break;
                }
                _ => {}
            }
            if !self.target.focused() {
                break;
            }
            self.inputs.drain(|e| {
                if self.target.focused() {
                    dispatch(&mut self.state, &mut self.mask, e)
                } else {
                    Route::Pass
                }
            })?;
            if self.inputs.armed() && !self.filtering.load(Ordering::Relaxed) {
                self.filtering.store(true, Ordering::Release);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn analog_playback_requires_a_live_and_armed_switch_filter() {
        let owner = Arc::<AtomicBool>::default();
        let filter = Filter(Arc::downgrade(&owner));
        assert!(!filter.ready());
        owner.store(true, Ordering::Release);
        assert!(filter.ready());
        owner.store(false, Ordering::Release);
        assert!(!filter.ready());
        owner.store(true, Ordering::Release);
        drop(owner);
        assert!(!filter.ready());
    }

    #[test]
    fn combined_keyboards_keep_pairs_and_shortcut_modifiers_on_their_original_source() -> Result<()>
    {
        let board = Config {
            keyboard: Some(0x203),
            pairs: vec![[4, 7]],
            ..Config::default()
        };
        let pad = Config {
            keyboard: Some(0x22b),
            block: super::super::Block(8),
            pairs: vec![[20, 8]],
            ..Config::default()
        };
        let combined = board.with_keyboard(pad)?;
        let assigned = owners(&combined)?;
        for key in [4, 7] {
            assert_eq!(assigned[&key], 0x203);
        }
        for key in [20, 8, 0x2b, 0xe2, 0xe6] {
            assert_eq!(assigned[&key], 0x22b);
        }
        Ok(())
    }

    #[test]
    fn snap_tap_does_not_replay_the_other_device_or_an_unrelated_release() -> Result<()> {
        let mut c = Config {
            pairs: vec![[4, 7]],
            keyboard: Some(0x0228),
            ..Config::default()
        };
        c.owners.insert(4, 0x0228);
        assert_eq!(owners(&c)?, BTreeMap::from([(4, 0x0228), (7, 0x0228)]));
        let mut s = State::new(&c);
        let mut mask = Mask::default();
        let mut edge = |u, v| dispatch(&mut s, &mut mask, Switch::Key(u, v));
        assert_eq!(edge(4, true), Route::Pass);
        assert_eq!(edge(7, true), Route::Swap { up: 4, down: 7 });
        assert_eq!(edge(48, false), Route::Pass);
        assert_eq!(edge(7, false), Route::Swap { up: 7, down: 4 });
        assert_eq!(edge(4, false), Route::Pass);
        assert!(s.held().next().is_none());
        Ok(())
    }
    #[test]
    fn reviewed_mask_preserves_plain_tab_and_takes_the_entire_alt_chord() {
        let k = Keys {
            tab: true,
            sleep: true,
            ..Keys::default()
        };
        let mut mask = Mask::new(k);
        assert_eq!(
            Mask::sources(k).collect::<Vec<_>>(),
            [0x2b, 0xe2, 0xe6, SLEEP]
        );
        assert!(!mask.blocked(0x2b, true));
        assert!(!mask.blocked(0xe2, true));
        assert!(!mask.blocked(0x2b, false));
        assert!(mask.blocked(0x2b, true));
        assert!(!mask.blocked(0xe2, false));
        assert!(mask.blocked(0x2b, false));
        assert!(mask.blocked(SLEEP, true));
        assert!(mask.blocked(SLEEP, false));
        assert!(!mask.blocked(0xe3, true));
        assert!(!mask.blocked(0x2b, true));
    }
}
