//! Apple Silicon SMC temperature selection. CPU die aggregates avoid parked
//! cores. Per-core CPU names vary by chip and are a display-only fallback.
//! Sensor captures and sentinel ranges: github.com/vladkens/macmon/issues/12
use super::{Sensor, Temperatures, deci};

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
mod driver;
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub(super) use driver::sample;

const CPU_MEAN: u32 = u32::from_be_bytes(*b"TCMb");
const CPU_MAX: u32 = u32::from_be_bytes(*b"TCMz");

#[derive(Default)]
struct Keys {
    performance: Vec<u32>,
    efficiency: Vec<u32>,
    gpu: Vec<u32>,
}

/// SMC indices are sorted. A failed lookup is not the end of a sensor group.
/// Reject partial lists and cap both the search and the eventual read cost.
fn discover(count: u32, key_at: impl Fn(u32) -> Option<u32>) -> Option<Keys> {
    if !(1..=16384).contains(&count) {
        return None;
    }
    let (mut low, mut high) = (0, count);
    while low < high {
        let middle = low + (high - low) / 2;
        if key_at(middle)? < u32::from_be_bytes(*b"T\0\0\0") {
            low = middle + 1;
        } else {
            high = middle;
        }
    }
    let mut keys = Keys::default();
    let mut previous = None;
    for i in low..count {
        let key = key_at(i)?;
        let [prefix, group, digit, suffix] = key.to_be_bytes();
        if prefix > b'T' {
            break;
        }
        if prefix != b'T' || i - low >= 1024 || previous.is_some_and(|prev| key <= prev) {
            return None;
        }
        previous = Some(key);
        if !digit.is_ascii_digit() || !suffix.is_ascii_alphanumeric() {
            continue;
        }
        match group {
            b'p' => keys.performance.push(key),
            b'e' => keys.efficiency.push(key),
            b'g' => keys.gpu.push(key),
            _ => (),
        }
    }
    Some(keys)
}

fn active(value: f32) -> Option<u16> {
    // Power-gated sensors can return small positive numbers as well as zero.
    (value >= 15.).then(|| deci(f64::from(value))).flatten()
}

fn mean(values: impl Iterator<Item = u16>) -> Option<u16> {
    let (sum, count) = values.fold((0u32, 0u32), |(sum, n), v| (sum + u32::from(v), n + 1));
    (count > 0).then(|| ((sum + count / 2) / count) as u16)
}

impl Keys {
    fn read(
        &self,
        sensor: Sensor,
        display: bool,
        read: impl Fn(u32) -> Option<f32>,
    ) -> Temperatures {
        let valid = |&k: &u32| read(k).and_then(active);
        let cpu = if !sensor.cpu() {
            None
        } else if display {
            valid(&CPU_MEAN).or_else(|| valid(&CPU_MAX)).or_else(|| {
                let mut cores = self.performance.iter().filter_map(valid).peekable();
                cores.peek()?;
                mean(cores.chain(self.efficiency.iter().filter_map(valid)))
            })
        } else {
            // A curve must have the controller's CPU maximum. Never use
            // heuristics, a cold efficiency core or an old display sample.
            valid(&CPU_MAX)
        };
        let gpu = if !sensor.gpu() {
            None
        } else if display {
            mean(self.gpu.iter().filter_map(valid))
        } else {
            // Use the hottest active GPU sensor. A missing or malformed
            // reading could conceal that sensor, so fail the whole request.
            let hottest = || {
                let mut max = None;
                for &key in &self.gpu {
                    let value = read(key)?;
                    if (-10.0..15.).contains(&value) {
                        continue;
                    }
                    max = max.max(Some(active(value)?));
                }
                max
            };
            hottest()
        };
        Temperatures { cpu, gpu }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(names: &[&[u8; 4]]) -> Option<Keys> {
        discover(names.len() as u32, |i| {
            Some(u32::from_be_bytes(*names[i as usize]))
        })
    }

    #[test]
    fn validates_the_key_index_and_rejects_incomplete_scans() {
        let k = keys(&[
            b"ABCD", b"TE01", b"Tg0C", b"Tg0f", b"TgA0", b"TgQ!", b"ZZZZ",
        ])
        .unwrap();
        assert_eq!(
            k.gpu,
            [u32::from_be_bytes(*b"Tg0C"), u32::from_be_bytes(*b"Tg0f")]
        );
        assert!(keys(&[b"Tg04", b"Tg04"]).is_none());
        assert!(keys(&[b"Tg04", b"Tg01"]).is_none());
        assert!(discover(u32::MAX, |_| panic!("unbounded search")).is_none());
        assert!(
            discover(3, |i| [Some(0), Some(u32::from_be_bytes(*b"Tg04")), None]
                [i as usize])
            .is_none()
        );
    }

    #[test]
    fn a_failed_key_scan_leaves_only_direct_cpu_readings_available() {
        let k = Keys::default();
        let read = |n| match n {
            CPU_MEAN => Some(65.1),
            CPU_MAX => Some(77.8),
            _ => panic!("unexpected key without a valid index"),
        };
        assert_eq!(
            k.read(Sensor::Both, true, read),
            Temperatures {
                cpu: Some(651),
                gpu: None
            }
        );
        assert_eq!(k.read(Sensor::Gpu, false, read), Temperatures::default());
        assert_eq!(k.read(Sensor::Cpu, false, read).cpu, Some(778));
    }

    #[test]
    fn fallback_cpu_keys_are_display_only_and_need_an_active_performance_core() {
        let k = keys(&[b"Te04", b"Tp00", b"Ts00"]).unwrap();
        let read = |n: u32| match &n.to_be_bytes() {
            b"Te04" => Some(50.),
            b"Tp00" => Some(60.),
            b"Ts00" => Some(20.),
            _ => None,
        };
        assert_eq!(k.read(Sensor::Cpu, true, read).cpu, Some(550));
        assert_eq!(k.read(Sensor::Cpu, false, read).cpu, None);
        assert_eq!(
            k.read(Sensor::Cpu, true, |n| read(n).filter(|v| *v != 60.))
                .cpu,
            None
        );
    }

    #[test]
    fn curves_require_live_die_sensors_and_ignore_sleeping_gpu_cores() {
        let k = keys(&[b"Tg04", b"Tg0C", b"Tg0f", b"Tp00"]).unwrap();
        let sample = |last| {
            move |n: u32| match &n.to_be_bytes() {
                b"TCMb" => Some(73.5),
                b"TCMz" => Some(87.1),
                b"Tp00" => Some(40.),
                b"Tg04" => Some(75.),
                b"Tg0C" => Some(8.4),
                b"Tg0f" => last,
                _ => None,
            }
        };
        assert_eq!(
            k.read(Sensor::Both, true, sample(Some(85.))),
            Temperatures {
                cpu: Some(735),
                gpu: Some(800)
            }
        );
        assert_eq!(
            k.read(Sensor::Both, false, sample(Some(85.))),
            Temperatures {
                cpu: Some(871),
                gpu: Some(850)
            }
        );
        for value in [None, Some(f32::NAN), Some(126.), Some(f32::INFINITY)] {
            assert_eq!(
                k.read(Sensor::Gpu, false, sample(value)),
                Temperatures::default()
            );
        }
        for value in [-4., 0., 8.425, 14.9] {
            assert_eq!(
                k.read(Sensor::Both, false, |_| Some(value)),
                Temperatures::default()
            );
        }
    }
}
