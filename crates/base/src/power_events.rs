//! Platform-neutral power notification vocabulary for future desktop listeners.
//! Listeners are opt-in and never access devices or profiles.

#[cfg(target_os = "macos")]
pub mod macos;

#[cfg(target_os = "windows")]
pub mod windows;

/// Sleep and shutdown are independent: a platform may report only one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Transition {
    Sleep,
    Shutdown,
}

/// A preparation may be cancelled, or a sleeping system may resume.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    Prepare(Transition),
    Cancel(Transition),
    Resume,
}

/// Capabilities reported by an initialized platform listener, not inferred
/// from the operating system name alone.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Capabilities {
    pub sleep: bool,
    pub shutdown: bool,
}

impl Capabilities {
    pub fn supports(self, transition: Transition) -> bool {
        match transition {
            Transition::Sleep => self.sleep,
            Transition::Shutdown => self.shutdown,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn power_capabilities_are_independent_and_default_off() {
        for sleep in [false, true] {
            for shutdown in [false, true] {
                let caps = Capabilities { sleep, shutdown };
                assert_eq!(caps.supports(Transition::Sleep), sleep);
                assert_eq!(caps.supports(Transition::Shutdown), shutdown);
            }
        }
        assert!(!Capabilities::default().supports(Transition::Sleep));
        assert!(!Capabilities::default().supports(Transition::Shutdown));
    }
}
