//! A short-lived grant for an explicit lighting session. Losing the desktop
//! ends the grant, even if the session later resumes. This opens no display,
//! checks no foreground titles and never unlocks or inhibits the desktop.
use anyhow::{Result, ensure};
use std::cell::Cell;

pub const UNAVAILABLE: &str =
    "Override needs an active, unlocked desktop with sleep notifications.";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum End {
    Inactive,
    Shutdown,
}

pub struct Session {
    ended: Cell<Option<End>>,
    #[cfg(any(windows, target_os = "macos"))]
    power: crate::power_events::Listener,
    #[cfg(any(windows, target_os = "macos"))]
    opened: crate::power_events::Pending,
    #[cfg(target_os = "linux")]
    login: std::sync::Arc<crate::screencast::X11Session>,
}

impl Session {
    /// Call off the UI thread, after the user authorizes an active session.
    pub fn open(wake: crate::wake::Wake) -> Result<Self> {
        ensure!(!crate::TEST_SUPPORT, UNAVAILABLE);
        #[cfg(any(windows, target_os = "macos"))]
        let power = crate::power_events::Listener::start(wake);
        #[cfg(not(any(windows, target_os = "macos")))]
        drop(wake);
        #[cfg(target_os = "linux")]
        let login = {
            let login = crate::screencast::X11Session::require_login()
                .map_err(|_| anyhow::anyhow!(UNAVAILABLE))?;
            // The monitor subscribes before reading the initial lock state.
            // Do not open a network connection while permission is pending.
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            while !login.ready().map_err(|_| anyhow::anyhow!(UNAVAILABLE))? {
                ensure!(std::time::Instant::now() < deadline, UNAVAILABLE);
                std::thread::park_timeout(std::time::Duration::from_millis(20));
            }
            login
        };
        let guard = Self {
            ended: Cell::default(),
            #[cfg(any(windows, target_os = "macos"))]
            opened: power.drain(),
            #[cfg(any(windows, target_os = "macos"))]
            power,
            #[cfg(target_os = "linux")]
            login,
        };
        ensure!(guard.ended().is_none(), UNAVAILABLE);
        Ok(guard)
    }

    #[cfg(windows)]
    fn active(&self) -> bool {
        crate::foreground::on_console() && crate::foreground::interactive()
    }
    #[cfg(target_os = "macos")]
    fn active(&self) -> bool {
        crate::catalog::scenes::ambient::active_session().is_ok()
    }
    #[cfg(target_os = "linux")]
    fn active(&self) -> bool {
        self.login.ready().unwrap_or(false)
    }
    #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
    fn active(&self) -> bool {
        false
    }

    pub fn ended(&self) -> Option<End> {
        if let Some(end) = self.ended.get() {
            return Some(end);
        }
        #[cfg(any(windows, target_os = "macos"))]
        let stop = power_end(self.opened, self.power.drain());
        #[cfg(not(any(windows, target_os = "macos")))]
        let stop = None;
        let end = stop.or_else(|| (!self.active()).then_some(End::Inactive));
        self.ended.set(end);
        end
    }
}

#[cfg(any(windows, target_os = "macos"))]
fn power_end(
    opened: crate::power_events::Pending,
    pending: crate::power_events::Pending,
) -> Option<End> {
    let generation = opened.generation;
    if opened.desktop_generation != pending.desktop_generation {
        return Some(End::Inactive);
    }
    // An earlier suspend or a missing listener revokes the lease. A shutdown
    // action needs the positive, current notification on this exact lease.
    if !pending.capabilities.sleep || pending.sleeping {
        return Some(End::Inactive);
    }
    if pending.shutting_down
        && pending.capabilities.shutdown
        && generation.checked_add(1) == Some(pending.generation)
    {
        return Some(End::Shutdown);
    }
    (pending.generation != generation || pending.shutting_down).then_some(End::Inactive)
}

#[test]
fn simulations_cannot_acquire_a_real_login() {
    assert!(Session::open(crate::wake::Wake::default()).is_err());
}

#[cfg(any(windows, target_os = "macos"))]
#[test]
fn only_an_uninterrupted_lease_can_report_shutdown() {
    use crate::power_events::Pending;
    use unsynapsed_base::power_events::Capabilities;

    let mut p = Pending {
        generation: 7,
        capabilities: Capabilities {
            sleep: true,
            shutdown: true,
        },
        ..Default::default()
    };
    let start = p;
    let check = |generation, live| {
        power_end(
            Pending {
                generation,
                ..start
            },
            live,
        )
    };
    assert_eq!(check(7, p), None);
    let relocked = Pending {
        desktop_generation: 1,
        ..p
    };
    assert_eq!(check(7, relocked), Some(End::Inactive));
    p.generation += 1;
    assert_eq!(check(7, p), Some(End::Inactive)); // missed resume
    p.shutting_down = true;
    assert_eq!(check(7, p), Some(End::Shutdown));
    assert_eq!(check(6, p), Some(End::Inactive)); // previous suspend
    assert_eq!(check(8, p), Some(End::Inactive)); // already in progress
    p.sleeping = true;
    assert_eq!(check(7, p), Some(End::Inactive));
    p.sleeping = false;
    p.capabilities.shutdown = false;
    assert_eq!(check(7, p), Some(End::Inactive));
    p.shutting_down = false;
    p.capabilities.sleep = false;
    assert_eq!(check(8, p), Some(End::Inactive));
}
