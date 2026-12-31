//! Keep one state bit and two edges per selected usage. No text conversion,
//! key history, desktop-wide trigger or remapping of controls.
use super::*;

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub(super) use windows::Selected;
#[cfg(windows)]
pub use windows::foreground_message;

#[derive(Clone)]
pub(super) struct State {
    ignored: [bool; 256],
    down: [bool; 256],
    rise: [bool; 256],
    fall: [bool; 256],
}
impl State {
    pub(super) fn new(ignored: [bool; 256]) -> Self {
        Self {
            ignored,
            down: [false; 256],
            rise: [false; 256],
            fall: [false; 256],
        }
    }

    pub(super) fn set(&mut self, key: u8, down: bool) {
        let index = usize::from(key);
        if self.ignored[index] {
            self.ignored[index] = down;
        } else if self.down[index] != down {
            self.rise[index] |= down;
            self.fall[index] |= !down;
            self.down[index] = down;
        }
    }

    pub(super) fn take(&mut self) -> Self {
        let sample = self.clone();
        self.rise.fill(false);
        self.fall.fill(false);
        sample
    }

    pub(super) fn rising(&self, selected: &[u8]) -> bool {
        selected.iter().any(|&k| self.rise[usize::from(k)])
    }

    pub(super) fn apply(&self, keys: &BTreeSet<u8>, button: &mut Button, now: Instant) {
        let any = |flags: &[bool; 256]| keys.iter().any(|&key| flags[usize::from(key)]);
        button.update(any(&self.rise), any(&self.fall), any(&self.down), now);
    }
}

#[cfg(target_os = "linux")]
enum Device {
    Keyboard(crate::catalog::scenes::reactive::Keyboard),
    Mouse(crate::catalog::onboard::local::physical::record::LightingButtons),
}
#[cfg(target_os = "linux")]
impl Device {
    fn open(unit: Unit, keys: &[u8]) -> Result<Self> {
        if mouse_model(unit.pid).is_some() {
            Ok(Self::Mouse(
                crate::catalog::onboard::local::physical::record::LightingButtons::open(
                    unit, keys,
                )?,
            ))
        } else {
            Ok(Self::Keyboard(
                crate::catalog::scenes::reactive::Keyboard::open(unit.pid, keys)?,
            ))
        }
    }
    fn down(&mut self, keys: &[u8], state: &mut [bool; 256]) -> Result<()> {
        match self {
            Self::Keyboard(k) => k.down(keys, state),
            Self::Mouse(m) => m.down(keys, state),
        }
    }
}
#[cfg(target_os = "macos")]
use crate::mac::buttons::Controls as Device;

#[cfg(not(windows))]
pub(super) struct Selected {
    device: Device,
    keys: Vec<u8>,
    state: State,
}

#[cfg(not(windows))]
impl Selected {
    pub(super) fn open(unit: Unit, keys: &[u8], guard: &Arc<Guard>) -> Result<Self> {
        let mut device = Device::open(unit, keys)?;
        guard.check(false)?;
        let mut held = [false; 256];
        device.down(keys, &mut held)?;
        Ok(Self {
            device,
            keys: keys.to_vec(),
            state: State::new(held),
        })
    }
    pub(super) fn sample(&mut self) -> Result<State> {
        let mut down = [false; 256];
        self.device.down(&self.keys, &mut down)?;
        for &key in &self.keys {
            self.state.set(key, down[usize::from(key)]);
        }
        Ok(self.state.take())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn held_at_open_cannot_leak_an_edge_and_short_taps_survive_one_sample() {
        let mut held = [false; 256];
        held[4] = true;
        let mut keys = State::new(held);
        keys.set(4, true);
        keys.set(4, false);
        let initial = keys.take();
        assert!(!initial.down[4] && !initial.rise[4] && !initial.fall[4]);
        keys.set(4, true);
        keys.set(4, false);
        keys.set(5, true);
        let first = keys.take();
        assert!(!first.rising(&[6]));
        assert!(first.rising(&[4, 6]));
        assert!(!first.down[4] && first.rise[4] && first.fall[4]);
        assert!(first.rise[5] && first.down[5] && !first.fall[5]);
        keys.set(5, true);
        let second = keys.take();
        assert!(!second.rising(&[4, 5]));
        assert!(second.down[5]);
        assert_eq!(second.rise, [false; 256]);
        assert_eq!(second.fall, [false; 256]);
    }
}
