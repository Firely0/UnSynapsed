//! A live lighting job can outlast the permission that started it. Scope
//! the worker's revocation flag to that job, including nested verification
//! and cleanup. A new permission uses a fresh flag, never the old lease.
use std::{
    cell::{Cell, RefCell},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Instant,
};

thread_local! {
    static RECOVER_BY: Cell<Option<Instant>> = const { Cell::new(None) };
    static BLOCKED: RefCell<Option<Arc<AtomicBool>>> = const { RefCell::new(None) };
}

/// A device query can outlast the UI's recovery window. Gate even nested
/// writes and retries at the transport, including a confirmed native reset.
pub fn with_recovery_deadline<T>(deadline: Instant, action: impl FnOnce() -> T) -> T {
    struct Restore(Option<Instant>);
    impl Drop for Restore {
        fn drop(&mut self) {
            RECOVER_BY.set(self.0);
        }
    }
    let old = RECOVER_BY.get();
    let _restore = Restore(old);
    RECOVER_BY.set(Some(old.map_or(deadline, |d| d.min(deadline))));
    action()
}

fn within_deadline() -> anyhow::Result<()> {
    anyhow::ensure!(
        RECOVER_BY
            .get()
            .is_none_or(|deadline| Instant::now() < deadline),
        "Lighting recovery timed out"
    );
    Ok(())
}

/// Run synchronous lighting work only. Reads and replies already in flight
/// can finish. Check before starting another sample or sending a write.
pub fn with_management<T>(blocked: &Arc<AtomicBool>, action: impl FnOnce() -> T) -> T {
    struct Reset(Option<Arc<AtomicBool>>);
    impl Drop for Reset {
        fn drop(&mut self) {
            BLOCKED.set(self.0.take());
        }
    }
    let _restore = Reset(BLOCKED.replace(Some(blocked.clone())));
    action()
}

pub(in crate::catalog) fn frame_lease() -> Option<Arc<AtomicBool>> {
    BLOCKED.with_borrow(Clone::clone)
}

pub(in crate::catalog) fn recovery_deadline() -> Option<Instant> {
    RECOVER_BY.get()
}

pub(super) fn revoked() -> bool {
    BLOCKED.with_borrow(|flag| {
        flag.as_ref()
            .is_some_and(|flag| flag.load(Ordering::Acquire))
    })
}

pub const MANAGEMENT_DISABLED: &str =
    "This operation includes lighting. Enable Manage device lighting in Settings → Lighting first.";

pub fn require_management() -> anyhow::Result<()> {
    within_deadline()?;
    anyhow::ensure!(!revoked(), MANAGEMENT_DISABLED);
    anyhow::ensure!(
        super::device_management::current_allowed(BLOCKED.with_borrow(Option::is_some)),
        MANAGEMENT_DISABLED
    );
    Ok(())
}

// Explicit RGB transfers (including streaming rows) are always guarded.
pub(crate) fn require_device_management(pid: u16) -> anyhow::Result<()> {
    within_deadline()?;
    anyhow::ensure!(
        !revoked()
            && super::device_pid_allowed(pid)
            && super::device_management::target_pid().is_none_or(super::device_pid_allowed),
        MANAGEMENT_DISABLED
    );
    Ok(())
}

// Link is also used for DPI, buttons and polling; never gate their SETs
// unless the surrounding operation is a lighting transaction.
pub(crate) fn require_transport_management(pid: u16) -> anyhow::Result<()> {
    within_deadline()?;
    anyhow::ensure!(!revoked(), MANAGEMENT_DISABLED);
    if BLOCKED.with_borrow(Option::is_some) || super::device_management::target_pid().is_some() {
        require_device_management(pid)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        catalog::scenes::{ambient, tests::fixture},
        link::Transport,
        studio::{
            ambient::{Grid, Rate, TILES},
            quick::Area,
        },
    };
    use anyhow::Result;
    use std::{cell::Cell, rc::Rc};

    struct Handoff {
        io: Box<dyn Transport>,
        blocked: Arc<AtomicBool>,
        writes: Rc<Cell<usize>>,
        on_read: bool,
    }

    impl Transport for Handoff {
        fn send(&mut self, packet: &[u8; 90]) -> Result<()> {
            self.io.send(packet)?;
            let read = packet[7] >= 128;
            if !read {
                self.writes.set(self.writes.get() + 1);
            }
            if read == self.on_read {
                self.blocked.store(true, Ordering::Release);
            }
            Ok(())
        }
        fn recv(&mut self) -> Result<[u8; 90]> {
            self.io.recv()
        }
    }

    #[test]
    fn a_slow_read_cannot_authorize_a_late_lighting_write() {
        with_recovery_deadline(Instant::now(), || {
            with_recovery_deadline(Instant::now() + std::time::Duration::from_secs(5), || {
                assert!(require_device_management(0x0f1f).is_err());
                assert!(require_transport_management(0x0f1f).is_err());
                assert!(require_management().is_err());
            });
        });
        assert!(require_transport_management(0x0f1f).is_ok());
    }

    #[test]
    fn opt_out_during_a_transfer_stops_writes_sampling_and_restore() -> Result<()> {
        for on_read in [true, false] {
            let (_, panel, mut first) = fixture()?;
            let blocked = Arc::new(AtomicBool::new(false));
            let writes = Rc::new(Cell::new(0));
            first.link.io = Box::new(Handoff {
                io: first.link.io,
                blocked: blocked.clone(),
                writes: writes.clone(),
                on_read,
            });
            let area = Area([0, 0, 100, 100]);
            let mut next = ambient::spatial_sample(area, Rate::FIVE);
            let mut batch = ambient::Batch::synthetic(7, area, Grid([[19; 3]; TILES]));
            let mut capture = ambient::Ambient::default();
            with_management(&blocked, || -> Result<()> {
                let result = first.frame();
                assert!(revoked());
                if on_read {
                    assert!(result.is_err());
                }
                // An accepted write must still be read back. Do not send
                // the next control, a frame row or a restore to the new owner.
                assert_eq!(
                    panel.zones[&26].read(&mut first.link)?,
                    first.zones[&26].last
                );
                assert!(first.link.lighting_row(0x1f, 0, &[1, 2, 3]).is_err());
                first.restore()?;
                assert_eq!(writes.get(), usize::from(!on_read));
                assert_eq!(
                    capture
                        .refresh(&mut next, 7, &mut batch)
                        .unwrap_err()
                        .to_string(),
                    MANAGEMENT_DISABLED
                );
                Ok(())
            })?;
            assert!(capture.refresh(&mut next, 7, &mut batch)?);
            assert!(!revoked());
        }
        Ok(())
    }

    #[test]
    fn opt_out_during_a_busy_reply_prevents_another_send() {
        struct Busy {
            request: [u8; 90],
            blocked: Arc<AtomicBool>,
        }
        impl Transport for Busy {
            fn send(&mut self, packet: &[u8; 90]) -> Result<()> {
                assert!(!self.blocked.load(Ordering::Acquire), "unexpected retry");
                self.request = *packet;
                Ok(())
            }
            fn recv(&mut self) -> Result<[u8; 90]> {
                self.blocked.store(true, Ordering::Release);
                self.request[0] = 1;
                Ok(self.request)
            }
        }
        let blocked = Arc::new(AtomicBool::new(false));
        let mut link = crate::link::Link {
            pid: crate::catalog::system::static_frame::PID,
            io: Box::new(Busy {
                request: [0; 90],
                blocked: blocked.clone(),
            }),
        };
        let result = with_management(&blocked, || link.request(0xff, 3, 10, 2, &[5, 0]));
        assert_eq!(result.unwrap_err().to_string(), MANAGEMENT_DISABLED);
    }

    #[test]
    fn opt_out_scope_ends_on_error_and_unwind() {
        let stopped = Arc::new(AtomicBool::new(true));
        assert!(with_management(&stopped, require_management).is_err());
        assert!(!revoked());
        assert!(
            std::panic::catch_unwind(|| {
                with_management(&stopped, || panic!("interrupted lighting job"))
            })
            .is_err()
        );
        assert!(!revoked());
    }
}
