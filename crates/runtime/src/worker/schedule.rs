//! A local wake can shorten the wait without bringing forward device work.
//! Always dispatch an already queued message before reacting to a timer.
use super::*;

pub(super) fn earliest<const N: usize>(base: Instant, deadlines: [Option<Instant>; N]) -> Instant {
    deadlines.into_iter().flatten().fold(base, Instant::min)
}

pub(super) struct Inbox<'a> {
    requests: &'a Receiver<Message>,
    queued: Option<Message>,
    #[cfg(windows)]
    pub(super) deferred: Option<DeferredHybrid>,
}

impl<'a> Inbox<'a> {
    pub(super) fn new(requests: &'a Receiver<Message>) -> Self {
        Self {
            requests,
            queued: None,
            #[cfg(windows)]
            deferred: None,
        }
    }

    // The queue has no non-consuming peek. Keep the oldest item for the
    // normal dispatcher when a request arrives between battery queries.
    pub(super) fn waiting(&mut self) -> bool {
        #[cfg(windows)]
        if self.deferred.is_some() {
            return true;
        }
        if self.queued.is_some() {
            return true;
        }
        match self.requests.try_recv() {
            Ok(message) => {
                self.queued = Some(message);
                true
            }
            Err(TryRecvError::Disconnected) => true,
            Err(TryRecvError::Empty) => false,
        }
    }

    // A deferred operation suppresses optional probes but only a message
    // taken from the channel interrupts the rest of a refresh.
    pub(super) fn has_queued(&self) -> bool {
        self.queued.is_some()
    }

    pub(super) fn receive(
        &mut self,
        wake_at: Instant,
        #[cfg(windows)] power: (bool, u64),
        #[cfg(windows)] matrix: impl FnOnce() -> bool,
    ) -> Result<Message, RecvTimeoutError> {
        if let Some(message) = self.queued.take() {
            return Ok(message);
        }
        let wait = wake_at.saturating_duration_since(Instant::now());
        #[cfg(windows)]
        if let Some(ticket) = &self.deferred {
            match ticket.ready(Instant::now(), power) {
                None => {
                    return self
                        .requests
                        .recv_timeout(wait.min(Duration::from_millis(30)));
                }
                Some(true) => {
                    // A queued shutdown, wake or replacement can still revoke it.
                    match self.requests.recv_timeout(Duration::ZERO) {
                        Err(RecvTimeoutError::Timeout) => {}
                        queued => return queued,
                    }
                }
                Some(false) => {}
            }
            return Ok(Message::AfterHybrid(self.deferred.take().unwrap()));
        } else if !wait.is_zero() && matrix() {
            return wait_for_matrix(self.requests, wake_at);
        }
        self.requests.recv_timeout(wait)
    }

    #[cfg(windows)]
    pub(super) fn cancel_on_stop(
        &mut self,
        received: &Result<Message, RecvTimeoutError>,
        power_blocked: bool,
        finish: &impl Fn(RequestId, Reply),
    ) {
        if (power_blocked
            || matches!(received, Err(RecvTimeoutError::Disconnected))
            || matches!(received, Ok(Message::Request(request)) if matches!(request.job, Job::Quit)))
            && let Some(ticket) = self.deferred.take()
        {
            ticket.cancel(finish);
        }
    }
}

// A short Windows channel timeout can sleep for another whole timer tick.
// Use the ordinary interruptible wait for the long part, then sleep in
// small slices until the direct matrix deadline. No spinning or changes to
// the system timer. Even on deadline a queued command still wins.
#[cfg(any(windows, test))]
pub(super) fn wait_for_matrix<T>(
    commands: &std::sync::mpsc::Receiver<T>,
    deadline: Instant,
) -> std::result::Result<T, RecvTimeoutError> {
    let wait = deadline.saturating_duration_since(Instant::now());
    let coarse = wait.saturating_sub(Duration::from_millis(16));
    let mut result = commands.recv_timeout(coarse);
    while matches!(result, Err(RecvTimeoutError::Timeout)) {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            break;
        }
        std::thread::sleep(left.min(Duration::from_millis(4)));
        result = commands.recv_timeout(Duration::ZERO);
    }
    result
}
