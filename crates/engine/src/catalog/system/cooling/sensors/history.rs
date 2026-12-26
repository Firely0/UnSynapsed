//! A short in-memory series for display only. Polling is nonblocking and
//! coalesces requests from the menu bar and the visible Performance page.
use super::*;

const EVERY: Duration = Duration::from_secs(2);
const KEEP: Duration = Duration::from_secs(120);

#[derive(Default)]
pub struct TemperatureHistory {
    reader: Option<Reader>,
    pending: Option<mpsc::Receiver<Measurement>>,
    requested: Option<Instant>,
    samples: Vec<(Instant, Temperatures)>,
}

impl TemperatureHistory {
    /// Schedule another poll after the returned delay. A completed request
    /// also wakes the window. With no consumer there are no further reads.
    pub fn poll(&mut self, wake: &Wake) -> Duration {
        self.poll_at(wake, Instant::now())
    }
    fn poll_at(&mut self, wake: &Wake, now: Instant) -> Duration {
        self.samples.retain(|(t, _)| now.duration_since(*t) <= KEEP);
        if let Some(start) = self.requested {
            let age = now.duration_since(start);
            if let Some(rx) = &self.pending {
                let sample = match rx.try_recv() {
                    // Never queue work behind a hung provider or spawn a
                    // replacement while it still owns an outstanding request.
                    Err(mpsc::TryRecvError::Empty) => return EVERY,
                    // A delayed repaint is not a slow sensor. Check when
                    // the worker finished before trusting the measurement.
                    Ok((finished, sample)) if finished.duration_since(start) <= TIMEOUT => sample,
                    _ => Temperatures::default(),
                };
                self.pending = None;
                if age <= KEEP {
                    self.samples.push((start, sample));
                }
            }
            if age < EVERY {
                return EVERY - age;
            }
        }
        self.requested = Some(now);
        if let Some(reader) = &self.reader
            && let Ok(rx) = reader.request()
        {
            self.pending = Some(rx);
        } else if !crate::TEST_SUPPORT {
            // The previous display worker may have retired during inactivity.
            self.reader = Reader::start(Purpose::Display(wake.clone())).ok();
            self.pending = self.reader.as_ref().and_then(|r| r.request().ok());
        }
        EVERY
    }

    pub fn samples(&self) -> &[(Instant, Temperatures)] {
        &self.samples
    }

    pub fn waiting_for_first_sample(&self) -> bool {
        self.samples.is_empty()
            && self.pending.is_some()
            && self.requested.is_some_and(|t| t.elapsed() <= TIMEOUT)
    }

    pub fn latest(&self) -> Temperatures {
        self.latest_at(Instant::now())
    }
    fn latest_at(&self, now: Instant) -> Temperatures {
        self.samples
            .last()
            .filter(|(t, _)| now.duration_since(*t) < EVERY * 3)
            .map_or_else(Temperatures::default, |(_, v)| *v)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn demand_is_shared_and_late_results_do_not_become_current() {
        let (tx, requests) = mpsc::sync_channel(1);
        let mut h = TemperatureHistory {
            reader: Some(Reader { tx, last: None }),
            ..Default::default()
        };
        let wake = Wake::default();
        let start = Instant::now();
        let cpu = Temperatures {
            cpu: Some(613),
            gpu: None,
        };
        assert!(requests.try_recv().is_err());
        h.poll_at(&wake, start);
        let first = requests.try_recv().unwrap();
        h.poll_at(&wake, start);
        assert!(requests.try_recv().is_err());
        first.send((start, cpu)).unwrap();
        assert_eq!(h.poll_at(&wake, start), EVERY);
        assert_eq!(h.latest_at(start), cpu);
        assert_eq!(h.samples(), [(start, cpu)]);
        h.poll_at(&wake, start + EVERY);
        let late = requests.try_recv().unwrap();
        let later = start + EVERY * 4;
        h.poll_at(&wake, later);
        assert!(requests.try_recv().is_err());
        assert_eq!(h.latest_at(later), Temperatures::default());
        late.send((later, cpu)).unwrap();
        h.poll_at(&wake, later);
        assert_eq!(h.latest_at(later), Temperatures::default());
        assert_eq!(h.samples().len(), 2);
        let next = requests.try_recv().unwrap();
        next.send((later + Duration::from_millis(200), cpu))
            .unwrap();
        // Even a slow UI frame sees the timely reading.
        h.poll_at(&wake, later + EVERY);
        assert_eq!(h.latest_at(later + EVERY), cpu);
        h.poll_at(&wake, later + KEEP + EVERY);
        assert!(h.samples().is_empty());
    }

    #[test]
    fn a_preview_in_a_test_never_starts_an_os_reader() {
        let mut h = TemperatureHistory::default();
        h.poll(&Wake::default());
        assert!(h.reader.is_none());
        assert!(h.samples().is_empty());
    }
}
