//! PipeWire video negotiation. Keep CPU-readable 8-bit formats preferred.
//! The packed 10-bit fallback is restricted to declared full-range sRGB.
use super::{Rate, frame::PixelFormat};
use anyhow::{Result, bail, ensure};
use kodecs_pipewire::spa::{
    param::{
        ParamType,
        format::{FormatProperties as Key, MediaSubtype, MediaType},
        format_utils,
        video::{
            VideoColorMatrix, VideoColorPrimaries, VideoColorRange, VideoFlags, VideoFormat,
            VideoInfoRaw, VideoInterlaceMode, VideoTransferFunction,
        },
    },
    pod::{ChoiceValue, Pod, PodBuf, PropertyFlags, Value, object, property},
    utils::{Choice, ChoiceEnum, Fraction, Rectangle, SpaTypes},
};

#[derive(Clone, Copy)]
pub(super) enum Depth {
    Eight,
    Ten,
}

// Prefer the fastest supported lighting cadence, including variable-rate
// producers. Keep a second offer for compositors with fixed display rates.
// Either way the consumer clock gates all pixel reads.
pub(super) fn offer(depth: Depth, capped: bool) -> Result<PodBuf> {
    // Offer 10-bit layouts separately, after the established 8-bit path.
    // Supplying color defaults here could label an unspecified input as sRGB.
    let formats = match depth {
        Depth::Eight => property!(
            Key::VideoFormat,
            Choice,
            Enum,
            Id,
            VideoFormat::BGRx,
            VideoFormat::BGRx,
            VideoFormat::BGRA,
            VideoFormat::RGBx,
            VideoFormat::RGBA
        ),
        Depth::Ten => property!(
            Key::VideoFormat,
            Choice,
            Enum,
            Id,
            VideoFormat::xRGB_210LE,
            VideoFormat::xRGB_210LE,
            VideoFormat::xBGR_210LE,
            VideoFormat::RGBx_102LE,
            VideoFormat::BGRx_102LE,
            VideoFormat::ARGB_210LE,
            VideoFormat::ABGR_210LE,
            VideoFormat::RGBA_102LE,
            VideoFormat::BGRA_102LE,
        ),
    };
    let fps = Rate::Ten.fps();
    let mut format = object!(
        SpaTypes::ObjectParamFormat,
        ParamType::EnumFormat,
        property!(Key::MediaType, Id, MediaType::Video),
        property!(Key::MediaSubtype, Id, MediaSubtype::Raw),
        formats,
        property!(
            Key::VideoSize,
            Choice,
            Range,
            Rectangle,
            Rectangle {
                width: 1920,
                height: 1080
            },
            Rectangle {
                width: 1,
                height: 1
            },
            Rectangle {
                width: 16384,
                height: 16384
            }
        ),
        property!(
            Key::VideoFramerate,
            Choice,
            Range,
            Fraction,
            Fraction { num: fps, denom: 1 },
            Fraction { num: 0, denom: 1 },
            Fraction {
                num: if capped { fps } else { 240 },
                denom: 1
            }
        ),
    );
    if capped {
        format.properties.push(property!(
            Key::VideoMaxFramerate,
            Choice,
            Range,
            Fraction,
            Fraction { num: fps, denom: 1 },
            Fraction { num: 0, denom: 1 },
            Fraction { num: fps, denom: 1 }
        ));
    }
    Ok(PodBuf::new(&Value::Object(format))?)
}

#[derive(Clone, Copy)]
pub(super) struct VideoSpec {
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) format: PixelFormat,
}

impl VideoSpec {
    pub(super) fn parse(param: &Pod) -> Result<Self> {
        let mut keys = std::collections::BTreeSet::new();
        for property in param.as_object()?.properties {
            // The media type reader takes the first occurrence, whereas
            // the raw-video parser can overwrite earlier properties.
            ensure!(keys.insert(property.key), "Unsupported pixel format");
            // The raw-video reader ignores wrong types and unresolved choices.
            // Neither can prove the layout or the transfer function.
            let key = Key::from_raw(property.key);
            let valid = match key {
                Key::VideoModifier => property.value()? == Value::Long(0),
                Key::VideoViews => matches!(
                    property.value()?,
                    Value::Int(_) | Value::Choice(ChoiceValue::Int(Choice(_, ChoiceEnum::None(_))))
                ),
                Key::VideoSize => matches!(
                    property.value()?,
                    Value::Rectangle(_)
                        | Value::Choice(ChoiceValue::Rectangle(Choice(_, ChoiceEnum::None(_))))
                ),
                Key::VideoFormat
                | Key::VideoInterlaceMode
                | Key::VideoMultiviewMode
                | Key::VideoColorRange
                | Key::VideoColorMatrix
                | Key::VideoTransferFunction
                | Key::VideoColorPrimaries => matches!(
                    property.value()?,
                    Value::Id(_) | Value::Choice(ChoiceValue::Id(Choice(_, ChoiceEnum::None(_))))
                ),
                _ => continue,
            };
            ensure!(
                valid && !property.flags().contains(PropertyFlags::DONT_FIXATE),
                "Unsupported pixel format"
            );
        }
        ensure!(
            format_utils::parse_format(param)? == (MediaType::Video, MediaSubtype::Raw),
            "Expected raw video"
        );
        let mut info = VideoInfoRaw::new();
        info.parse(param)?;
        // CPU sampling assumes a single, linear progressive image. An
        // otherwise familiar channel order does not imply that layout.
        ensure!(
            info.modifier() == 0
                && !info
                    .flags()
                    .contains(VideoFlags::MODIFIER_FIXATION_REQUIRED)
                && info.interlace_mode() == VideoInterlaceMode::Progressive
                && info.views() <= 1
                && matches!(info.multiview_mode(), -1 | 0),
            "Unsupported pixel format"
        );
        // Preserve the usual untagged 8-bit desktop formats. Never interpret
        // PQ or HLG as sRGB. A packed 10-bit layout conveys no colorimetry,
        // so require all four properties to be fixed by the producer.
        ensure!(
            !matches!(
                info.transfer_function(),
                VideoTransferFunction::SMPTE2084 | VideoTransferFunction::ARIB_STD_B67
            ),
            "Unsupported pixel format"
        );
        let srgb = info.color_range() == VideoColorRange::Full
            && info.color_matrix() == VideoColorMatrix::RGB
            && info.transfer_function() == VideoTransferFunction::SRGB
            && info.color_primaries() == VideoColorPrimaries::BT709;
        let format = match info.format() {
            VideoFormat::BGRx | VideoFormat::BGRA => PixelFormat::Bgrx,
            VideoFormat::RGBx | VideoFormat::RGBA => PixelFormat::Rgbx,
            VideoFormat::xRGB_210LE | VideoFormat::ARGB_210LE if srgb => PixelFormat::Xrgb210Le,
            VideoFormat::xBGR_210LE | VideoFormat::ABGR_210LE if srgb => PixelFormat::Xbgr210Le,
            VideoFormat::RGBx_102LE | VideoFormat::RGBA_102LE if srgb => PixelFormat::Rgbx102Le,
            VideoFormat::BGRx_102LE | VideoFormat::BGRA_102LE if srgb => PixelFormat::Bgrx102Le,
            _ => bail!("Unsupported pixel format"),
        };
        let size = info.size();
        ensure!(
            (1..=16384).contains(&size.width) && (1..=16384).contains(&size.height),
            "Invalid video dimensions"
        );
        Ok(Self {
            width: size.width,
            height: size.height,
            format,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::super::frame::{FrameView, Transform};
    use super::*;
    use kodecs_pipewire::spa::{
        pod::Property,
        utils::{ChoiceFlags, Id},
    };

    fn input(format: VideoFormat, extra: impl IntoIterator<Item = Property>) -> Result<PodBuf> {
        let mut obj = object!(
            SpaTypes::ObjectParamFormat,
            ParamType::Format,
            property!(Key::MediaType, Id, MediaType::Video),
            property!(Key::MediaSubtype, Id, MediaSubtype::Raw),
            property!(Key::VideoFormat, Id, format),
            property!(
                Key::VideoSize,
                Rectangle,
                Rectangle {
                    width: 2,
                    height: 2
                }
            ),
        );
        obj.properties.extend(extra);
        Ok(PodBuf::new(&Value::Object(obj))?)
    }

    fn srgb() -> [Property; 4] {
        [
            property!(Key::VideoColorRange, Id, VideoColorRange::Full),
            property!(Key::VideoColorMatrix, Id, VideoColorMatrix::RGB),
            property!(Key::VideoTransferFunction, Id, VideoTransferFunction::SRGB),
            property!(Key::VideoColorPrimaries, Id, VideoColorPrimaries::BT709),
        ]
    }

    #[test]
    fn offers_prefer_the_consumer_rate_without_inventing_color_metadata() -> Result<()> {
        for (depth, default, count) in [
            (Depth::Eight, VideoFormat::BGRx, 4),
            (Depth::Ten, VideoFormat::xRGB_210LE, 8),
        ] {
            for capped in [true, false] {
                let pod = offer(depth, capped)?;
                assert_eq!(
                    format_utils::parse_format(&pod)?,
                    (MediaType::Video, MediaSubtype::Raw)
                );
                let obj = pod.as_object()?;
                let field = |key: Key| obj.find_prop(Id(key.as_raw()));
                let Value::Choice(ChoiceValue::Id(Choice(
                    _,
                    ChoiceEnum::Enum {
                        default: chosen,
                        alternatives,
                    },
                ))) = field(Key::VideoFormat).unwrap().value()?
                else {
                    panic!("Missing formats")
                };
                assert_eq!(chosen, Id(default.as_raw()));
                assert_eq!(alternatives.len(), count);
                for property in srgb() {
                    assert!(obj.find_prop(Id(property.key)).is_none());
                }
                let rate = |num| Fraction { num, denom: 1 };
                for key in [Key::VideoFramerate, Key::VideoMaxFramerate] {
                    if !capped && key == Key::VideoMaxFramerate {
                        assert!(field(key).is_none());
                        continue;
                    }
                    let Value::Choice(ChoiceValue::Fraction(Choice(
                        _,
                        ChoiceEnum::Range { default, min, max },
                    ))) = field(key).unwrap().value()?
                    else {
                        panic!("Expected a rate range")
                    };
                    assert_eq!(
                        (default, min, max),
                        (rate(10), rate(0), rate(if capped { 10 } else { 240 }))
                    );
                }
            }
        }
        Ok(())
    }

    #[test]
    fn packed_srgb_reads_unaligned_little_endian_pixels_and_ignores_alpha() -> Result<()> {
        // R=1023, G=512, B=17 for RGB layouts. Two bits at either end
        // distinguish leading and trailing alpha even for black.
        for (formats, word, alpha, expected) in [
            (
                [VideoFormat::xRGB_210LE, VideoFormat::ARGB_210LE],
                0xfff8_0011u32,
                0xc000_0000u32,
                [255, 128, 4],
            ),
            (
                [VideoFormat::xBGR_210LE, VideoFormat::ABGR_210LE],
                0xfff8_0011,
                0xc000_0000,
                [4, 128, 255],
            ),
            (
                [VideoFormat::RGBx_102LE, VideoFormat::RGBA_102LE],
                0xffe0_0047,
                3,
                [255, 128, 4],
            ),
            (
                [VideoFormat::BGRx_102LE, VideoFormat::BGRA_102LE],
                0xffe0_0047,
                3,
                [4, 128, 255],
            ),
        ] {
            for format in formats {
                let spec = VideoSpec::parse(&input(format, srgb())?)?;
                let mut bytes = [0; 17];
                bytes[..4].copy_from_slice(&alpha.to_le_bytes());
                bytes[4..8].copy_from_slice(&u32::MAX.to_le_bytes());
                bytes[9..13].copy_from_slice(&word.to_le_bytes());
                bytes[13..].copy_from_slice(&(word ^ alpha).to_le_bytes());
                let frame = FrameView::new(
                    &bytes,
                    spec.width,
                    spec.height,
                    9,
                    spec.format,
                    Transform::Normal,
                )?;
                assert_eq!(frame.rgb_at(0, 0), Some([0; 3]));
                assert_eq!(frame.rgb_at(1, 0), Some([255; 3]));
                assert_eq!(frame.rgb_at(0, 1), Some(expected));
                assert_eq!(frame.rgb_at(1, 1), Some(expected));
            }
        }
        Ok(())
    }

    #[test]
    fn ambiguous_limited_wide_gamut_and_hdr_inputs_are_rejected() -> Result<()> {
        let packed = VideoFormat::ARGB_210LE;
        for i in 0..4 {
            let mut properties = srgb().to_vec();
            properties.remove(i);
            assert!(VideoSpec::parse(&input(packed, properties)?).is_err());
            let mut properties = srgb();
            properties[i].flags |= PropertyFlags::DONT_FIXATE;
            assert!(VideoSpec::parse(&input(packed, properties)?).is_err());
        }
        for (i, value) in [
            (0, VideoColorRange::Limited.as_raw()),
            (1, VideoColorMatrix::Unknown.as_raw()),
            (2, VideoTransferFunction::BT2020_10.as_raw()),
            (3, VideoColorPrimaries::BT2020.as_raw()),
        ] {
            let mut properties = srgb();
            properties[i].value = Value::Id(Id(value));
            assert!(VideoSpec::parse(&input(packed, properties)?).is_err());
        }
        for format in [packed, VideoFormat::RGBA] {
            for transfer in [
                VideoTransferFunction::SMPTE2084,
                VideoTransferFunction::ARIB_STD_B67,
            ] {
                let mut properties = srgb();
                properties[2].value = Value::Choice(ChoiceValue::Id(Choice(
                    ChoiceFlags::empty(),
                    ChoiceEnum::None(Id(transfer.as_raw())),
                )));
                assert!(VideoSpec::parse(&input(format, properties)?).is_err());
            }
            for property in [
                property!(Key::VideoTransferFunction, Int, 0),
                property!(
                    Key::VideoTransferFunction,
                    Choice,
                    Enum,
                    Id,
                    VideoTransferFunction::SRGB,
                    VideoTransferFunction::SRGB,
                    VideoTransferFunction::SMPTE2084
                ),
            ] {
                let mut properties = srgb();
                properties[2] = property;
                assert!(VideoSpec::parse(&input(format, properties)?).is_err());
            }
        }
        Ok(())
    }

    #[test]
    fn untagged_input_accepts_only_raw_eight_bit_video() -> Result<()> {
        for (format, expected) in [
            (VideoFormat::BGRx, Some(PixelFormat::Bgrx)),
            (VideoFormat::BGRA, Some(PixelFormat::Bgrx)),
            (VideoFormat::RGBx, Some(PixelFormat::Rgbx)),
            (VideoFormat::RGBA, Some(PixelFormat::Rgbx)),
            (VideoFormat::NV12, None),
            (VideoFormat::RGBA_F16, None),
            (VideoFormat::xRGB_210LE, None),
        ] {
            let param = input(format, [])?;
            assert_eq!(VideoSpec::parse(&param).ok().map(|s| s.format), expected);
        }
        Ok(())
    }

    #[test]
    fn negotiated_rgb_must_be_unambiguous_and_cpu_readable() -> Result<()> {
        let mut unresolved = property!(Key::VideoModifier, Long, 0);
        unresolved.flags |= PropertyFlags::DONT_FIXATE;
        for (extra, valid) in [
            (property!(Key::VideoModifier, Long, 0), true),
            (property!(Key::VideoModifier, Long, 1), false),
            (property!(Key::VideoModifier, Int, 0), false),
            (unresolved, false),
            (
                property!(Key::VideoInterlaceMode, Id, VideoInterlaceMode::Fields),
                false,
            ),
            (property!(Key::VideoViews, Int, 2), false),
            (property!(Key::VideoViews, Long, 0), false),
            (property!(Key::VideoInterlaceMode, Int, 0), false),
            (property!(Key::VideoFormat, Id, VideoFormat::BGRA), false),
            (property!(Key::MediaType, Id, MediaType::Audio), false),
        ] {
            let param = input(VideoFormat::RGBx, [extra])?;
            assert_eq!(VideoSpec::parse(&param).is_ok(), valid);
        }
        Ok(())
    }
}
