//! Canvas geometry shared by Studio's Move tool and the live sampler.
use super::{BTreeMap, Output, Result, ensure};

pub type Extents = BTreeMap<Output, [u16; 2]>;
const RADIUS: i16 = 1000;
pub const SPAN: u16 = 2 * RADIUS as u16;

/// Give layouts a common long edge, preserving their measured aspect.
/// The legacy default for a row of up to four devices remains unchanged.
pub fn default_extent(layout: [u16; 2], count: usize) -> [u16; 2] {
    let columns = count.clamp(1, 4);
    let rows = count.div_ceil(columns);
    let span = usize::from(SPAN) / columns.max(rows);
    let longer = usize::from(layout[0].max(layout[1]).max(1));
    layout.map(|n| (usize::from(n) * span / longer).max(1) as u16)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Placement {
    pub center: [i16; 2],
    pub extent: [u16; 2],
}
impl Placement {
    /// Rectangle edges are half-open. The right/bottom half owns the odd
    /// pixel, matching View::arrange_sized's integer projection exactly.
    pub fn constrained(mut self) -> Self {
        for (center, n) in self.center.iter_mut().zip(&mut self.extent) {
            *n = (*n).clamp(1, SPAN);
            let half = *n as i16 / 2;
            *center = (*center).clamp(half - RADIUS, RADIUS - (*n as i16 - half));
        }
        self
    }
    pub(super) fn valid(self) -> bool {
        self == self.constrained()
    }
}

pub(in crate::studio) fn validate_arrangement(
    positions: &BTreeMap<Output, [i16; 2]>,
    sizes: &Extents,
) -> Result<()> {
    // One position per resized device. This also caps the *union* at 512,
    // rather than allowing another 512 unpositioned rectangles on import.
    ensure!(
        positions.len() <= 512
            && sizes.len() <= positions.len()
            && positions
                .values()
                .flatten()
                .all(|n| (-RADIUS..=RADIUS).contains(n))
            && sizes.iter().all(|(id, &extent)| {
                positions
                    .get(id)
                    .is_some_and(|&center| Placement { center, extent }.valid())
            }),
        "Invalid Studio device position"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::studio::Timeline;

    #[test]
    fn resize_does_not_reshape_old_scenes_or_send_other_devices_to_an_output() -> Result<()> {
        let mut scene = Timeline::default();
        scene.positions.insert(Output::Mouse, [1000, -1000]);
        let legacy = serde_json::to_string(&scene)?;
        assert!(!legacy.contains("extents"));
        let mut round: Timeline = serde_json::from_str(&legacy)?;
        round.validate()?;
        assert_eq!(scene, round);
        round.positions.insert(Output::Dock, [400, 100]);
        round.extents.insert(Output::Dock, [1200, 209]);
        round.validate()?;
        let saved: Timeline = serde_json::from_slice(&serde_json::to_vec(&round)?)?;
        assert_eq!(saved, round);
        assert_eq!(*saved.selected(Output::Mouse), scene);
        assert_eq!(
            saved.selected(Output::Dock).extents[&Output::Dock],
            [1200, 209]
        );
        Ok(())
    }

    #[test]
    fn saved_controls_are_inert_bounded_and_do_not_admit_permissions() -> Result<()> {
        use super::super::{Preset, Rate, Tuning};
        let mut t = Timeline::default();
        let original = serde_json::to_value(&t)?;
        assert!(original.get("ambient").is_none());
        t.ambient = Some(Preset {
            region: [5, 21, 51, 75],
            rate: Rate::FIVE,
            spatial: true,
            tuning: Tuning::default(),
            overlay: Some((crate::studio::Blend::Multiply, 45)),
        });
        t.validate()?;
        let saved = serde_json::to_value(&t)?;
        let mut untrusted = saved.clone();
        for key in ["permission", "restore_token", "monitor", "quick"] {
            untrusted["ambient"][key] = serde_json::json!("unknown");
            assert!(serde_json::from_value::<Timeline>(untrusted.clone()).is_err());
            untrusted = saved.clone();
        }
        for (key, value) in [
            ("region", serde_json::json!([50, 5, 50, 100])),
            ("overlay", serde_json::json!(["Normal", 101])),
        ] {
            untrusted["ambient"][key] = value;
            assert!(
                serde_json::from_value::<Timeline>(untrusted.clone())?
                    .validate()
                    .is_err()
            );
            untrusted = saved.clone();
        }
        untrusted["ambient"]["tuning"]["gamma"] = serde_json::json!(0);
        assert!(
            serde_json::from_value::<Timeline>(untrusted)?
                .validate()
                .is_err()
        );
        t.ambient = None;
        assert_eq!(serde_json::to_value(&t)?, original);
        Ok(())
    }

    #[test]
    fn checked_bounds_share_a_single_output_limit_and_handle_odd_extents() {
        let id = Output::Product(0x78);
        let mut t = Timeline::default();
        t.extents.insert(id, [1, 1]);
        assert!(t.validate().is_err());
        t.positions.insert(id, [0, 0]);
        for bad in [[0, 1], [1, 0], [2001, 1], [65535, 65535]] {
            t.extents.insert(id, bad);
            assert!(t.validate().is_err());
        }
        t.extents.insert(id, [3, 2000]);
        t.positions.insert(id, [999, 0]);
        assert!(t.validate().is_err());
        t.positions.insert(id, [998, 0]);
        assert!(t.validate().is_ok());
        t.positions
            .extend((0..513).map(|n| (Output::Product(n), [0, 0])));
        assert!(t.validate().is_err());
        assert_eq!(
            Placement {
                center: [i16::MIN, i16::MAX],
                extent: [0, 65535]
            }
            .constrained(),
            Placement {
                center: [-1000, 0],
                extent: [1, 2000]
            }
        );
        assert_eq!(default_extent([4096, 2048], 2), [1000, 500]);
        assert_eq!(default_extent([6, 4096], 512), [1, 15]);
    }
}
