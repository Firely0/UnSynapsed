//! Camera presets keep positions, not the driver ranges that authorized an
//! edit. Zoom is expressed in hundredths, pan and tilt in arcseconds.
use super::{Dial, Property, Unit};
use crate::product::{Preference, Preferences};
use serde::{Deserialize, Serialize};

pub const KEY: &str = "Camera\u{1f}Pan & Tilt\u{1f}View presets";
pub const AXES: [Property; 3] = [Property::Zoom, Property::Pan, Property::Tilt];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Framing {
    pub axes: [Dial; 3],
    /// Zero means a raw reading. There is no hardware slot number.
    pub preset: u8,
}
impl Framing {
    pub fn draft(pid: u16) -> Option<Self> {
        let (turn, max, step) = match pid {
            0xe08 | 0xe0a => (10, 400, 10),
            0xe0b => (20, 400, 10),
            0xe0c => (20, 140, 1),
            _ => return None,
        };
        let angle = Dial {
            min: -turn,
            max: turn,
            step: 1,
            value: 0,
            unit: Unit::Degrees,
            auto: None,
        };
        Some(Self {
            axes: [
                Dial {
                    min: 100,
                    max,
                    step,
                    value: 100,
                    auto: None,
                    unit: Unit::Native,
                },
                angle,
                angle,
            ],
            preset: 0,
        })
    }
    pub fn valid(self, pid: u16) -> bool {
        Self::draft(pid).is_some() && self.preset <= 5 && self.parts().all(|(p, d)| d.valid(p))
    }
    pub fn parts(self) -> impl Iterator<Item = (Property, Dial)> {
        AXES.into_iter().zip(self.axes)
    }
    pub fn same_range(self, other: Self) -> bool {
        self.axes
            .into_iter()
            .zip(other.axes)
            .all(|(a, b)| a.same_range(b))
    }
    pub fn label(self) -> String {
        let [z, x, y] = self.axes;
        let ratio = if z.min == 100 {
            format!("{:.2}×", f64::from(z.value) / 100.)
        } else {
            z.label()
        };
        format!("{ratio}  ·  {}  ·  {}", x.label(), y.label())
    }
    pub fn center(&mut self) {
        for d in &mut self.axes[1..] {
            if d.accepts(0) {
                d.value = 0;
            }
        }
    }
    fn position(self) -> [i32; 3] {
        self.axes.map(|d| match d.unit {
            Unit::Degrees => d.value.saturating_mul(3600),
            _ => d.value,
        })
    }
    fn at(mut self, values: [i32; 3]) -> Option<Self> {
        for (d, v) in self.axes.iter_mut().zip(values) {
            let scale = if d.unit == Unit::Degrees { 3600 } else { 1 };
            if v % scale != 0 || !d.accepts(v / scale) {
                return None;
            }
            d.value = v / scale;
        }
        Some(self)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct Views {
    selected: u8,
    slots: [Option<[i32; 3]>; 5],
}
impl Views {
    pub fn validate(self, pid: u16) -> bool {
        Framing::draft(pid).is_some()
            && self.selected <= 5
            && self.slots.iter().flatten().all(Self::valid_position)
    }
    pub(super) fn valid_position([z, x, y]: &[i32; 3]) -> bool {
        (0..=2_000_000).contains(z)
            && (-1_296_000..=1_296_000).contains(x)
            && (-1_296_000..=1_296_000).contains(y)
    }
    /// The editor may suggest a centered value for an empty slot. A
    /// shortcut can only use positions explicitly saved in the profile.
    pub fn saved(self, slot: u8) -> Option<[i32; 3]> {
        *self.slots.get(usize::from(slot.checked_sub(1)?))?
    }
    pub fn saved_selection(self) -> Option<u8> {
        self.saved(self.selected).map(|_| self.selected)
    }
    pub fn get(pid: u16, prefs: Option<&Preferences>) -> Self {
        match prefs.and_then(|p| p.get(KEY)) {
            Some(Preference::CameraViews(bank)) if bank.validate(pid) => **bank,
            _ => Self::default(),
        }
    }
    pub fn save(pid: u16, prefs: &mut Preferences, view: Framing) {
        if !view.valid(pid) {
            return;
        }
        let mut bank = Self::get(pid, Some(prefs));
        bank.selected = if view.preset == 0 {
            bank.selected.max(1)
        } else {
            view.preset
        };
        bank.slots[usize::from(bank.selected - 1)] = Some(view.position());
        prefs.insert(KEY.into(), Preference::CameraViews(Box::new(bank)));
    }
    pub fn recall(self, mut view: Framing, slot: u8) -> Option<Framing> {
        let stored = self.slots.get(usize::from(slot.checked_sub(1)?))?;
        if let Some(values) = stored {
            view = view.at(*values)?;
        } else {
            view.axes[0].value = view.axes[0].min;
            view.center();
        }
        view.preset = slot;
        Some(view)
    }
    pub fn selected(self, view: Framing) -> u8 {
        if view.preset != 0 {
            return view.preset;
        }
        let mut matches =
            (1u8..=5).filter(|i| self.slots[usize::from(*i - 1)] == Some(view.position()));
        if matches.clone().any(|i| i == self.selected) {
            return self.selected;
        }
        matches.next().unwrap_or(0)
    }
    pub fn active(self, view: Framing) -> Option<Framing> {
        self.recall(view, self.selected)
    }
    pub fn destination(self, view: Framing) -> u8 {
        let i = self.selected(view);
        if i > 0 {
            return i;
        }
        self.selected.max(1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn five_distinct_presets_survive_save_and_scale_across_backends() {
        for pid in [0xe08, 0xe0a, 0xe0b, 0xe0c] {
            let base = Framing::draft(pid).unwrap();
            let mut prefs = Preferences::new();
            for i in 1..=5 {
                let mut v = base;
                v.preset = i;
                v.axes[0].value += i32::from(i) * v.axes[0].step;
                v.axes[1].value = i32::from(i);
                v.axes[2].value = -i32::from(i);
                Views::save(pid, &mut prefs, v);
            }
            let wire = serde_json::to_vec(&prefs).unwrap();
            let bank = Views::get(pid, Some(&serde_json::from_slice(&wire).unwrap()));
            assert_eq!(bank.active(base).unwrap().preset, 5);
            let mut linux = base;
            for d in &mut linux.axes[1..] {
                d.unit = Unit::ArcSeconds;
                d.min *= 3600;
                d.max *= 3600;
                d.step = 3600;
            }
            for i in 1..=5 {
                let v = bank.recall(linux, i).unwrap();
                assert_eq!(v.axes[1].value, i32::from(i) * 3600);
                assert_eq!(v.axes[2].value, -i32::from(i) * 3600);
                assert_eq!(v.position(), bank.recall(base, i).unwrap().position());
            }
            linux.axes[1].step = 7200;
            assert!(bank.recall(linux, 1).is_none());
            assert!(bank.recall(linux, 0).is_none());
            assert!(bank.recall(base, 6).is_none());
        }
    }
}
