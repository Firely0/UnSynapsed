//! A short in-memory series for display only. Polling is nonblocking and
//! coalesces requests from the menu bar and the visible Performance page.
use super::*;

const EVERY: Duration = Duration::from_secs(2);
const KEEP: Duration = Duration::from_secs(120);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Provider {
    LibreHardwareMonitor,
    WindowsAdapter,
    Coretemp,
    K10temp,
    Nvidia,
    Nouveau,
    Amdgpu,
    AppleSmc,
}

/// Temperatures and percentages use tenths. The two power fields are
/// deliberately separate: WDDM reports relative power, never watts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Figures {
    pub temperature: u16,
    pub load: Option<u16>,
    pub highest_core_mhz: Option<u32>,
    pub memory_mhz: Option<u32>,
    pub graphics_mhz: Option<u32>,
    pub milliwatts: Option<u32>,
    pub power_percent: Option<u16>,
}

impl Figures {
    fn include(mut self, v: Self) -> Self {
        self.temperature = self.temperature.max(v.temperature);
        self.load = self.load.max(v.load);
        self.highest_core_mhz = self.highest_core_mhz.max(v.highest_core_mhz);
        self.memory_mhz = self.memory_mhz.max(v.memory_mhz);
        self.graphics_mhz = self.graphics_mhz.max(v.graphics_mhz);
        self.milliwatts = self.milliwatts.max(v.milliwatts);
        self.power_percent = self.power_percent.max(v.power_percent);
        self
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Summary {
    pub provider: Provider,
    pub age: Duration,
    pub current: Option<Figures>,
    pub peak: Figures,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Probe {
    pub provider: Provider,
    // Local provider instance, retained for at most two minutes. A
    // replacement must never inherit an earlier sensor's peaks or plot.
    pub key: u64,
    pub figures: Figures,
}

#[derive(Default, Debug, Clone, Copy)]
pub(super) struct Sample {
    pub cpu: Option<Probe>,
    pub gpu: Option<Probe>,
}

fn display() -> Sample {
    if crate::TEST_SUPPORT {
        return Sample::default();
    }
    #[cfg(windows)]
    return windows::display();
    #[cfg(target_os = "linux")]
    return linux::display(std::path::Path::new("/sys/class/hwmon"));
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    {
        let t = macos::sample(Sensor::Both, true);
        let probe = |temperature| Probe {
            provider: Provider::AppleSmc,
            key: 0,
            figures: Figures {
                temperature,
                ..Default::default()
            },
        };
        Sample {
            cpu: t.cpu.map(probe),
            gpu: t.gpu.map(probe),
        }
    }
    #[cfg(not(any(
        windows,
        target_os = "linux",
        all(target_os = "macos", target_arch = "aarch64")
    )))]
    Sample::default()
}

#[derive(Default)]
pub struct TemperatureHistory {
    reader: Option<Worker<Sample>>,
    pending: Option<mpsc::Receiver<(Instant, Sample)>>,
    requested: Option<Instant>,
    samples: Vec<(Instant, Temperatures)>,
    sources: [Vec<(Instant, Probe)>; 2],
}

impl TemperatureHistory {
    /// Schedule another poll after the returned delay. A completed request
    /// also wakes the window. With no consumer there are no further reads.
    pub fn poll(&mut self, wake: &Wake) -> Duration {
        self.poll_at(wake, Instant::now())
    }
    fn poll_at(&mut self, wake: &Wake, now: Instant) -> Duration {
        self.samples.retain(|(t, _)| now.duration_since(*t) <= KEEP);
        for series in &mut self.sources {
            series.retain(|(t, _)| now.duration_since(*t) <= KEEP);
        }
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
                    _ => Sample::default(),
                };
                self.pending = None;
                if age <= KEEP {
                    self.push(start, sample);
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
            self.reader = Worker::start(Some(wake.clone()), display).ok();
            self.pending = self.reader.as_ref().and_then(|r| r.request().ok());
        }
        EVERY
    }

    fn push(&mut self, start: Instant, sample: Sample) {
        for (i, reading) in [sample.cpu, sample.gpu].into_iter().enumerate() {
            let Some(reading) = reading else { continue };
            let series = &mut self.sources[i];
            if series.last().is_some_and(|(_, prev)| {
                (prev.provider, prev.key) != (reading.provider, reading.key)
            }) {
                series.clear();
                for (_, t) in &mut self.samples {
                    if i == 0 { t.cpu = None } else { t.gpu = None }
                }
            }
            series.push((start, reading));
        }
        self.samples.push((
            start,
            Temperatures {
                cpu: sample.cpu.map(|v| v.figures.temperature),
                gpu: sample.gpu.map(|v| v.figures.temperature),
            },
        ));
    }

    /// Missing or expired current readings leave recent peaks and the
    /// age of the last valid reading visible. Neither can drive a fan.
    pub fn summary(&self, sensor: Sensor) -> Option<Summary> {
        self.summary_at(sensor, Instant::now())
    }
    fn summary_at(&self, sensor: Sensor, now: Instant) -> Option<Summary> {
        let series = match sensor {
            Sensor::Cpu => &self.sources[0],
            Sensor::Gpu => &self.sources[1],
            Sensor::Both => return None,
        };
        let (t, last) = *series.last()?;
        let age = now.saturating_duration_since(t);
        let peak = series
            .iter()
            .filter(|(time, _)| now.saturating_duration_since(*time) <= KEEP)
            .map(|(_, p)| p.figures)
            .reduce(Figures::include)?;
        let fresh = age < EVERY * 3 && self.samples.last().is_some_and(|(start, _)| *start == t);
        Some(Summary {
            provider: last.provider,
            age,
            current: fresh.then_some(last.figures),
            peak,
        })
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
            reader: Some(Worker { tx }),
            ..Default::default()
        };
        let wake = Wake::default();
        let start = Instant::now();
        let cpu = Temperatures {
            cpu: Some(613),
            gpu: None,
        };
        let sample = Sample {
            cpu: Some(Probe {
                provider: Provider::Coretemp,
                key: 0,
                figures: Figures {
                    temperature: 613,
                    ..Default::default()
                },
            }),
            gpu: None,
        };
        assert!(requests.try_recv().is_err());
        h.poll_at(&wake, start);
        let first = requests.try_recv().unwrap();
        h.poll_at(&wake, start);
        assert!(requests.try_recv().is_err());
        first.send((start, sample)).unwrap();
        assert_eq!(h.poll_at(&wake, start), EVERY);
        assert_eq!(h.latest_at(start), cpu);
        assert_eq!(h.samples(), [(start, cpu)]);
        h.poll_at(&wake, start + EVERY);
        let late = requests.try_recv().unwrap();
        let later = start + EVERY * 4;
        h.poll_at(&wake, later);
        assert!(requests.try_recv().is_err());
        assert_eq!(h.latest_at(later), Temperatures::default());
        late.send((later, sample)).unwrap();
        h.poll_at(&wake, later);
        assert_eq!(h.latest_at(later), Temperatures::default());
        assert_eq!(h.samples().len(), 2);
        let next = requests.try_recv().unwrap();
        next.send((later + Duration::from_millis(200), sample))
            .unwrap();
        // Even a slow UI frame sees the timely reading.
        h.poll_at(&wake, later + EVERY);
        assert_eq!(h.latest_at(later + EVERY), cpu);
        h.poll_at(&wake, later + KEEP + EVERY);
        assert!(h.samples().is_empty());
    }

    #[test]
    fn a_sensor_gap_preserves_recent_peaks_but_a_replacement_starts_a_new_plot() {
        let mut h = TemperatureHistory::default();
        let start = Instant::now();
        let cpu = Probe {
            provider: Provider::LibreHardwareMonitor,
            key: 1,
            figures: Figures {
                temperature: 764,
                load: Some(623),
                milliwatts: Some(70_000),
                ..Default::default()
            },
        };
        let gpu = Probe {
            provider: Provider::WindowsAdapter,
            key: 3,
            figures: Figures {
                temperature: 670,
                memory_mhz: Some(845),
                ..Default::default()
            },
        };
        h.push(
            start,
            Sample {
                cpu: Some(cpu),
                gpu: Some(gpu),
            },
        );
        let mut next = cpu;
        next.figures = Figures {
            temperature: 529,
            load: Some(694),
            ..Default::default()
        };
        h.push(
            start + EVERY,
            Sample {
                cpu: Some(next),
                gpu: None,
            },
        );
        let now = start + EVERY + Duration::from_millis(200);
        let cp = h.summary_at(Sensor::Cpu, now).unwrap();
        assert_eq!(cp.current, Some(next.figures));
        assert_eq!(
            cp.peak,
            Figures {
                load: Some(694),
                ..cpu.figures
            }
        );
        assert_eq!(cp.age, Duration::from_millis(200));
        let gp = h.summary_at(Sensor::Gpu, now).unwrap();
        assert_eq!(gp.current, None);
        assert_eq!(gp.peak, gpu.figures);
        assert_eq!(gp.age, EVERY + Duration::from_millis(200));
        assert!(h.summary_at(Sensor::Both, now).is_none());
        let other = Probe {
            key: 4,
            figures: Figures {
                temperature: 400,
                ..Default::default()
            },
            ..gpu
        };
        h.push(
            start + EVERY * 2,
            Sample {
                cpu: Some(next),
                gpu: Some(other),
            },
        );
        let changed = h.summary_at(Sensor::Gpu, start + EVERY * 2).unwrap();
        assert_eq!(changed.current, Some(other.figures));
        assert_eq!(changed.peak, other.figures);
        assert!(h.samples()[0].1.gpu.is_none());
        assert_eq!(h.samples()[0].1.cpu, Some(764));
        assert_eq!(
            h.summary_at(Sensor::Cpu, start + EVERY * 5)
                .unwrap()
                .current,
            None
        );
        assert_eq!(
            h.summary_at(Sensor::Cpu, start + KEEP + EVERY)
                .unwrap()
                .peak,
            next.figures
        );
        assert!(
            h.summary_at(Sensor::Cpu, start + KEEP + EVERY * 3)
                .is_none()
        );
    }

    #[test]
    fn a_preview_in_a_test_never_starts_an_os_reader() {
        let mut h = TemperatureHistory::default();
        h.poll(&Wake::default());
        assert!(h.reader.is_none());
        assert!(h.samples().is_empty());
    }
}
