//! Core Audio speaker assignments for one interleaved playback stream.
//! <https://developer.apple.com/documentation/coreaudiotypes/audiochannellayout>
//! <https://developer.apple.com/documentation/coreaudiotypes/audio-channel-layout-tags>
use super::{Purpose, audio};
use audio::{
    kAudioChannelLabel_Center as C, kAudioChannelLabel_LFEScreen as LFE,
    kAudioChannelLabel_Left as L, kAudioChannelLabel_LeftSurround as LS,
    kAudioChannelLabel_LeftSurroundDirect as SL, kAudioChannelLabel_RearSurroundLeft as BL,
    kAudioChannelLabel_RearSurroundRight as BR, kAudioChannelLabel_Right as R,
    kAudioChannelLabel_RightSurround as RS, kAudioChannelLabel_RightSurroundDirect as SR,
};

type Slots = [Option<usize>; 12];

pub(super) struct Preferences {
    pub(super) layout: Vec<u32>,
    pub(super) stereo: Option<Vec<u32>>,
}

impl Preferences {
    pub(super) fn playback(&self, n: u16, purpose: Purpose) -> Option<Map> {
        Map::playback(n, Some(&self.layout), purpose)?.with_stereo(self.stereo.as_deref())
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Map {
    /// Physical channels per frame.
    pub(super) stride: usize,
    /// Interleaved width passed to Tap::feed, including any silent slots.
    pub(super) width: usize,
    slots: Slots,
    pub(super) manual_order: bool,
    factory_loopback: bool,
}

impl Map {
    pub(super) fn loopback(layout: &[u32], stereo: Option<&[u32]>) -> Option<Self> {
        let map = Self::loopback_layout(layout)?;
        if map.factory_loopback && stereo.is_none() {
            return None;
        }
        map.with_stereo(stereo)
    }

    pub(super) fn accepts_block(&self, data: &[f32]) -> bool {
        // A stock BlackHole has other *named* speakers. Examine the
        // complete block before passing any of it to the renderer.
        !self.factory_loopback
            || (data.len().is_multiple_of(16)
                && data
                    .chunks_exact(16)
                    .all(|frame| frame[6..9].iter().chain(&frame[11..]).all(|&v| v == 0.)))
    }

    fn with_stereo(self, stereo: Option<&[u32]>) -> Option<Self> {
        // Stereo and surround apps can play at once. If Core Audio sends
        // stereo elsewhere, a mixed frame cannot be decoded unambiguously.
        // PreferredChannelsForStereo uses one-based channel numbers.
        if let Some(pair) = stereo
            && pair != [self.slots[0]? as u32 + 1, self.slots[1]? as u32 + 1]
        {
            return None;
        }
        Some(self)
    }

    // BlackHole returns one sample per physical lane, even when only
    // some lanes have a speaker assignment. Keep their original offsets.
    fn loopback_layout(layout: &[u32]) -> Option<Self> {
        let manual = Self {
            stride: 16,
            width: 8,
            slots: std::array::from_fn(|i| (i < 8).then_some(i)),
            manual_order: true,
            factory_loopback: false,
        };
        if layout.is_empty() || layout == [0; 3] || layout == [0; 8] {
            return Some(manual);
        }
        let &[tag, bitmap, count, ref rest @ ..] = layout else {
            return None;
        };
        if bitmap != 0 {
            return None;
        }
        if tag == audio::kAudioChannelLayoutTag_DiscreteInOrder | 16
            || tag == audio::kAudioChannelLayoutTag_Unknown | 16
        {
            return (count == 0 && (rest.is_empty() || rest == [0; 5])).then_some(manual);
        }
        // A shorter layout tag describes an order but cannot identify
        // which of the sixteen channels carry it. Never treat a malformed
        // description or an unsupported position as a manual assignment.
        if tag != audio::kAudioChannelLayoutTag_UseChannelDescriptions
            || count != 16
            || rest.len() != 16 * 5
        {
            return None;
        }
        // The verified BlackHole 16ch driver defaults to labels 1..16.
        // Its surround and direct-surround pairs follow the WAVE bitmap
        // order. Lc/Rc at 7/8 are not side speakers.
        // https://github.com/ExistentialAudio/BlackHole/blob/master/BlackHole/BlackHole.c#L2642-L2668
        if rest
            .chunks_exact(5)
            .enumerate()
            .all(|(i, row)| row == [L + i as u32, 0, 0, 0, 0])
        {
            return Some(Self {
                slots: std::array::from_fn(|i| {
                    [L, R, C, LFE, LS, RS, SL, SR]
                        .get(i)
                        .map(|&label| (label - L) as usize)
                }),
                manual_order: false,
                factory_loopback: true,
                ..manual
            });
        }
        let mut labels = [0; 12];
        let mut offsets = [0; 12];
        let mut n = 0;
        for (index, item) in rest.chunks_exact(5).enumerate() {
            let label = item[0];
            if matches!(
                label,
                audio::kAudioChannelLabel_Unknown
                    | audio::kAudioChannelLabel_Unused
                    | audio::kAudioChannelLabel_Discrete
            ) || label == audio::kAudioChannelLabel_Discrete_0 + index as u32
            {
                continue;
            }
            if (audio::kAudioChannelLabel_Discrete_0..=audio::kAudioChannelLabel_Discrete_65535)
                .contains(&label)
            {
                return None;
            }
            *labels.get_mut(n)? = label;
            offsets[n] = index;
            n += 1;
        }
        if n == 0 {
            return Some(manual);
        }
        let named = positions(&labels[..n])?;
        Some(Self {
            slots: named.map(|slot| slot.map(|i| offsets[i])),
            width: if n == 12 { 12 } else { 8 },
            manual_order: false,
            ..manual
        })
    }

    pub(super) fn present(&self) -> [bool; 12] {
        std::array::from_fn(|i| i < self.width && self.slots[i].is_some())
    }
    pub(super) fn lanes(&self) -> [u8; 12] {
        self.slots
            .map(|slot| slot.map_or(0, |offset| (offset + 1) as u8))
    }

    pub(super) fn channels(&self) -> u8 {
        self.slots[..self.width].iter().flatten().count() as u8
    }

    pub(super) fn sample(&self, data: &[f32], i: usize) -> f32 {
        self.slots[i % self.width].map_or(0., |offset| data[i / self.width * self.stride + offset])
    }

    // None indicates a device-wide layout spanning more than one stream.
    // Some(&[]) indicates one stream without a preferred layout.
    pub(super) fn playback(n: u16, layout: Option<&[u32]>, purpose: Purpose) -> Option<Self> {
        if !matches!(n, 2..=8 | 12) || (n == 12 && purpose == Purpose::Legacy) {
            return None;
        }
        let stride = usize::from(n);
        let known = layout.and_then(|words| assignments(stride, words));
        if n == 12 && known.is_none() {
            return None;
        }
        let (width, slots) =
            if purpose == Purpose::Legacy || (purpose == Purpose::Headphones && known.is_none()) {
                // Existing spectrum, broadcast and speaker pairs can still
                // monitor the first stereo pair when positions are unknown.
                // A device-page headphone monitor only takes this fallback
                // for unknown layouts. Known speakers use the full map below.
                // A single pair of surrounds must play at unity on the rear.
                let mut slots = known.unwrap_or_else(stereo);
                let width = match (slots[4], slots[6]) {
                    (Some(_), Some(_)) => 8,
                    (None, None) => 2,
                    (back, _) => {
                        let start = if back.is_some() { 4 } else { 6 };
                        slots.copy_within(start..start + 2, 2);
                        4
                    }
                };
                (width, slots)
            } else {
                (if matches!(n, 2 | 12) { stride } else { 8 }, known?)
            };
        Some(Self {
            stride,
            width,
            slots,
            manual_order: false,
            factory_loopback: false,
        })
    }

    pub(super) fn reversed(&self) -> bool {
        self.stride == 2 && self.slots[0] == Some(1)
    }

    #[cfg(test)]
    pub(super) fn example(n: u16) -> Self {
        use audio::*;
        if n == 12 {
            return Self::playback(
                n,
                Some(&[kAudioChannelLayoutTag_Atmos_7_1_4, 0, 0]),
                Purpose::Player,
            )
            .unwrap();
        }
        let tag = [
            kAudioChannelLayoutTag_Stereo,
            kAudioChannelLayoutTag_DVD_4,
            kAudioChannelLayoutTag_Quadraphonic,
            kAudioChannelLayoutTag_MPEG_5_0_A,
            kAudioChannelLayoutTag_MPEG_5_1_A,
            kAudioChannelLayoutTag_AAC_7_0,
            kAudioChannelLayoutTag_WAVE_7_1,
        ][usize::from(n) - 2];
        Self::playback(n, Some(&[tag, 0, 0]), Purpose::Player).unwrap()
    }
}

fn stereo() -> Slots {
    std::array::from_fn(|i| (i < 2).then_some(i))
}

fn assignments(n: usize, layout: &[u32]) -> Option<Slots> {
    if n == 2 && (layout.is_empty() || layout == [0, 0, 0] || layout == [0; 8]) {
        return Some(stereo());
    }
    let &[tag, bitmap, count, ref rest @ ..] = layout else {
        return None;
    };
    let mut labels = [0; 12];
    if tag == audio::kAudioChannelLayoutTag_UseChannelDescriptions {
        if bitmap != 0 || count as usize != n || rest.len() != 5 * n {
            return None;
        }
        for (label, d) in labels.iter_mut().zip(rest.chunks_exact(5)) {
            *label = d[0];
        }
    } else {
        // Some producers return sizeof(AudioChannelLayout), including
        // the unused first AudioChannelDescription in the C declaration.
        if count != 0 || (!rest.is_empty() && rest != [0; 5]) {
            return None;
        }
        if tag == audio::kAudioChannelLayoutTag_UseChannelBitmap {
            // Bit positions 0..5, 9 and 10 correspond to labels 1..6,
            // 10 and 11, in ascending stream order. For 7.1.4 accept
            // only the top-front and one complete top-back/rear pair.
            if (bitmap & !0x63f != 0 && !matches!(bitmap, 0x2d63f | 0x0500_563f))
                || bitmap.count_ones() as usize != n
            {
                return None;
            }
            let mut bits = bitmap;
            for label in &mut labels[..n] {
                *label = match bits.trailing_zeros() {
                    24 => audio::kAudioChannelLabel_LeftTopRear,
                    26 => audio::kAudioChannelLabel_RightTopRear,
                    bit => bit + 1,
                };
                bits &= bits - 1;
            }
        } else {
            let order = named(tag)?;
            if bitmap != 0 || order.len() != n {
                return None;
            }
            labels[..n].copy_from_slice(order);
        }
    }
    positions(&labels[..n])
}

fn positions(labels: &[u32]) -> Option<Slots> {
    let find = |id| labels.iter().position(|&label| label == id);
    let pair = |left, right| Some([Some(find(left)?), Some(find(right)?)]);
    let mut front = pair(L, R);
    if labels.len() == 2 {
        // A two-channel endpoint may be unassigned in Audio MIDI Setup.
        if labels.iter().all(|&l| {
            matches!(
                l,
                audio::kAudioChannelLabel_Unknown
                    | audio::kAudioChannelLabel_Unused
                    | audio::kAudioChannelLabel_Discrete
                    | audio::kAudioChannelLabel_Discrete_0
                    | audio::kAudioChannelLabel_Discrete_1
            )
        }) {
            return Some(stereo());
        }
        front = front
            .or_else(|| {
                pair(
                    audio::kAudioChannelLabel_HeadphonesLeft,
                    audio::kAudioChannelLabel_HeadphonesRight,
                )
            })
            .or_else(|| {
                pair(
                    audio::kAudioChannelLabel_LeftTotal,
                    audio::kAudioChannelLabel_RightTotal,
                )
            });
    }
    let [l, r] = front?;
    let mut back = pair(BL, BR).or_else(|| {
        pair(
            audio::kAudioChannelLabel_LeftBackSurround,
            audio::kAudioChannelLabel_RightBackSurround,
        )
    });
    let mut side = pair(SL, SR).or_else(|| {
        pair(
            audio::kAudioChannelLabel_LeftSideSurround,
            audio::kAudioChannelLabel_RightSideSurround,
        )
    });
    // Apple MPEG 7.1 C pairs Ls/Rs with explicit rears. WAVE bitmaps
    // pair Ls/Rs (back) with Lsd/Rsd (side). A lone Ls/Rs pair uses
    // the engine's conventional quad/5.1 surround slots.
    if let Some(generic) = pair(LS, RS) {
        if back.is_none() {
            back = Some(generic);
        } else if side.is_none() {
            side = Some(generic);
        }
    }
    let [bl, br] = back.unwrap_or_default();
    let [sl, sr] = side.unwrap_or_default();
    let mut slots = [None; 12];
    slots[..8].copy_from_slice(&[l, r, find(C), find(LFE), bl, br, sl, sr]);
    if labels.len() == 12 {
        slots[8..10].copy_from_slice(&pair(
            audio::kAudioChannelLabel_LeftTopFront,
            audio::kAudioChannelLabel_RightTopFront,
        )?);
        let top_back = pair(
            audio::kAudioChannelLabel_LeftTopRear,
            audio::kAudioChannelLabel_RightTopRear,
        )
        .or_else(|| {
            pair(
                audio::kAudioChannelLabel_TopBackLeft,
                audio::kAudioChannelLabel_TopBackRight,
            )
        })?;
        slots[10..].copy_from_slice(&top_back);
    }
    // Each supported label belongs to exactly one slot. Any duplicate,
    // unpaired, unknown or unrepresentable position leaves an input over.
    (slots.iter().flatten().count() == labels.len()).then_some(slots)
}

// CoreAudioBaseTypes.h gives the exact stream order for each tag. Aliases
// such as AudioUnit_5_1, ITU_3_2_1, Logic_5_1_A and MPEG_5_1_A share an ID.
fn named(tag: u32) -> Option<&'static [u32]> {
    Some(match tag {
        // PCM speaker tags only. These describe an already decoded bus.
        audio::kAudioChannelLayoutTag_Atmos_7_1_4 => &[
            L,
            R,
            C,
            LFE,
            LS,
            RS,
            BL,
            BR,
            audio::kAudioChannelLabel_LeftTopFront,
            audio::kAudioChannelLabel_RightTopFront,
            audio::kAudioChannelLabel_LeftTopRear,
            audio::kAudioChannelLabel_RightTopRear,
        ],
        audio::kAudioChannelLayoutTag_Logic_Atmos_7_1_4_B => &[
            L,
            R,
            BL,
            BR,
            LS,
            RS,
            C,
            LFE,
            audio::kAudioChannelLabel_LeftTopFront,
            audio::kAudioChannelLabel_RightTopFront,
            audio::kAudioChannelLabel_LeftTopRear,
            audio::kAudioChannelLabel_RightTopRear,
        ],
        audio::kAudioChannelLayoutTag_Stereo
        | audio::kAudioChannelLayoutTag_StereoHeadphones
        | audio::kAudioChannelLayoutTag_Binaural
        | audio::kAudioChannelLayoutTag_MatrixStereo => &[L, R],
        tag if tag == audio::kAudioChannelLayoutTag_DiscreteInOrder | 2
            || tag == audio::kAudioChannelLayoutTag_Unknown | 2 =>
        {
            &[L, R]
        }
        audio::kAudioChannelLayoutTag_DVD_4 => &[L, R, LFE],
        audio::kAudioChannelLayoutTag_MPEG_3_0_A => &[L, R, C],
        audio::kAudioChannelLayoutTag_MPEG_3_0_B => &[C, L, R],
        audio::kAudioChannelLayoutTag_AC3_3_0 => &[L, C, R],
        audio::kAudioChannelLayoutTag_DVD_10 => &[L, R, C, LFE],
        audio::kAudioChannelLayoutTag_AC3_3_0_1 => &[L, C, R, LFE],
        audio::kAudioChannelLayoutTag_DTS_3_1 => &[C, L, R, LFE],
        audio::kAudioChannelLayoutTag_Quadraphonic | audio::kAudioChannelLayoutTag_ITU_2_2 => {
            &[L, R, LS, RS]
        }
        audio::kAudioChannelLayoutTag_WAVE_4_0_B => &[L, R, BL, BR],
        audio::kAudioChannelLayoutTag_DVD_6 => &[L, R, LFE, LS, RS],
        audio::kAudioChannelLayoutTag_DVD_18 => &[L, R, LS, RS, LFE],
        audio::kAudioChannelLayoutTag_MPEG_5_0_A => &[L, R, C, LS, RS],
        audio::kAudioChannelLayoutTag_MPEG_5_0_B | audio::kAudioChannelLayoutTag_Pentagonal => {
            &[L, R, LS, RS, C]
        }
        audio::kAudioChannelLayoutTag_MPEG_5_0_C => &[L, C, R, LS, RS],
        audio::kAudioChannelLayoutTag_MPEG_5_0_D => &[C, L, R, LS, RS],
        audio::kAudioChannelLayoutTag_MPEG_5_0_E => &[L, R, BL, BR, C],
        audio::kAudioChannelLayoutTag_WAVE_5_0_B => &[L, R, C, BL, BR],
        audio::kAudioChannelLayoutTag_Ogg_5_0 => &[L, C, R, BL, BR],
        audio::kAudioChannelLayoutTag_MPEG_5_1_A => &[L, R, C, LFE, LS, RS],
        audio::kAudioChannelLayoutTag_MPEG_5_1_B => &[L, R, LS, RS, C, LFE],
        audio::kAudioChannelLayoutTag_MPEG_5_1_C => &[L, C, R, LS, RS, LFE],
        audio::kAudioChannelLayoutTag_MPEG_5_1_D => &[C, L, R, LS, RS, LFE],
        audio::kAudioChannelLayoutTag_MPEG_5_1_E => &[L, R, BL, BR, C, LFE],
        audio::kAudioChannelLayoutTag_WAVE_5_1_B => &[L, R, C, LFE, BL, BR],
        audio::kAudioChannelLayoutTag_Ogg_5_1 => &[L, C, R, BL, BR, LFE],
        audio::kAudioChannelLayoutTag_AudioUnit_7_0 => &[L, R, LS, RS, C, BL, BR],
        audio::kAudioChannelLayoutTag_AAC_7_0 => &[C, L, R, LS, RS, BL, BR],
        audio::kAudioChannelLayoutTag_EAC_7_0_A => &[L, C, R, LS, RS, BL, BR],
        audio::kAudioChannelLayoutTag_WAVE_7_1 => &[L, R, C, LFE, BL, BR, LS, RS],
        audio::kAudioChannelLayoutTag_MPEG_7_1_C => &[L, R, C, LFE, LS, RS, BL, BR],
        audio::kAudioChannelLayoutTag_MPEG_7_1_D => &[L, R, BL, BR, LS, RS, C, LFE],
        audio::kAudioChannelLayoutTag_AAC_7_1_B => &[C, L, R, LS, RS, BL, BR, LFE],
        audio::kAudioChannelLayoutTag_EAC3_7_1_A => &[L, C, R, LS, RS, LFE, BL, BR],
        audio::kAudioChannelLayoutTag_EAC3_7_1_C => &[L, C, R, LS, RS, LFE, SL, SR],
        audio::kAudioChannelLayoutTag_Logic_7_1_B => &[L, R, LS, RS, BL, BR, C, LFE],
        audio::kAudioChannelLayoutTag_Ogg_7_1 => &[L, C, R, LS, RS, BL, BR, LFE],
        _ => return None,
    })
}

#[cfg(test)]
mod tests;
