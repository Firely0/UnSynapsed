//! Manual per-stream changes are ordinary OS mixer edits. They survive
//! route cleanup and never start, move, or unmute another stream.
use super::*;
use serde_json::Value;
use std::collections::HashSet;

const NORMAL: u32 = 65_536;

#[derive(Clone, Debug, PartialEq, Eq)]
struct Volume {
    order: String,
    values: Vec<u32>,
}

impl Volume {
    fn read(order: &str, volume: &Value) -> Option<Self> {
        // pactl's JSON object order is irrelevant. Its channel map fixes
        // the argument order for set-sink-input-volume.
        let volumes = volume.as_object()?;
        if !(1..=32).contains(&volumes.len()) || order.len() > 1024 {
            return None;
        }
        let mut values = Vec::with_capacity(volumes.len());
        let mut seen = HashSet::new();
        for name in order.split(',').map(str::trim) {
            if name.is_empty()
                || !seen.insert(name)
                || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
            {
                return None;
            }
            let value = volumes.get(name)?.get("value")?.as_u64()?;
            if value > u64::from(NORMAL) {
                return None;
            }
            values.push(value as u32);
        }
        (values.len() == volumes.len()).then(|| Self {
            order: order.to_owned(),
            values,
        })
    }

    fn peak(&self) -> u32 {
        self.values.iter().copied().max().unwrap_or(0)
    }

    fn percent(&self) -> u8 {
        ((self.peak() * 100 + NORMAL / 2) / NORMAL) as u8
    }

    fn scale(&mut self, percent: u8) -> Result<()> {
        ensure!(
            (1..=100).contains(&percent) && self.percent() != percent,
            ADJUST
        );
        let peak = u64::from(self.peak());
        let target = (u64::from(percent) * u64::from(NORMAL) + 50) / 100;
        for value in &mut self.values {
            if peak == 0 {
                // An externally silenced stream has all equal channels.
                *value = target as u32;
            } else if *value != 0 {
                // Preserve balance and every individually silent channel.
                *value = ((u64::from(*value) * target + peak / 2) / peak).max(1) as u32;
            }
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Gain {
    pub muted: bool,
    volume: Option<Volume>,
}

impl Gain {
    pub fn read(muted: bool, order: &str, volume: &Value) -> Self {
        Self {
            muted,
            volume: Volume::read(order, volume),
        }
    }

    pub fn percent(&self) -> Option<u8> {
        self.volume.as_ref().map(Volume::percent)
    }
}

impl Offer {
    fn gain<'a>(&self, list: &'a Listing, sink: &Id) -> Result<&'a Gain> {
        let expected = if self.routed {
            sink
        } else {
            ensure!(
                list.graph.exact(&self.route.original).is_some_and(physical),
                ADJUST
            );
            &self.route.original
        };
        let active = list
            .entries
            .iter()
            .find(|e| e.id == self.route.id && e.sink == expected.index)
            .context(ADJUST)?;
        Ok(&active.gain)
    }
}

impl<M: Mixer> Routes<'_, M> {
    pub(super) fn adjust(
        &self,
        list: &Listing,
        offer: &Offer,
        edit: Edit,
        until: Instant,
    ) -> Result<Listing> {
        // Compare the original raw values and channel order. Rounded slider
        // percentages alone cannot detect a balance change in another mixer.
        ensure!(
            offer.gain.volume.is_some() && offer.gain(list, self.sink)? == &offer.gain,
            ADJUST
        );
        let mut next = offer.gain.clone();
        let action = match edit {
            Edit::Mute(muted) => {
                ensure!(muted != next.muted, ADJUST);
                next.muted = muted;
                Action::Mute(muted)
            }
            Edit::Volume(percent) => {
                let value = next.volume.as_mut().context(ADJUST)?;
                value.scale(percent)?;
                Action::Volume(&value.values)
            }
        };
        let _ = self.mixer.write(until, offer.route.id.index, action);
        let settle = (Instant::now() + Duration::from_millis(400)).min(until);
        while Instant::now() < settle {
            thread::park_timeout(Duration::from_millis(20));
            let fresh = self.list(until)?;
            let actual = offer.gain(&fresh, self.sink)?;
            if *actual == next {
                return Ok(fresh);
            }
            ensure!(*actual == offer.gain, ADJUST);
        }
        bail!(ADJUST)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn scaling_follows_channel_order_preserves_balance_and_never_unmutes_silent_channels() {
        let levels =
            json!({"front-left":{"value":16384},"front-right":{"value":32768},"lfe":{"value":0}});
        let mut v = Volume::read("front-right,front-left,lfe", &levels).unwrap();
        assert_eq!(v.percent(), 50);
        assert_eq!(v.values, [32768, 16384, 0]);
        assert!(v.scale(0).is_err());
        assert!(v.scale(101).is_err());
        assert!(v.scale(50).is_err());
        v.scale(100).unwrap();
        assert_eq!(v.values, [65536, 32768, 0]);
        v.scale(1).unwrap();
        assert_eq!(v.values, [655, 328, 0]);
        v.values.fill(0);
        assert_eq!(v.percent(), 0);
        v.scale(25).unwrap();
        assert_eq!(v.values, [16384; 3]);
    }

    #[test]
    fn ambiguous_channel_order_missing_values_and_boosts_disable_volume() {
        let map = json!({"front-left":{"value":123},"front-right":{"value":65536}});
        for bad in [
            "",
            "front-left",
            "front-left,front-left",
            "front-left,unknown",
            "front-left,,front-right",
        ] {
            assert!(Volume::read(bad, &map).is_none());
        }
        for bad in [
            json!(null),
            json!(65537),
            json!(-1),
            json!("200"),
            json!(1.5),
        ] {
            assert_eq!(
                Gain::read(false, "mono", &json!({"mono":{"value":bad}})).percent(),
                None
            );
        }
    }
}
