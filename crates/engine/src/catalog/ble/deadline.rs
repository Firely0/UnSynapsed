//! Keep the cost of one BLE operation bounded across its callbacks,
//! transactions and fragments. A nested call can only shorten its caller's
//! window. Other worker threads and WinRT clients have independent waits.
use anyhow::{Result, ensure};
use std::{
    cell::Cell,
    marker::PhantomData,
    rc::Rc,
    time::{Duration, Instant},
};

thread_local! {
    static END: Cell<Option<Instant>> = const { Cell::new(None) };
}

#[must_use]
pub(super) struct Window {
    previous: Option<Instant>,
    // Drop on the same worker, including on an early return.
    owner: PhantomData<Rc<()>>,
}

impl Drop for Window {
    fn drop(&mut self) {
        END.set(self.previous);
    }
}

pub(super) fn until(end: Instant) -> Window {
    let previous = END.get();
    END.set(Some(previous.map_or(end, |old| old.min(end))));
    Window {
        previous,
        owner: PhantomData,
    }
}

pub(super) fn operation() -> Window {
    until(Instant::now() + Duration::from_secs(15))
}

// One write and one reply can each wait up to three seconds. Additional
// parts share that same allowance, including a split SET or readback.
pub(super) fn exchange() -> Window {
    until(Instant::now() + Duration::from_secs(6))
}

pub(super) fn remaining(cap: Duration) -> Result<Duration> {
    let left = END.get().map_or(cap, |end| {
        cap.min(end.saturating_duration_since(Instant::now()))
    });
    ensure!(!left.is_zero(), "Bluetooth timeout");
    Ok(left)
}

pub(super) fn check() -> Result<()> {
    remaining(Duration::MAX).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::super::{Channel, Protocol, tests::Script};
    use super::*;

    #[test]
    fn a_nested_call_cannot_reset_its_parent_and_a_timeout_leaves_no_timer() -> Result<()> {
        let limit = Duration::from_secs(30);
        let end = Instant::now() + Duration::from_secs(10);
        {
            let _outer = until(end);
            let _inner = operation();
            assert_eq!(END.get(), Some(end));
            assert!(remaining(limit)? <= Duration::from_secs(10));
            std::thread::spawn(move || assert_eq!(remaining(limit).unwrap(), limit))
                .join()
                .unwrap();
            {
                let _expired = until(Instant::now());
                assert!(check().is_err());
                assert!(remaining(limit).is_err());
            }
            assert_eq!(END.get(), Some(end));
        }
        assert_eq!(remaining(limit)?, limit);
        Ok(())
    }

    #[test]
    fn expired_requests_never_dispatch_or_consume_a_later_answer() -> Result<()> {
        let io = Script::default();
        let device = Protocol { io: &io, pid: 0xe9 };
        io.reply(&[1]);
        {
            let _expired = until(Instant::now());
            assert!(device.get([3, 0x82, 0, 0], 1).is_err());
            assert!(device.set([3, 2, 0, 0], &[2], || Ok(())).is_err());
            assert!(io.sends.borrow().is_empty());
            io.stream().ready()?;
        }
        assert_eq!(device.get([3, 0x82, 0, 0], 1)?, [1]);
        Ok(())
    }
}
