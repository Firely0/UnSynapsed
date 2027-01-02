//! A temporary gaming override of the normal audio priority policy.
//! Never restore an unknown or externally changed default.
use super::super::routing::{AutomaticChange, Change};
use super::*;

pub struct ModeRules<'a> {
    pub normal: &'a Rules,
    pub gaming: &'a Rules,
    pub keep: bool,
    pub active: Option<bool>,
}

impl ModeRules<'_> {
    /// Only the list currently allowed to change the system default can
    /// request receiver checks. An unreadable mode is not normal mode.
    pub fn effective_order(&self) -> &[Entry] {
        let rules = match (self.gaming.active(), self.active) {
            (true, Some(true)) => self.gaming,
            (true, None) => return &[],
            _ => self.normal,
        };
        if rules.active() { &rules.order } else { &[] }
    }

    fn previous_default(&self, list: &List, headsets: &Headsets) -> Option<Entry> {
        let output = list.available.iter().find(|e| e.key == list.active)?;
        let mut entry = Entry::from(output);
        entry.hs80 = headsets.contains_key(&entry.key);
        if let Some(saved) = self.normal.order.iter().find(|e| e.key == entry.key) {
            // Adapter discovery can fail while the OS still lists the endpoint.
            // Never downgrade a saved receiver to an ordinary device, or use
            // a stale product ID to request a link check for another adapter.
            if (saved.pid.is_some() || saved.hs80) && saved.pid != entry.pid {
                return None;
            }
            entry.hs80 |= saved.hs80;
        }
        Some(entry)
    }
}

#[derive(Default)]
pub struct ModePolicy {
    normal: Policy,
    gaming: Policy,
    run: Option<Session>,
    // Only a confirmed gaming default may be held after leaving the game.
    keeping: Option<Entry>,
    writing: Option<Write>,
    previous_switch: Option<Change>,
}
#[derive(Clone, Copy)]
enum Write {
    Normal,
    Gaming,
    Restore,
}
struct Session {
    previous: Option<Entry>,
    owned: Option<Key>,
    manual: bool,
    restore: Option<Selection>,
}

impl ModePolicy {
    pub fn in_session(&self) -> bool {
        self.run.is_some()
    }

    /// A verified return to the pre-game default can also need a link
    /// sample. Do not check that link all through the game or on Keep.
    pub fn restore_pid(&self, rules: &ModeRules<'_>) -> Option<u16> {
        let run = self.run.as_ref()?;
        if rules.keep || rules.active != Some(false) || run.manual || run.owned.is_none() {
            return None;
        }
        run.previous.as_ref()?.pid
    }

    pub fn paused(&self, gaming: bool) -> bool {
        if gaming {
            self.gaming.paused()
        } else {
            self.normal.paused()
        }
    }

    pub fn keeping(&self) -> bool {
        self.keeping.is_some()
    }

    /// A confirmed new gaming mode takes precedence over an earlier Keep.
    /// Reset that hold even if the game ends before the next device scan.
    pub fn begin_gaming(&mut self) {
        if self.keeping.take().is_some() {
            self.normal = Policy::default();
        }
    }

    pub fn rearm(&mut self, gaming: bool) {
        self.keeping = None;
        if gaming {
            self.gaming = Policy::default();
        } else {
            self.normal = Policy::default();
        }
    }

    /// Forget ownership immediately on opt-out, even when the user turns
    /// gaming back on before the next OS device scan.
    pub fn disable_gaming(&mut self) {
        self.keeping = None;
        if self.run.is_some() {
            self.finish(true);
        }
    }

    pub fn interrupted(&mut self) {
        self.normal.interrupted();
        self.gaming.interrupted();
        if let Some(run) = &mut self.run {
            run.restore = None;
        }
    }

    fn finish(&mut self, hold: bool) {
        self.run = None;
        self.keeping = None;
        self.gaming = Policy::default();
        self.normal = Policy {
            hold_next: hold,
            ..Policy::default()
        };
    }

    /// An OS rescan can finish before a second wireless link sample.
    /// Keep the first observation without treating this as a failed write.
    pub fn await_fresh_link(&mut self, decision: Selection) {
        match self.writing.take() {
            Some(Write::Normal) => self.normal.pending = Some(decision),
            Some(Write::Gaming) => self.gaming.pending = Some(decision),
            Some(Write::Restore) | None => {}
        }
    }

    pub fn prepare(&self, next: Selection, list: &List, headsets: &Headsets) -> AutomaticChange {
        let mut request = AutomaticChange::new(next, list, headsets);
        if let Some(previous) = self.previous_switch.filter(|c| c.current == next.active) {
            request.roles = previous.roles;
        }
        request
    }

    pub fn confirmed(&mut self, change: Change) {
        let active = change.current;
        self.previous_switch = Some(change);
        match self.writing.take() {
            Some(Write::Gaming) => {
                self.gaming.confirmed(active);
                if let Some(run) = &mut self.run {
                    run.owned = Some(active);
                }
            }
            // A verified game exit hands control back to Audio devices.
            // Only a manual veto or an ambiguous write should pause it.
            Some(Write::Restore) => self.finish(false),
            Some(Write::Normal) => self.normal.confirmed(active),
            None => {}
        }
    }

    pub fn failed(&mut self) {
        match self.writing.take() {
            Some(Write::Gaming) => {
                self.gaming.failed();
                // An ambiguous write must never authorize a later restore.
                if let Some(run) = &mut self.run {
                    run.manual = true;
                }
            }
            Some(Write::Restore) => self.finish(true),
            Some(Write::Normal) => self.normal.failed(),
            None => {}
        }
    }

    pub fn observe(
        &mut self,
        rules: &ModeRules<'_>,
        list: &List,
        presence: impl Fn(u16) -> Option<bool>,
        headsets: &Headsets,
    ) -> Option<Selection> {
        if self.writing.is_some() {
            return None;
        }
        // Adapter discovery can identify the original default after gaming
        // starts. Remember the receiver for this session across endpoint
        // gaps, but always require a current link reading for a restore.
        if let Some(previous) = self.run.as_mut().and_then(|run| run.previous.as_mut()) {
            previous.hs80 |= headsets.contains_key(&previous.key);
        }
        if self
            .previous_switch
            .is_some_and(|c| c.current != list.active)
        {
            self.previous_switch = None;
            if let Some(run) = &mut self.run
                && let Some(owned) = run.owned.take()
            {
                // A different default ends ownership even on unplug. Only
                // our own confirmed switch can reclaim a reconnected endpoint.
                // A change while the old endpoint is present is a manual veto.
                run.manual |= list.available.iter().any(|e| e.key == owned);
            }
        }
        if !rules.gaming.active() {
            self.keeping = None;
            if self.run.is_some() {
                self.finish(true);
            }
        } else {
            match rules.active {
                None => {
                    self.interrupted();
                    return None;
                }
                Some(true) => {
                    // Each new gaming session gets fresh ownership. A
                    // previously kept endpoint is only the current default.
                    self.begin_gaming();
                    let run = self.run.get_or_insert_with(|| Session {
                        previous: rules.previous_default(list, headsets),
                        owned: None,
                        manual: false,
                        restore: None,
                    });
                    run.restore = None;
                    let next = self
                        .gaming
                        .observe(rules.gaming, list, &presence, headsets)?;
                    self.writing = Some(Write::Gaming);
                    return Some(next);
                }
                Some(false) => {
                    if let Some(run) = &mut self.run {
                        if run.manual || self.gaming.paused() {
                            self.finish(true);
                            return None;
                        }
                        if rules.keep {
                            let kept = if run.owned == Some(list.active) && rules.normal.active() {
                                rules
                                    .gaming
                                    .order
                                    .iter()
                                    .find(|entry| {
                                        entry.key == list.active
                                            && rules.normal.order.contains(entry)
                                            && availability(entry, list, &presence, headsets)
                                                != Availability::Offline
                                    })
                                    .cloned()
                            } else {
                                None
                            };
                            self.finish(false);
                            self.keeping = kept;
                            return None;
                        }
                        if run.owned != Some(list.active) {
                            // Nothing was switched, or a disconnected device
                            // relinquished ownership. Do not restore a stale
                            // default; let the normal priority list resume.
                            self.finish(false);
                            return None;
                        }
                        let Some(previous) = &run.previous else {
                            self.finish(false);
                            return None;
                        };
                        if previous.key == list.active {
                            self.finish(false);
                            return None;
                        }
                        // Do not query or wait indefinitely for a previously
                        // active HS80 that the user never opted into monitoring.
                        if previous.hs80
                            && headsets.get(&previous.key) != Some(&Availability::Ready)
                            && !(rules.normal.active()
                                && rules
                                    .normal
                                    .order
                                    .iter()
                                    .any(|e| e.hs80 && e.key == previous.key))
                        {
                            self.finish(false);
                            return None;
                        }
                        match availability(previous, list, &presence, headsets) {
                            Availability::Unknown => {
                                run.restore = None;
                                return None;
                            }
                            Availability::Offline => {
                                self.finish(false);
                                return None;
                            }
                            Availability::Ready => {}
                        }
                        let next = Selection {
                            active: list.active,
                            target: previous.key,
                            pid: previous.pid,
                        };
                        if run.restore != Some(next) {
                            run.restore = Some(next);
                            return None;
                        }
                        self.writing = Some(Write::Restore);
                        return Some(next);
                    }
                }
            }
        }
        if let Some(kept) = &self.keeping {
            // Ignore unrelated priority changes while the same endpoint is
            // still selected. Unknown availability is not a disconnection.
            if rules.keep
                && rules.normal.active()
                && rules.normal.order.contains(kept)
                && list.active == kept.key
                && availability(kept, list, &presence, headsets) != Availability::Offline
            {
                return None;
            }
            // A changed default or verified disconnection releases the hold.
            // Start with fresh observations so this change is not interpreted
            // as a manual veto against the normal priority policy.
            self.keeping = None;
            self.normal = Policy::default();
        }
        let next = self
            .normal
            .observe(rules.normal, list, presence, headsets)?;
        self.writing = Some(Write::Normal);
        Some(next)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use super::super::super::routing::Roles;

    fn switched(current: Key) -> Change {
        Change {
            old: if current == [2; 32] { [1; 32] } else { [2; 32] },
            current,
            roles: Roles::PrimaryOnly,
        }
    }

    fn list(active: u8) -> List {
        List {
            active: [active; 32],
            available: (1..=3)
                .map(|n| Output {
                    key: [n; 32],
                    label: format!("Device {n}"),
                    pid: None,
                    blade: None,
                })
                .collect(),
        }
    }

    fn rules(n: usize) -> Rules {
        Rules {
            enabled: true,
            order: vec![Entry::from(&list(1).available[n - 1])],
        }
    }

    #[test]
    fn inactive_rules_and_ignored_restore_targets_do_not_request_receiver_reads() {
        let mut normal = rules(1);
        normal.enabled = false;
        let gaming = rules(2);
        let mut mode = ModeRules {
            normal: &normal,
            gaming: &gaming,
            keep: false,
            active: None,
        };
        let mut policy = ModePolicy::default();
        let mut audio = list(1);
        audio.available[0].pid = Some(0x568);
        assert!(mode.effective_order().is_empty());
        mode.active = Some(false);
        assert!(mode.effective_order().is_empty());
        mode.active = Some(true);
        assert_eq!(mode.effective_order(), gaming.order);
        let mut scan = || policy.observe(&mode, &audio, |_| Some(true), &Headsets::new());
        assert!(scan().is_none());
        let target = scan().unwrap().target;
        policy.confirmed(switched(target));
        assert_eq!(policy.restore_pid(&mode), None);
        mode.active = Some(false);
        assert_eq!(policy.restore_pid(&mode), Some(0x568));
        mode.keep = true;
        assert_eq!(policy.restore_pid(&mode), None);
    }

    #[test]
    fn gaming_audio_restores_only_owned_default() {
        let normal = rules(1);
        let gaming = rules(2);
        let mut mode = ModeRules {
            normal: &normal,
            gaming: &gaming,
            keep: false,
            active: Some(true),
        };
        let mut p = ModePolicy::default();
        let h = Headsets::new();
        assert!(p.observe(&mode, &list(1), |_| None, &h).is_none());
        assert_eq!(
            p.observe(&mode, &list(1), |_| None, &h).unwrap().target,
            [2; 32]
        );
        p.confirmed(switched([2; 32]));
        mode.active = None;
        assert!(p.observe(&mode, &list(2), |_| None, &h).is_none());
        mode.active = Some(false);
        assert!(p.observe(&mode, &list(2), |_| None, &h).is_none());
        let restore = p.observe(&mode, &list(2), |_| None, &h).unwrap();
        assert_eq!(restore.target, [1; 32]);
        assert_eq!(p.prepare(restore, &list(2), &h).roles, Roles::PrimaryOnly);
        p.confirmed(switched([1; 32]));
        assert!(!p.in_session());
    }

    #[test]
    fn restored_default_hands_control_back_to_normal_priority() {
        let normal = rules(3);
        let gaming = rules(2);
        let (mut p, mut mode) = switched_to_gaming(&normal, &gaming);
        let h = Headsets::new();
        mode.active = Some(false);
        assert!(p.observe(&mode, &list(2), |_| None, &h).is_none());
        let restore = p.observe(&mode, &list(2), |_| None, &h).unwrap();
        assert_eq!(restore.target, [1; 32]);
        p.confirmed(switched(restore.target));
        assert!(!p.in_session());
        assert!(!p.paused(false));
        assert!(p.observe(&mode, &list(1), |_| None, &h).is_none());
        let next = p.observe(&mode, &list(1), |_| None, &h).unwrap();
        assert_eq!(next.target, [3; 32]);
        assert!(!p.paused(false));
    }

    #[test]
    fn game_without_a_switch_does_not_pause_normal_audio() {
        let normal = rules(3);
        let gaming = rules(2);
        let mut mode = ModeRules {
            normal: &normal,
            gaming: &gaming,
            keep: false,
            active: Some(true),
        };
        let mut p = ModePolicy::default();
        let h = Headsets::new();
        for _ in 0..2 {
            assert!(p.observe(&mode, &list(2), |_| None, &h).is_none());
        }
        mode.active = Some(false);
        assert!(p.observe(&mode, &list(2), |_| None, &h).is_none());
        assert!(p.observe(&mode, &list(2), |_| None, &h).is_none());
        let next = p.observe(&mode, &list(2), |_| None, &h).unwrap();
        assert_eq!(next.target, [3; 32]);
        assert!(!p.paused(false));
    }

    #[test]
    fn gaming_audio_keep_and_manual_override_survive_exit() {
        let mut normal = rules(1);
        let gaming = rules(2);
        normal.order.extend_from_slice(&gaming.order);
        for keep in [true, false] {
            let mut mode = ModeRules {
                normal: &normal,
                gaming: &gaming,
                keep,
                active: Some(true),
            };
            let mut p = ModePolicy::default();
            let h = Headsets::new();
            assert!(p.observe(&mode, &list(1), |_| None, &h).is_none());
            assert!(p.observe(&mode, &list(1), |_| None, &h).is_some());
            p.confirmed(switched([2; 32]));
            let current = if keep { 2 } else { 3 };
            assert!(p.observe(&mode, &list(current), |_| None, &h).is_none());
            mode.active = Some(false);
            for _ in 0..4 {
                assert!(p.observe(&mode, &list(current), |_| None, &h).is_none());
            }
            assert!(!p.in_session());
            assert_eq!(p.keeping(), keep);
            assert_eq!(p.paused(false), !keep);
        }
    }

    #[test]
    fn keep_holds_the_same_default_until_it_changes() {
        let mut normal = rules(1);
        let gaming = rules(2);
        normal.order.extend_from_slice(&gaming.order);
        let (mut p, mut mode) = switched_to_gaming(&normal, &gaming);
        let h = Headsets::new();
        mode.keep = true;
        mode.active = Some(false);
        let mut current = list(2);
        current.available.remove(0);
        assert!(p.observe(&mode, &current, |_| None, &h).is_none());
        assert!(p.keeping() && !p.paused(false));
        // Higher-priority device appears, but the default has not changed.
        for _ in 0..3 {
            assert!(p.observe(&mode, &list(2), |_| None, &h).is_none());
        }
        // User/OS changes default while the held device is still available.
        assert!(p.observe(&mode, &list(3), |_| None, &h).is_none());
        assert!(!p.keeping() && !p.paused(false));
        let next = p.observe(&mode, &list(3), |_| None, &h).unwrap();
        assert_eq!(next.target, [1; 32]);
    }

    #[test]
    fn new_game_clears_keep_and_uses_fresh_ownership() {
        let mut normal = rules(1);
        let gaming = rules(2);
        normal.order.extend_from_slice(&gaming.order);
        let (mut p, mut mode) = switched_to_gaming(&normal, &gaming);
        let h = Headsets::new();
        mode.keep = true;
        mode.active = Some(false);
        assert!(p.observe(&mode, &list(2), |_| None, &h).is_none());
        assert!(p.keeping());
        mode.active = Some(true);
        assert!(p.observe(&mode, &list(2), |_| None, &h).is_none());
        assert!(!p.keeping() && p.in_session());
        mode.active = Some(false);
        assert!(p.observe(&mode, &list(2), |_| None, &h).is_none());
        assert!(!p.keeping()); // The new game did not switch a device.
        assert!(p.observe(&mode, &list(2), |_| None, &h).is_none());
        assert_eq!(
            p.observe(&mode, &list(2), |_| None, &h).unwrap().target,
            [1; 32]
        );
    }

    #[test]
    fn a_short_new_game_releases_keep_before_the_next_device_scan() {
        let mut normal = rules(1);
        let gaming = rules(2);
        normal.order.extend_from_slice(&gaming.order);
        let (mut p, mut mode) = switched_to_gaming(&normal, &gaming);
        let h = Headsets::new();
        mode.keep = true;
        mode.active = Some(false);
        assert!(p.observe(&mode, &list(2), |_| None, &h).is_none());
        assert!(p.keeping());
        p.begin_gaming();
        assert!(!p.keeping());
        assert!(p.observe(&mode, &list(2), |_| None, &h).is_none());
        assert_eq!(
            p.observe(&mode, &list(2), |_| None, &h).unwrap().target,
            [1; 32]
        );
    }

    #[test]
    fn keep_releases_a_disconnected_wireless_device_even_if_os_default_is_unchanged() {
        let mut gaming = rules(2);
        gaming.order[0].hs80 = true;
        let mut normal = rules(1);
        normal.order.extend_from_slice(&gaming.order);
        let mut mode = ModeRules {
            normal: &normal,
            gaming: &gaming,
            keep: true,
            active: Some(true),
        };
        let mut p = ModePolicy::default();
        let mut h = Headsets::from([([2; 32], Availability::Ready)]);
        assert!(p.observe(&mode, &list(1), |_| None, &h).is_none());
        let next = p.observe(&mode, &list(1), |_| None, &h).unwrap();
        p.confirmed(switched(next.target));
        mode.active = Some(false);
        assert!(p.observe(&mode, &list(2), |_| None, &h).is_none());
        h.insert([2; 32], Availability::Unknown);
        assert!(p.observe(&mode, &list(2), |_| None, &h).is_none());
        assert!(p.keeping());
        h.insert([2; 32], Availability::Offline);
        assert!(p.observe(&mode, &list(2), |_| None, &h).is_none());
        assert!(!p.keeping());
        let next = p.observe(&mode, &list(2), |_| None, &h).unwrap();
        assert_eq!(next.target, [1; 32]);
    }

    #[test]
    fn keep_does_not_hold_a_device_never_selected_by_gaming() {
        let mut normal = rules(1);
        let gaming = rules(2);
        normal.order.extend_from_slice(&gaming.order);
        let mut mode = ModeRules {
            normal: &normal,
            gaming: &gaming,
            keep: true,
            active: Some(true),
        };
        let mut p = ModePolicy::default();
        let h = Headsets::new();
        assert!(p.observe(&mode, &list(2), |_| None, &h).is_none());
        mode.active = Some(false);
        assert!(p.observe(&mode, &list(2), |_| None, &h).is_none());
        assert!(!p.keeping() && !p.paused(false));
        assert!(p.observe(&mode, &list(2), |_| None, &h).is_none());
        assert_eq!(
            p.observe(&mode, &list(2), |_| None, &h).unwrap().target,
            [1; 32]
        );
    }

    #[test]
    fn keep_can_be_rearmed_explicitly() {
        let mut normal = rules(1);
        let gaming = rules(2);
        normal.order.extend_from_slice(&gaming.order);
        let (mut p, mut mode) = switched_to_gaming(&normal, &gaming);
        let h = Headsets::new();
        mode.keep = true;
        mode.active = Some(false);
        assert!(p.observe(&mode, &list(2), |_| None, &h).is_none());
        assert!(p.keeping());
        p.rearm(false);
        assert!(!p.keeping());
        assert!(p.observe(&mode, &list(2), |_| None, &h).is_none());
        assert_eq!(
            p.observe(&mode, &list(2), |_| None, &h).unwrap().target,
            [1; 32]
        );
    }

    fn switched_to_gaming<'a>(normal: &'a Rules, gaming: &'a Rules) -> (ModePolicy, ModeRules<'a>) {
        let mode = ModeRules {
            normal,
            gaming,
            keep: false,
            active: Some(true),
        };
        let mut p = ModePolicy::default();
        let h = Headsets::new();
        assert!(p.observe(&mode, &list(1), |_| None, &h).is_none());
        let next = p.observe(&mode, &list(1), |_| None, &h).unwrap();
        assert_eq!(next.target, [2; 32]);
        p.confirmed(switched(next.target));
        (p, mode)
    }

    #[test]
    fn gaming_restore_cannot_treat_a_saved_receiver_as_an_ordinary_endpoint() {
        for hs80 in [true, false] {
            let mut normal = rules(1);
            normal.order[0].hs80 = hs80;
            normal.order[0].pid = (!hs80).then_some(0x568);
            let gaming = rules(2);
            normal.order.extend_from_slice(&gaming.order);
            // The OS still lists the old default, but the adapter lookup
            // has failed since the first scan of the game.
            let (mut p, mut mode) = switched_to_gaming(&normal, &gaming);
            let mut h = Headsets::new();
            mode.active = Some(false);
            assert_eq!(p.restore_pid(&mode), None);
            for _ in 0..3 {
                assert!(p.observe(&mode, &list(2), |_| None, &h).is_none());
            }
            if hs80 {
                h.insert([1; 32], Availability::Ready);
                assert!(p.observe(&mode, &list(2), |_| None, &h).is_none());
                assert_eq!(
                    p.observe(&mode, &list(2), |_| None, &h).unwrap().target,
                    [1; 32]
                );
            }
        }
    }

    #[test]
    fn an_unselected_receiver_identified_late_cannot_stall_normal_routing() {
        let mut normal = rules(3);
        let gaming = rules(2);
        normal.order.extend_from_slice(&gaming.order);
        let (mut p, mut mode) = switched_to_gaming(&normal, &gaming);

        // Only now did the OS identify the old default as an HS80. No
        // active list authorizes a probe, so its status will remain unknown.
        let h = Headsets::from([([1; 32], Availability::Unknown)]);
        mode.active = Some(false);
        assert!(p.observe(&mode, &list(2), |_| None, &h).is_none());
        assert!(!p.in_session());
        assert!(!p.paused(false));
        assert!(p.observe(&mode, &list(2), |_| None, &h).is_none());
        let next = p.observe(&mode, &list(2), |_| None, &h).unwrap();
        assert_eq!(next.target, [3; 32]);
    }

    #[test]
    fn a_late_headset_identification_survives_an_endpoint_gap_for_this_game() {
        let mut normal = rules(3);
        let gaming = rules(2);
        normal.order.extend_from_slice(&gaming.order);
        let (mut p, mut mode) = switched_to_gaming(&normal, &gaming);
        let no_probe = |_| panic!("no receiver is selected");
        let identified = Headsets::from([([1; 32], Availability::Unknown)]);
        let empty = Headsets::new();
        assert!(p.observe(&mode, &list(2), no_probe, &identified).is_none());
        let mut unplugged = list(2);
        unplugged.available.remove(0);
        assert!(p.observe(&mode, &unplugged, no_probe, &empty).is_none());

        // The OS lists the same endpoint again without its adapter details.
        mode.active = Some(false);
        assert_eq!(p.restore_pid(&mode), None);
        for _ in 0..2 {
            assert!(p.observe(&mode, &list(2), no_probe, &empty).is_none());
        }
        assert!(!p.in_session());

        // A new session can still restore an ordinary default.
        mode.active = Some(true);
        assert!(p.observe(&mode, &list(1), no_probe, &empty).is_none());
        let next = p.observe(&mode, &list(1), no_probe, &empty).unwrap();
        assert_eq!(next.target, [2; 32]);
        p.confirmed(switched(next.target));
        mode.active = Some(false);
        assert!(p.observe(&mode, &list(2), no_probe, &empty).is_none());
        let restore = p.observe(&mode, &list(2), no_probe, &empty).unwrap();
        assert_eq!(restore.target, [1; 32]);
    }

    #[test]
    fn only_a_confirmed_switch_reclaims_a_reconnected_gaming_endpoint() {
        let mut normal = rules(1);
        let gaming = rules(2);
        normal.order.extend_from_slice(&gaming.order);
        for external in [true, false] {
            let (mut p, mut mode) = switched_to_gaming(&normal, &gaming);
            let h = Headsets::new();
            let mut unplugged = list(3);
            unplugged.available.remove(1);
            assert!(p.observe(&mode, &unplugged, |_| None, &h).is_none());
            if !external {
                assert!(p.observe(&mode, &list(3), |_| None, &h).is_none());
                let next = p.observe(&mode, &list(3), |_| None, &h).unwrap();
                assert_eq!(next.target, [2; 32]);
                p.confirmed(Change {
                    old: next.active,
                    ..switched(next.target)
                });
            }
            assert!(p.observe(&mode, &list(2), |_| None, &h).is_none());
            mode.active = Some(false);
            assert!(p.observe(&mode, &list(2), |_| None, &h).is_none());
            let restore = p.observe(&mode, &list(2), |_| None, &h);
            if external {
                assert!(restore.is_none() && !p.in_session());
            } else {
                assert_eq!(restore.unwrap().target, [1; 32]);
            }
        }
    }

    #[test]
    fn gaming_audio_waits_for_verified_previous_headset() {
        let mut normal = rules(1);
        normal.order[0].hs80 = true;
        let gaming = rules(2);
        let mut mode = ModeRules {
            normal: &normal,
            gaming: &gaming,
            keep: false,
            active: Some(true),
        };
        let mut p = ModePolicy::default();
        let mut h = Headsets::from([([1; 32], Availability::Ready)]);
        assert!(p.observe(&mode, &list(1), |_| None, &h).is_none());
        assert!(p.observe(&mode, &list(1), |_| None, &h).is_some());
        p.confirmed(switched([2; 32]));
        mode.active = Some(false);
        h.insert([1; 32], Availability::Unknown);
        for _ in 0..3 {
            assert!(p.observe(&mode, &list(2), |_| None, &h).is_none());
            assert!(p.in_session());
        }
        h.insert([1; 32], Availability::Ready);
        assert!(p.observe(&mode, &list(2), |_| None, &h).is_none());
        assert_eq!(
            p.observe(&mode, &list(2), |_| None, &h).unwrap().target,
            [1; 32]
        );
    }

    #[test]
    fn opting_out_forgets_the_previous_game_before_a_rescan() {
        let normal = rules(1);
        let gaming = rules(2);
        let mut mode = ModeRules {
            normal: &normal,
            gaming: &gaming,
            keep: false,
            active: Some(true),
        };
        let mut policy = ModePolicy::default();
        let h = Headsets::new();
        assert!(policy.observe(&mode, &list(1), |_| None, &h).is_none());
        assert!(policy.observe(&mode, &list(1), |_| None, &h).is_some());
        policy.confirmed(switched([2; 32]));
        policy.disable_gaming();
        assert!(!policy.in_session());
        mode.active = Some(false);
        for _ in 0..3 {
            assert!(policy.observe(&mode, &list(2), |_| None, &h).is_none());
        }
    }

    #[test]
    fn gaming_audio_does_not_restore_after_failed_write() {
        let normal = rules(1);
        let gaming = rules(2);
        let mut mode = ModeRules {
            normal: &normal,
            gaming: &gaming,
            keep: false,
            active: Some(true),
        };
        let mut p = ModePolicy::default();
        let h = Headsets::new();
        assert!(p.observe(&mode, &list(1), |_| None, &h).is_none());
        assert!(p.observe(&mode, &list(1), |_| None, &h).is_some());
        p.failed();
        mode.active = Some(false);
        for _ in 0..4 {
            assert!(p.observe(&mode, &list(2), |_| None, &h).is_none());
        }
    }
}
