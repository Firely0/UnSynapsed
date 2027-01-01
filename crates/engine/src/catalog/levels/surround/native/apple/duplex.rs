//! A process tap receives output audio. A physical device with a mic is
//! eligible only when the output and global stream indices both say zero.
//! <https://developer.apple.com/documentation/coreaudio/catapdescription>
//! <https://developer.apple.com/documentation/coreaudio/audiohardwaredevice/streams>
//! <https://developer.apple.com/documentation/coreaudio/audiohardwarestream>
use super::{Purpose, player};

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) enum Input {
    PlaybackTap,
    // Keep the complete topology for the next source() comparison.
    DuplexTap { transport: u32, inputs: Vec<u32> },
    BlackHole(u32),
}

impl Input {
    pub(super) fn duplex(
        purpose: Purpose,
        transport: u32,
        device: u32,
        inputs: &[u32],
        outputs: &[u32],
        global: &[u32],
        stream: impl Fn(u32) -> Option<(u32, u32)>,
    ) -> Option<Self> {
        let &[output] = outputs else { return None };
        // CATapDescription.stream is a hardware stream index. Do not
        // assume numbering restarts per direction. Both interpretations
        // must identify the same unique output. AudioHardwareBase.h gives
        // kAudioStreamPropertyDirection as 0 for output and 1 for input.
        if !matches!(purpose, Purpose::System | Purpose::Player)
            || !player::physical(transport)
            || device == 0
            || output == 0
            || output == device
            || inputs.is_empty()
            || global.split_first() != Some((&output, inputs))
            || stream(output) != Some((device, 0))
        {
            return None;
        }
        let mut seen = std::collections::HashSet::new();
        for &id in inputs {
            if id == 0
                || id == output
                || id == device
                || !seen.insert(id)
                || stream(id) != Some((device, 1))
            {
                return None;
            }
        }
        Some(Self::DuplexTap {
            transport,
            inputs: inputs.to_vec(),
        })
    }

    pub(super) fn is_tap(&self) -> bool {
        !matches!(self, Self::BlackHole(_))
    }

    // Never open even a verified physical device for input if creating
    // the private aggregate failed. Only BlackHole uses a direct binding.
    pub(super) fn binding(&self, device: u32, aggregate: Option<u32>) -> Option<u32> {
        if device == 0 {
            return None;
        }
        match (self, aggregate) {
            (Self::BlackHole(_), None) => Some(device),
            (Self::PlaybackTap | Self::DuplexTap { .. }, Some(id)) if id != 0 && id != device => {
                Some(id)
            }
            _ => None,
        }
    }
}

// Check both the active and the full subdevice lists. An inactive
// microphone could otherwise join the private aggregate after startup.
pub(super) fn tap_only(
    active: &[u32],
    devices: usize,
    taps: usize,
    expected: &str,
    actual: &str,
) -> bool {
    active.is_empty() && devices == 0 && taps == 1 && !actual.is_empty() && actual == expected
}

#[cfg(test)]
mod tests {
    use super::super::hal;
    use super::*;
    const USB: u32 = hal::kAudioDeviceTransportTypeUSB;

    fn stream(id: u32) -> Option<(u32, u32)> {
        match id {
            3 => Some((2, 0)),
            4 | 5 => Some((2, 1)),
            _ => None,
        }
    }

    #[test]
    fn a_private_aggregate_may_have_only_the_original_tap() {
        assert!(tap_only(&[], 0, 1, "ours", "ours"));
        assert!(!tap_only(&[4], 0, 1, "ours", "ours"));
        assert!(!tap_only(&[], 1, 1, "ours", "ours"));
        assert!(!tap_only(&[], 0, 0, "ours", "ours"));
        assert!(!tap_only(&[], 0, 2, "ours", "ours"));
        assert!(!tap_only(&[], 0, 1, "ours", "other"));
        assert!(!tap_only(&[], 0, 1, "", ""));
    }

    #[test]
    fn physical_duplex_uses_the_tap_only_and_keeps_the_original_stream_ids() {
        for purpose in [Purpose::System, Purpose::Player] {
            let input = Input::duplex(purpose, USB, 2, &[4, 5], &[3], &[3, 4, 5], stream).unwrap();
            assert!(input.is_tap());
            for invalid in [None, Some(0), Some(2)] {
                assert_eq!(input.binding(2, invalid), None);
            }
            assert_eq!(input.binding(2, Some(9)), Some(9));
            let changed = Input::duplex(purpose, USB, 2, &[4], &[3], &[3, 4], stream).unwrap();
            assert_ne!(changed, input);
        }
        let virtual_input = Input::BlackHole(4);
        assert!(!virtual_input.is_tap());
        assert_eq!(virtual_input.binding(2, None), Some(2));
        assert_eq!(virtual_input.binding(2, Some(9)), None);
        assert_eq!(Input::PlaybackTap.binding(2, None), None);
    }

    #[test]
    fn no_legacy_virtual_network_or_ambiguous_duplex_sources() {
        let valid = |purpose, transport| {
            Input::duplex(purpose, transport, 2, &[4], &[3], &[3, 4], stream).is_some()
        };
        for purpose in [Purpose::Legacy, Purpose::Headphones] {
            assert!(!valid(purpose, USB));
        }
        for transport in [
            0,
            hal::kAudioDeviceTransportTypeAggregate,
            hal::kAudioDeviceTransportTypeVirtual,
            hal::kAudioDeviceTransportTypeAirPlay,
            hal::kAudioDeviceTransportTypeBluetooth,
        ] {
            assert!(!valid(Purpose::System, transport));
        }
        for (inputs, outputs, global) in [
            (&[4][..], &[3][..], &[4, 3][..]),
            (&[4], &[3], &[]),
            (&[4], &[3], &[3, 5]),
            (&[4], &[3, 5], &[3, 5, 4]),
            (&[4, 4], &[3], &[3, 4, 4]),
            (&[3], &[3], &[3, 3]),
            (&[4], &[], &[4]),
            (&[], &[3], &[3]),
            (&[0], &[3], &[3, 0]),
            (&[4], &[0], &[0, 4]),
        ] {
            assert!(
                Input::duplex(Purpose::System, USB, 2, inputs, outputs, global, stream).is_none()
            );
        }
    }

    #[test]
    fn direction_or_owner_disagreement_cannot_authorize_a_tap() {
        for id in [3, 4] {
            for wrong in [
                None,
                Some((7, 0)),
                Some((7, 1)),
                Some((2, 2)),
                Some((2, u32::from(id == 3))),
            ] {
                let read = |n| if n == id { wrong } else { stream(n) };
                assert!(
                    Input::duplex(Purpose::System, USB, 2, &[4], &[3], &[3, 4], read).is_none()
                );
            }
        }
    }
}
