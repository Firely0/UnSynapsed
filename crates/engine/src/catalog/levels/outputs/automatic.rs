//! Opt-in system audio routing. Preferences keep hashes and display labels, never raw OS device paths.
//! An unknown receiver state is not a disconnect; never skip it for a fallback.
use super::{Key, List, Output};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const MAX_RULES: usize = 16;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub key: Key,
    pub label: String,
    pub pid: Option<u16>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub hs80: bool,
}
fn is_false(value: &bool) -> bool {
    !*value
}
impl From<&Output> for Entry {
    fn from(output: &Output) -> Self {
        Self {
            key: output.key,
            label: output.label.clone(),
            pid: output.pid,
            hs80: false,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Rules {
    pub enabled: bool,
    pub order: Vec<Entry>,
}
impl Rules {
    pub fn valid(&self) -> bool {
        self.order.len() <= MAX_RULES
            && self.order.iter().enumerate().all(|(i, e)| {
                e.key != [0; 32]
                    && (!e.hs80 || e.pid.is_none())
                    && !e.label.is_empty()
                    && e.label.chars().count() <= 180
                    && !e.label.chars().any(char::is_control)
                    && !self.order[..i].iter().any(|old| old.key == e.key)
            })
    }
    pub fn active(&self) -> bool {
        self.enabled && !self.order.is_empty() && self.valid()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub playback: Rules,
    pub capture: Rules,
    pub gaming_playback: Rules,
    pub gaming_capture: Rules,
    /// Absent in older preferences: preserve the per-direction opt-in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gaming_enabled: Option<bool>,
    pub keep_after_gaming: bool,
}
impl Settings {
    pub fn gaming_enabled(&self) -> bool {
        self.gaming_enabled
            .unwrap_or(self.gaming_playback.enabled || self.gaming_capture.enabled)
    }

    /// Keep the stored priority lists intact when the master switch is off.
    pub fn gaming_rules(&self) -> [&Rules; 2] {
        static DISABLED: Rules = Rules {
            enabled: false,
            order: Vec::new(),
        };
        if self.gaming_enabled() {
            [&self.gaming_playback, &self.gaming_capture]
        } else {
            [&DISABLED, &DISABLED]
        }
    }

    pub fn valid(&self) -> bool {
        [
            (&self.playback, &self.gaming_playback),
            (&self.capture, &self.gaming_capture),
        ]
        .into_iter()
        .all(|(normal, gaming)| {
            // The Gaming Mode card selects from the normal list, preserving
            // both the order and the original receiver identity.
            let mut normal_entries = normal.order.iter();
            normal.valid()
                && gaming.valid()
                && gaming
                    .order
                    .iter()
                    .all(|entry| normal_entries.any(|n| n == entry))
        })
    }

    pub fn empty(&self) -> bool {
        self == &Self::default()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Availability {
    Ready,
    Offline,
    Unknown,
}

pub type Headsets = BTreeMap<Key, Availability>;

#[cfg(windows)]
pub(in crate::catalog) type HeadsetAdapters = Vec<(String, Option<[u8; 16]>)>;

#[cfg(windows)]
pub(in crate::catalog) fn hs80_adapter(id: &str) -> bool {
    super::hs80::adapter(id)
}

pub fn availability(
    entry: &Entry,
    list: &List,
    presence: impl Fn(u16) -> Option<bool>,
    headsets: &Headsets,
) -> Availability {
    let Some(output) = list.available.iter().find(|o| o.key == entry.key) else {
        return Availability::Offline;
    };
    if entry.pid != output.pid {
        return Availability::Unknown;
    }
    if let Some(status) = headsets.get(&entry.key) {
        return *status;
    }
    if entry.hs80 {
        return Availability::Unknown;
    }
    if let Some(pid) = output.pid
        && crate::catalog::audio_presence::supported(pid)
    {
        match presence(pid) {
            Some(true) => Availability::Ready,
            Some(false) => Availability::Offline,
            None => Availability::Unknown,
        }
    } else {
        Availability::Ready
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Selection {
    pub active: Key,
    pub target: Key,
    pub pid: Option<u16>,
}

/// One independent state machine per direction. Two identical observations
/// are required before changing a default. Manual changes win until the
/// highest eligible rule changes or the user explicitly re-arms the feature.
#[derive(Default)]
pub struct Policy {
    last_active: Option<Key>,
    last_target: Option<Key>,
    paused: bool,
    pending: Option<Selection>,
    hold_next: bool,
}
impl Policy {
    pub fn paused(&self) -> bool {
        self.paused
    }

    pub fn interrupted(&mut self) {
        self.pending = None;
    }

    pub fn failed(&mut self) {
        self.paused = true;
        self.pending = None;
    }

    pub fn confirmed(&mut self, active: Key) {
        self.last_active = Some(active);
        self.pending = None;
    }

    pub fn observe(
        &mut self,
        rules: &Rules,
        list: &List,
        presence: impl Fn(u16) -> Option<bool>,
        headsets: &Headsets,
    ) -> Option<Selection> {
        if !rules.active() {
            *self = Self::default();
            return None;
        }
        let mut candidate = None;
        for entry in &rules.order {
            match availability(entry, list, &presence, headsets) {
                Availability::Ready => {
                    candidate = Some(entry);
                    break;
                }
                Availability::Offline => {}
                Availability::Unknown => {
                    self.interrupted();
                    return None;
                }
            }
        }
        let target = candidate.map(|e| e.key);
        if self.hold_next {
            self.hold_next = false;
            self.last_target = target;
            self.last_active = Some(list.active);
            self.paused = true;
            return None;
        }
        if self.last_target != target {
            self.paused = false;
            self.pending = None;
        } else if let Some(previous) = self.last_active
            && previous != list.active
            && Some(list.active) != target
            && list.available.iter().any(|e| e.key == previous)
        {
            self.paused = true;
        }
        self.last_target = target;
        self.last_active = Some(list.active);
        let Some(entry) = candidate else {
            self.interrupted();
            return None;
        };
        if self.paused || list.active == entry.key {
            self.interrupted();
            return None;
        }
        let next = Selection {
            active: list.active,
            target: entry.key,
            pid: entry.pid,
        };
        if self.pending == Some(next) {
            self.pending = None;
            Some(next)
        } else {
            self.pending = Some(next);
            None
        }
    }
}

mod gaming;
pub use gaming::{ModePolicy, ModeRules};

#[cfg(test)]
mod tests {
    use super::*;

    const RECEIVER: u16 = 0x568;
    fn output(n: u8, pid: Option<u16>) -> Output {
        Output {
            key: [n; 32],
            label: format!("Device {n}"),
            pid,
            blade: None,
        }
    }
    fn list(active: u8) -> List {
        List {
            active: [active; 32],
            available: vec![output(1, None), output(2, Some(RECEIVER)), output(3, None)],
        }
    }
    fn rules() -> Rules {
        Rules {
            enabled: true,
            order: vec![
                Entry::from(&output(2, Some(RECEIVER))),
                Entry::from(&output(1, None)),
            ],
        }
    }
    #[test]
    fn gaming_audio_master_round_trips_without_changing_normal_rules() {
        let mut settings = Settings::default();
        assert!(!settings.gaming_enabled());
        settings.playback = rules();
        settings.capture = rules();
        settings.gaming_capture = rules();
        let old = serde_json::to_string(&settings).unwrap();
        assert!(!old.contains("gaming_enabled"));
        let mut decoded: Settings = serde_json::from_str(&old).unwrap();
        assert!(decoded.gaming_enabled());

        decoded.gaming_enabled = Some(false);
        let saved = serde_json::to_string(&decoded).unwrap();
        let mut decoded: Settings = serde_json::from_str(&saved).unwrap();
        assert!(!decoded.gaming_enabled());
        assert_eq!(decoded.playback, settings.playback);
        assert_eq!(decoded.gaming_capture, settings.gaming_capture);
        assert!(decoded.gaming_rules().iter().all(|rules| !rules.active()));
        decoded.gaming_enabled = Some(true);
        assert!(decoded.gaming_rules()[1].active());
    }

    #[test]
    fn receiver_unknown_never_switches_and_offline_falls_back() {
        let mut p = Policy::default();
        let rules = rules();
        let l = list(2);
        assert_eq!(p.observe(&rules, &l, |_| None, &Headsets::new()), None);
        assert_eq!(p.observe(&rules, &l, |_| None, &Headsets::new()), None);
        assert_eq!(
            p.observe(&rules, &l, |_| Some(false), &Headsets::new()),
            None
        );
        assert_eq!(
            p.observe(&rules, &l, |_| Some(false), &Headsets::new())
                .unwrap()
                .target,
            [1; 32]
        );
    }
    #[test]
    fn power_on_and_manual_override_are_independent() {
        let mut p = Policy::default();
        let rules = rules();
        assert!(
            p.observe(&rules, &list(1), |_| Some(true), &Headsets::new())
                .is_none()
        );
        assert_eq!(
            p.observe(&rules, &list(1), |_| Some(true), &Headsets::new())
                .unwrap()
                .target,
            [2; 32]
        );
        p.confirmed([2; 32]);
        assert!(
            p.observe(&rules, &list(3), |_| Some(true), &Headsets::new())
                .is_none()
        );
        assert!(p.paused());
        assert!(
            p.observe(&rules, &list(3), |_| Some(true), &Headsets::new())
                .is_none()
        );
        assert!(
            p.observe(&rules, &list(3), |_| Some(false), &Headsets::new())
                .is_none()
        );
        assert_eq!(
            p.observe(&rules, &list(3), |_| Some(false), &Headsets::new())
                .unwrap()
                .target,
            [1; 32]
        );
    }
    #[test]
    fn generic_endpoint_requires_exact_identity_and_two_samples() {
        let mut p = Policy::default();
        let r = Rules {
            enabled: true,
            order: vec![Entry::from(&output(3, None))],
        };
        let mut l = list(1);
        assert!(p.observe(&r, &l, |_| panic!(), &Headsets::new()).is_none());
        p.interrupted();
        assert!(p.observe(&r, &l, |_| panic!(), &Headsets::new()).is_none());
        assert!(p.observe(&r, &l, |_| panic!(), &Headsets::new()).is_some());
        p.confirmed([3; 32]);
        l.available.pop();
        assert!(p.observe(&r, &l, |_| panic!(), &Headsets::new()).is_none());
        l.available.push(output(3, Some(RECEIVER)));
        assert_eq!(
            availability(&r.order[0], &l, |_| panic!(), &Headsets::new()),
            Availability::Unknown
        );
    }
    #[test]
    fn hs80_automatic_status_precedes_windows_endpoint_availability() {
        let mut rule = Entry::from(&output(2, None));
        rule.hs80 = true;
        let mut list = list(2);
        list.available[1].pid = None;
        let rules = Rules {
            enabled: true,
            order: vec![rule.clone(), Entry::from(&output(1, None))],
        };
        let mut p = Policy::default();
        let mut headsets = Headsets::new();
        assert_eq!(
            availability(&rule, &list, |_| panic!(), &headsets),
            Availability::Unknown
        );
        headsets.insert(rule.key, Availability::Offline);
        assert!(p.observe(&rules, &list, |_| panic!(), &headsets).is_none());
        assert_eq!(
            p.observe(&rules, &list, |_| panic!(), &headsets)
                .unwrap()
                .target,
            [1; 32]
        );
        p.confirmed([1; 32]);
        list.active = [1; 32];
        headsets.insert(rule.key, Availability::Ready);
        assert!(p.observe(&rules, &list, |_| panic!(), &headsets).is_none());
        assert_eq!(
            p.observe(&rules, &list, |_| panic!(), &headsets)
                .unwrap()
                .target,
            [2; 32]
        );
        headsets.clear();
        // Windows keeping the endpoint active must not imply headset connected.
        assert!(p.observe(&rules, &list, |_| panic!(), &headsets).is_none());
    }

    #[test]
    fn gaming_rules_cannot_introduce_new_or_reordered_endpoints() {
        let mut settings = Settings {
            playback: rules(),
            gaming_playback: rules(),
            ..Default::default()
        };
        assert!(settings.valid());
        settings.gaming_playback.order.reverse();
        assert!(!settings.valid());
        settings.gaming_playback.order.remove(0);
        assert!(settings.valid());
        settings.gaming_playback.order[0].pid = None;
        assert!(!settings.valid());
        settings.gaming_playback.order.clear();
        assert!(settings.valid());
    }

    #[test]
    fn disabled_and_duplicate_rules_cannot_route() {
        let mut r = rules();
        r.enabled = false;
        assert!(
            Policy::default()
                .observe(&r, &list(3), |_| panic!(), &Headsets::new())
                .is_none()
        );
        r.enabled = true;
        r.order.push(r.order[0].clone());
        assert!(!r.active());
        assert!(
            Policy::default()
                .observe(&r, &list(3), |_| panic!(), &Headsets::new())
                .is_none()
        );
    }
}
