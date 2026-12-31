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
    // One shared display/lighting worker and an independently revocable
    // controller preview. Both consume their own frames.
    side: RwLock<[Option<Observer>; 2]>,
}

struct Observer {
    tap: Tap,
    stopped: Arc<AtomicBool>,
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
            for observer in side.iter().flatten() {
                observer.tap.data.force_push(Frame {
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
        if let Some(offer) = self.owner.upgrade()
            && let Ok(mut side) = offer.side.write()
        {
            for slot in side.iter_mut() {
                if slot
                    .as_ref()
                    .is_some_and(|other| Arc::ptr_eq(&self.tap.data, &other.tap.data))
                {
                    *slot = None;
                }
            }
            offer
                .receiving
                .store(side.iter().any(Option::is_some), Ordering::Release);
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
pub fn attach(key: Key, listener: &Shared) -> Result<Option<Subscription>> {
    let pool = OFFERS.lock().map_err(|_| anyhow::anyhow!(STOPPED))?;
    let Some(offer) = pool
        .iter()
        .filter_map(Weak::upgrade)
        .find(|o| o.endpoint == key && o.active())
    else {
        return Ok(None);
    };
    drop(pool);
    let tap = Tap::new(offer.rate);
    let mut side = offer.side.write().map_err(|_| anyhow::anyhow!(STOPPED))?;
    ensure!(offer.active() && !listener.stopped(), STOPPED);
    // A retired worker may still be unwinding a slow operating system
    // call. Replacing it must not give its Drop ownership of the new tap.
    let slot = side
        .iter_mut()
        .find(|slot| {
            slot.as_ref()
                .is_none_or(|o| o.stopped.load(Ordering::Acquire))
        })
        .context(STOPPED)?;
    *slot = Some(Observer {
        tap: tap.clone(),
        stopped: listener.stop.clone(),
    });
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
        let selected = attach(key, &Shared::new(Mix::default()))?.unwrap();
        let mut data = [[0.; 2]; 2];
        assert!(!selected.tap.latest(&mut data));
        tap.feed(4, 2, |i| if i % 2 == 0 { 0.5 } else { -0.5 });
        assert!(selected.tap.latest(&mut data));
        assert_eq!(data, [[0.5, -0.5]; 2]);
        let mut speaker = [[0.; 2]; 4];
        assert!(tap.latest(&mut speaker));
        assert_eq!(speaker[..2], [[0.25; 2]; 2]);
        assert_eq!(speaker[2..], data);
        drop(selected);
        tap.feed(4, 2, |_| 0.75);
        let fresh = attach(key, &Shared::new(Mix::default()))?.unwrap();
        assert!(!fresh.tap.latest(&mut data));
        bus.stop();
        assert!(!fresh.active());
        tap.feed(4, 2, |_| 1.0);
        assert!(!fresh.tap.latest(&mut data));
        assert!(attach(key, &Shared::new(Mix::default()))?.is_none());
        Ok(())
    }

    #[test]
    fn an_independent_preview_can_stop_and_restart_without_interrupting_lighting() -> Result<()> {
        let (bus, tap) = fixture();
        let name = "output-with-preview";
        let key = outputs::key(name);
        tap.offer(&Source::Monitor(name.into()), &bus);
        let lighting = attach(key, &Shared::new(Mix::default()))?.unwrap();
        let preview_bus = Shared::new(Mix::default());
        let preview = attach(key, &preview_bus)?.unwrap();
        assert!(attach(key, &Shared::new(Mix::default())).is_err());
        tap.feed(2, 2, |_| 0.2);
        let mut sample = [[0.; 2]; 1];
        assert!(lighting.tap.latest(&mut sample));
        assert!(preview.tap.latest(&mut sample));
        assert_eq!(sample, [[0.2; 2]]);
        preview_bus.stop();
        let new = attach(key, &Shared::new(Mix::default()))?.unwrap();
        tap.feed(2, 2, |_| 0.3);
        assert!(!preview.tap.latest(&mut sample));
        drop(preview);
        assert!(new.tap.latest(&mut sample));
        assert_eq!(sample, [[0.3; 2]]);
        tap.feed(2, 2, |_| 0.5);
        assert!(new.tap.latest(&mut sample));
        assert_eq!(sample, [[0.5; 2]]);
        drop(new);
        tap.feed(2, 2, |_| 0.4);
        assert!(lighting.tap.latest(&mut sample));
        assert_eq!(sample, [[0.4; 2]]);
        Ok(())
    }

    #[test]
    fn never_borrow_an_input_or_follow_a_replacement_tap() -> Result<()> {
        let (bus, tap) = fixture();
        let name = "ambiguous-input";
        let key = outputs::key(name);
        tap.offer(&Source::SelectedInput(name.into()), &bus);
        tap.offer(&Source::Monitor("BlackHole16ch_UID".into()), &bus);
        assert!(attach(key, &Shared::new(Mix::default()))?.is_none());
        assert!(
            attach(
                outputs::key("BlackHole16ch_UID"),
                &Shared::new(Mix::default())
            )?
            .is_none()
        );
        bus.opened.store(false, Ordering::Release);
        tap.offer(&Source::Monitor(name.into()), &bus);
        assert!(attach(key, &Shared::new(Mix::default()))?.is_none());
        bus.opened.store(true, Ordering::Release);
        let old = attach(key, &Shared::new(Mix::default()))?.unwrap();
        drop(tap);
        let (other, replacement) = fixture();
        replacement.offer(&Source::Monitor(name.into()), &other);
        assert!(!old.active());
        assert!(attach(key, &Shared::new(Mix::default()))?.unwrap().active());
        Ok(())
    }

    #[test]
    fn a_busy_observer_does_not_block_or_discard_the_speaker_frame() -> Result<()> {
        let (bus, tap) = fixture();
        let name = "busy-observer";
        tap.offer(&Source::Monitor(name.into()), &bus);
        let selected = attach(outputs::key(name), &Shared::new(Mix::default()))?.unwrap();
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
