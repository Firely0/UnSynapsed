//! An impact session excludes seat previews, bass playback and named
//! game cues in every editor. The list holds only weak references. A
//! canceled or failed request cannot extend the lifetime of a grant.
use super::{Action, ImpactTarget, Playback, Request};
use anyhow::{Result, ensure};
use std::{
    sync::{Arc, Mutex, Weak},
    time::Instant,
};

pub(super) const BUSY: &str = "Stop other seat haptics first.";

#[derive(Clone, Copy)]
pub(super) enum Purpose {
    Audio,
    Preview,
    Game,
    Impact(ImpactTarget),
}

pub(super) struct Owner {
    pub(super) permit: Weak<()>,
    purpose: Purpose,
}

impl Owner {
    pub(super) fn valid(&self) -> bool {
        self.permit.strong_count() != 0
    }
    fn exclusive(&self) -> bool {
        matches!(self.purpose, Purpose::Impact(_))
    }
}

// The seat worker must independently verify the same unlocked desktop
// before dispatch. A game can continue sending events behind a lock screen,
// and a power transition may occur during the intensity reads.
const LOCKED: &str = "Could not verify an unlocked desktop session.";

pub(super) enum Desktop {
    #[cfg(not(any(test, feature = "test-support")))]
    Live(crate::desktop::Session),
    #[cfg(any(test, feature = "test-support"))]
    Simulated(Arc<std::sync::atomic::AtomicBool>),
}

impl Desktop {
    pub(super) fn open() -> Result<Self> {
        #[cfg(not(any(test, feature = "test-support")))]
        {
            crate::desktop::Session::open(crate::wake::Wake::default())
                .map(Self::Live)
                .map_err(|_| anyhow::anyhow!(LOCKED))
        }
        #[cfg(any(test, feature = "test-support"))]
        {
            Ok(Self::Simulated(Arc::new(true.into())))
        }
    }

    pub(super) fn check(&self) -> Result<()> {
        let active = match self {
            #[cfg(not(any(test, feature = "test-support")))]
            Self::Live(session) => session.ended().is_none(),
            #[cfg(any(test, feature = "test-support"))]
            Self::Simulated(active) => active.load(std::sync::atomic::Ordering::Acquire),
        };
        ensure!(active, LOCKED);
        Ok(())
    }
}

type Seats = Mutex<Vec<Weak<Owner>>>;

fn register(seats: &Seats, owner: &Arc<Owner>) -> Result<()> {
    let mut current = seats.lock().map_err(|_| anyhow::anyhow!(BUSY))?;
    let mut conflict = false;
    current.retain(|other| {
        let Some(other) = other.upgrade().filter(|old| old.valid()) else {
            return false;
        };
        conflict |= other.exclusive() || owner.exclusive();
        true
    });
    ensure!(!conflict, BUSY);
    current.push(Arc::downgrade(owner));
    Ok(())
}

fn claim(owner: &Arc<Owner>) -> Result<()> {
    #[cfg(any(test, feature = "test-support"))]
    {
        thread_local! { static LOCAL: Seats = const { Mutex::new(Vec::new()) }; }
        LOCAL.with(|seats| register(seats, owner))
    }
    #[cfg(not(any(test, feature = "test-support")))]
    {
        static SEATS: Seats = Mutex::new(Vec::new());
        register(&SEATS, owner)
    }
}

impl Playback {
    pub(super) fn authorize(
        &mut self,
        pid: u16,
        purpose: Purpose,
        action: impl FnOnce(Weak<()>) -> Result<Action>,
    ) -> Result<Request> {
        ensure!(!self.active(), BUSY);
        let permit = Arc::new(());
        let owner = Arc::new(Owner {
            permit: Arc::downgrade(&permit),
            purpose,
        });
        claim(&owner)?;
        let action = action(owner.permit.clone())?;
        let created = Instant::now();
        self.test = matches!(purpose, Purpose::Preview).then_some(created);
        self.owner = Arc::downgrade(&owner);
        self.permit = Some(permit);
        Ok(Request {
            pid,
            action,
            owner,
            created,
        })
    }

    fn current(&self) -> Option<Purpose> {
        let owner = self.owner.upgrade()?;
        owner.valid().then_some(owner.purpose)
    }

    pub fn active(&self) -> bool {
        self.test.is_none() && self.current().is_some()
    }

    pub fn game_active(&self) -> bool {
        matches!(self.current(), Some(Purpose::Game))
    }

    pub fn impact_active(&self) -> Option<ImpactTarget> {
        match self.current() {
            Some(Purpose::Impact(target)) => Some(target),
            _ => None,
        }
    }
}

#[test]
fn simultaneous_editors_cannot_both_acquire_an_impact_lease() {
    use crate::catalog::{
        freyja::{PID, Zone},
        units::Unit,
    };
    let target = ImpactTarget {
        unit: Unit::new(PID, b"seat", 1),
        zone: Zone::UpperBack,
        level: 1,
        region: 10,
    };
    for purpose in [
        Purpose::Impact(target),
        Purpose::Audio,
        Purpose::Preview,
        Purpose::Game,
    ] {
        let seats = Seats::default();
        let permit = Arc::new(());
        let first = Arc::new(Owner {
            permit: Arc::downgrade(&permit),
            purpose,
        });
        let second = Arc::new(Owner {
            permit: Arc::downgrade(&permit),
            purpose: Purpose::Impact(target),
        });
        let start = std::sync::Barrier::new(2);
        let enter = |owner| {
            start.wait();
            register(&seats, owner).is_ok()
        };
        std::thread::scope(|threads| {
            let first = threads.spawn(|| enter(&first));
            let second = enter(&second);
            assert_ne!(first.join().unwrap(), second);
        });
        assert_eq!(seats.lock().unwrap().len(), 1);
    }
}
