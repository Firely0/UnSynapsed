//! Let an explicit visualizer share an already running, full playback
//! monitor. Never read from a speaker queue or subscribe to an input,
//! microphone or per-application capture. The callback neither waits for
//! the observer nor allocates its queue.
use super::*;
use std::sync::{OnceLock, RwLock, Weak};

struct Offer {
    endpoint: Key,
    bus: Shared,
    rate: u32,
    receiving: AtomicBool,
    side: RwLock<Option<Tap>>,
}

impl Offer {
    fn active(&self) -> bool {
        self.bus.opened.load(Ordering::Acquire) && !self.bus.stopped()
    }
}

static OFFERS: Mutex<Vec<Weak<Offer>>> = Mutex::new(Vec::new());

#[derive(Clone, Default)]
pub(super) struct Fork(Arc<OnceLock<Arc<Offer>>>);
impl Fork {
    pub(super) fn writer(&self) -> Option<impl Fn(Pair) + '_> {
        let offer = self.0.get()?;
        if !offer.receiving.load(Ordering::Acquire) || !offer.active() {
            return None;
        }
        let side = offer.side.try_read().ok()?;
        Some(move |front| {
            if let Some(tap) = &*side {
                tap.data.force_push(Frame {
                    front,
                    ..Default::default()
                });
            }
        })
    }
}

impl Tap {
    /// Called on the audio setup thread for one tap of a verified output.
    /// The mixer may have additional, unrelated inputs on the same bus.
    pub(in crate::catalog::levels::surround) fn offer(&self, source: &Source, bus: &Shared) {
        let Source::Monitor(id) = source else { return };
        if id.is_empty() || id.contains('\0') || id == "BlackHole16ch_UID" || bus.stopped() {
            return;
        }
        let Ok(mut pool) = OFFERS.lock() else { return };
        let offer = Arc::new(Offer {
            endpoint: outputs::key(id),
            bus: bus.clone(),
            rate: self.rate,
            receiving: AtomicBool::new(false),
            side: RwLock::default(),
        });
        if self.visualizer.0.set(offer.clone()).is_ok() {
            pool.retain(|item| item.strong_count() != 0);
            pool.push(Arc::downgrade(&offer));
        }
    }
}

pub struct Subscription {
    pub tap: Tap,
    owner: Weak<Offer>,
}
impl Subscription {
    pub fn active(&self) -> bool {
        self.owner.upgrade().is_some_and(|owner| owner.active())
    }
}

impl Drop for Subscription {
    fn drop(&mut self) {
        if let Some(offer) = self.owner.upgrade() {
            offer.receiving.store(false, Ordering::Release);
            if let Ok(mut side) = offer.side.write() {
                *side = None;
            }
        }
    }
}

pub fn available(key: Key) -> bool {
    OFFERS.lock().is_ok_and(|pool| {
        pool.iter()
            .filter_map(Weak::upgrade)
            .any(|o| o.endpoint == key && o.active())
    })
}

/// Use an existing source or open a dedicated monitor. A worker that
/// stops or loses its playback route cannot reassign this subscription.
pub fn attach(key: Key) -> Result<Option<Subscription>> {
    let pool = OFFERS.lock().map_err(|_| anyhow::anyhow!(STOPPED))?;
    let Some(offer) = pool
        .iter()
        .filter_map(Weak::upgrade)
        .find(|o| o.endpoint == key && o.active())
    else {
        return Ok(None);
    };
    let mut side = offer.side.write().map_err(|_| anyhow::anyhow!(STOPPED))?;
    ensure!(side.is_none() && offer.active(), STOPPED);
    let tap = Tap::new(offer.rate);
    *side = Some(tap.clone());
    offer.receiving.store(true, Ordering::Release);
    Ok(Some(Subscription {
        tap,
        owner: Arc::downgrade(&offer),
    }))
}

pub const STOPPED: &str = "The playback device stopped sending audio.";

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> (Shared, Tap) {
        let bus = Shared::new(Mix::default());
        bus.opened.store(true, Ordering::Release);
        (bus, Tap::new(48_000))
    }

    #[test]
    fn visualizer_frames_do_not_consume_playback_or_retain_unapproved_samples() -> Result<()> {
        let (bus, tap) = fixture();
        let name = "test-output-only";
        let key = outputs::key(name);
        tap.clone().offer(&Source::Monitor(name.into()), &bus);
        tap.feed(4, 2, |_| 0.25);
        let selected = attach(key)?.unwrap();
        let mut data = [[0.; 2]; 2];
        assert!(!selected.tap.latest(&mut data));
        tap.feed(4, 2, |i| if i % 2 == 0 { 0.5 } else { -0.5 });
        assert!(selected.tap.latest(&mut data));
        assert_eq!(data, [[0.5, -0.5]; 2]);
        let mut speaker = [[0.; 2]; 4];
        assert!(tap.latest(&mut speaker));
        assert_eq!(speaker[..2], [[0.25; 2]; 2]);
        assert_eq!(speaker[2..], data);
        assert!(attach(key).is_err());
        drop(selected);
        tap.feed(4, 2, |_| 0.75);
        let fresh = attach(key)?.unwrap();
        assert!(!fresh.tap.latest(&mut data));
        bus.stop();
        assert!(!fresh.active());
        tap.feed(4, 2, |_| 1.0);
        assert!(!fresh.tap.latest(&mut data));
        assert!(attach(key)?.is_none());
        Ok(())
    }

    #[test]
    fn never_borrow_an_input_or_follow_a_replacement_tap() -> Result<()> {
        let (bus, tap) = fixture();
        let name = "ambiguous-input";
        let key = outputs::key(name);
        tap.offer(&Source::SelectedInput(name.into()), &bus);
        tap.offer(&Source::Monitor("BlackHole16ch_UID".into()), &bus);
        assert!(attach(key)?.is_none());
        assert!(attach(outputs::key("BlackHole16ch_UID"))?.is_none());
        bus.opened.store(false, Ordering::Release);
        tap.offer(&Source::Monitor(name.into()), &bus);
        assert!(attach(key)?.is_none());
        bus.opened.store(true, Ordering::Release);
        let old = attach(key)?.unwrap();
        drop(tap);
        let (other, replacement) = fixture();
        replacement.offer(&Source::Monitor(name.into()), &other);
        assert!(!old.active());
        assert!(attach(key)?.unwrap().active());
        Ok(())
    }

    #[test]
    fn a_busy_observer_does_not_block_or_discard_the_speaker_frame() -> Result<()> {
        let (bus, tap) = fixture();
        let name = "busy-observer";
        tap.offer(&Source::Monitor(name.into()), &bus);
        let selected = attach(outputs::key(name))?.unwrap();
        let guard = tap.visualizer.0.get().unwrap().side.write().unwrap();
        tap.feed(2, 2, |_| 0.75);
        drop(guard);
        let mut pair = [[0.; 2]; 1];
        assert!(!selected.tap.latest(&mut pair));
        assert!(tap.latest(&mut pair));
        assert_eq!(pair, [[0.75; 2]]);
        Ok(())
    }
}
