//! Map a selected playback monitor to the headphone renderer. A six-channel
//! source can have either side or back surrounds. Never infer positions from
//! the stream width or let the server synthesize omitted speakers.
use super::*;

#[derive(Clone, Copy)]
pub(super) struct Layout {
    pub map: p::ChannelMap,
    slots: Option<[Option<usize>; 8]>,
}
impl Layout {
    pub fn supported(map: &p::ChannelMap) -> bool {
        *map == p::ChannelMap::stereo() || positions(map).is_some()
    }

    pub fn select(input: &Source, bus: &Shared, map: &p::ChannelMap) -> Result<Self> {
        let headphones = matches!(input, Source::Monitor(_))
            && bus
                .mix
                .lock()
                .map_err(|_| anyhow::anyhow!(CHECK_AUDIO))?
                .headphones
                .is_some();
        if headphones && let Some(slots) = positions(map) {
            return Ok(Self {
                map: *map,
                slots: Some(slots),
            });
        }
        // For ambiguous positions ask Pulse for a conventional stereo mix.
        // Leave mic, broadcast and independent speaker-pair routing alone.
        let map = if headphones {
            p::ChannelMap::stereo()
        } else {
            pairs(map)
        };
        Ok(Self { map, slots: None })
    }

    pub fn discrete(&self) -> bool {
        self.slots.is_some()
    }

    pub fn feed(&self, data: &[u8], taps: &[Tap]) -> bool {
        let width = usize::from(self.map.num_channels());
        if width == 0 || !data.len().is_multiple_of(4 * width) {
            return false;
        }
        let read =
            |i: usize| f32::from_le_bytes(data[i * 4..i * 4 + 4].try_into().expect("full sample"));
        for tap in taps {
            if let Some(slots) = &self.slots {
                tap.feed(data.len() / (4 * width) * 8, 8, |i| {
                    slots[i % 8].map_or(0., |offset| read(i / 8 * width + offset))
                });
            } else {
                tap.feed(data.len() / 4, width, read);
            }
        }
        true
    }
}

fn positions(map: &p::ChannelMap) -> Option<[Option<usize>; 8]> {
    if !(3..=8).contains(&map.num_channels()) {
        return None;
    }
    let mut slots = [None; 8];
    let layout = surround_map();
    for (offset, name) in map.into_iter().enumerate() {
        let idx = layout.into_iter().position(|v| v == name)?;
        if slots[idx].replace(offset).is_some() {
            return None;
        }
    }
    (slots[0].is_some() && slots[1].is_some()).then_some(slots)
}

// Positional pairs used by separate front/rear speakers. In particular a
// single side pair feeds the rear endpoint at unity, without zero padding.
fn pairs(map: &p::ChannelMap) -> p::ChannelMap {
    use p::ChannelPosition::*;
    let pair = |a, b| [a, b].iter().all(|ch| map.into_iter().any(|p| p == *ch));
    if pair(RearLeft, RearRight) && pair(FrontCenter, Lfe) {
        if pair(SideLeft, SideRight) {
            surround_map()
        } else {
            p::ChannelMap::new([FrontLeft, FrontRight, FrontCenter, Lfe, RearLeft, RearRight])
        }
    } else if pair(RearLeft, RearRight) {
        p::ChannelMap::new([FrontLeft, FrontRight, RearLeft, RearRight])
    } else if pair(SideLeft, SideRight) {
        p::ChannelMap::new([FrontLeft, FrontRight, SideLeft, SideRight])
    } else {
        p::ChannelMap::stereo()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use p::ChannelPosition::*;

    fn headset() -> Shared {
        let bus = Shared::new(Mix {
            headphones: Some(spatial::Plan::default()),
            ..Default::default()
        });
        bus.opened.store(true, Ordering::Release);
        bus
    }

    fn render(tap: Tap, bus: Shared, rear: bool) -> Vec<f32> {
        let mut sink = Sink::new(bus, Mode::Live, RATE, rear, Some(tap));
        let mut out = vec![0.; 2048];
        sink.render(out.len(), 2, |i, x| out[i] = x);
        out
    }

    #[test]
    fn labeled_monitor_matches_discrete_renderer_for_side_back_and_reordered_sources() {
        let monitor = Source::Monitor("movie".into());
        let positions = [
            FrontLeft,
            FrontRight,
            FrontCenter,
            Lfe,
            RearLeft,
            RearRight,
            SideLeft,
            SideRight,
        ];
        for order in [
            &[0, 1, 2, 3, 6, 7][..],
            &[0, 1, 4, 5, 2, 3],
            &[0, 1, 4, 5, 2, 3, 6, 7],
            &[2, 0, 1, 6, 7, 4, 5, 3],
            &[0, 1, 6, 7],
            &[0, 1, 2],
        ] {
            let map = p::ChannelMap::new(order.iter().map(|&i| positions[i]));
            let layout = Layout::select(&monitor, &headset(), &map).unwrap();
            assert_eq!(layout.map, map);
            assert!(layout.discrete());
            let mut expected = vec![0f32; 2400 * 8];
            let mut bytes = vec![0u8; 2400 * order.len() * 4];
            for (offset, &channel) in order.iter().enumerate() {
                let frame = 50 + channel * 96;
                expected[frame * 8 + channel] = 0.5;
                let i = (frame * order.len() + offset) * 4;
                bytes[i..i + 4].copy_from_slice(&0.5f32.to_le_bytes());
            }
            let direct = Tap::new(RATE);
            direct.feed(expected.len(), 8, |i| expected[i]);
            let tap = Tap::new(RATE);
            let taps = std::slice::from_ref(&tap);
            assert!(!layout.feed(&bytes[..bytes.len() - 1], taps));
            assert!(layout.feed(&bytes, taps));
            let reference = render(direct, headset(), true);
            assert!(reference.iter().any(|x| x.abs() > 0.01));
            assert_eq!(render(tap, headset(), true), reference, "{order:?}");
        }
    }

    #[test]
    fn ambiguous_monitor_positions_and_mono_inputs_use_the_server_stereo_mix() {
        let monitor = Source::Monitor("stereo".into());
        for map in [
            p::ChannelMap::new([FrontLeft, FrontRight, FrontCenter, FrontCenter]),
            p::ChannelMap::new([FrontLeft, FrontRight, RearCenter]),
            p::ChannelMap::new([FrontLeft, SideLeft, SideRight]),
            p::ChannelMap::new([Aux0, Aux1, Aux2, Aux3]),
            p::ChannelMap::mono(),
            p::ChannelMap::stereo(),
        ] {
            let layout = Layout::select(&monitor, &headset(), &map).unwrap();
            assert!(!layout.discrete());
            assert_eq!(layout.map, p::ChannelMap::stereo());
        }
    }

    #[test]
    fn independent_speakers_keep_full_side_level_and_inputs_do_not_use_headphone_mapping() {
        let map =
            p::ChannelMap::new([FrontLeft, FrontRight, FrontCenter, Lfe, SideLeft, SideRight]);
        let bus = Shared::new(Mix {
            rear: 100,
            ..Default::default()
        });
        bus.opened.store(true, Ordering::Release);
        let monitor = Source::Monitor("surround".into());
        let layout = Layout::select(&monitor, &bus, &map).unwrap();
        let four = p::ChannelMap::new([FrontLeft, FrontRight, SideLeft, SideRight]);
        assert_eq!(layout.map, four);
        assert!(!layout.discrete());
        let taps = [Tap::new(RATE), Tap::new(RATE)];
        let bytes = [0.1f32, 0.2, 0.3, 0.4]
            .into_iter()
            .flat_map(f32::to_le_bytes)
            .collect::<Vec<_>>()
            .repeat(2400);
        assert!(layout.feed(&bytes, &taps));
        for (i, tap) in taps.into_iter().enumerate() {
            let samples = render(tap, bus.clone(), i == 1);
            let expected = [[0.1, 0.2], [0.3, 0.4]][i];
            assert!((samples[2046] - expected[0]).abs() < 0.001);
            assert!((samples[2047] - expected[1]).abs() < 0.001);
        }
        assert_eq!(
            Layout::select(&monitor, &bus, &surround_map()).unwrap().map,
            surround_map()
        );
        let mic = Source::Microphone(voice::Input {
            name: "mic".into(),
            index: None,
        });
        for source in [mic, Source::SelectedInput("line".into())] {
            let inputs = Layout::select(&source, &headset(), &map).unwrap();
            assert_eq!(inputs.map, four);
            assert!(!inputs.discrete());
            assert_eq!(
                Layout::select(&source, &bus, &p::ChannelMap::mono())
                    .unwrap()
                    .map,
                p::ChannelMap::stereo()
            );
        }
    }
}
