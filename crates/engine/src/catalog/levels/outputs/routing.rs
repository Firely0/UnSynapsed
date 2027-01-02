//! Select an OS endpoint without opening a stream. Restore is conditional
//! on the last verified change. Manual switches always take precedence.
use super::automatic::{Availability, Headsets, Selection};
use super::{Endpoints, Flow, Key, List, backend, describe};
use anyhow::{Context, Result, ensure};
use std::collections::{BTreeMap, BTreeSet};

/// Windows can use different endpoints for media and Console. Once a
/// switch leaves Console alone, a follow-up switch must not infer ownership
/// merely because the two roles happen to point at the same device.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::catalog) enum Roles {
    FollowLinked,
    PrimaryOnly,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Change {
    pub old: Key,
    pub current: Key,
    pub(super) roles: Roles,
}
#[cfg(feature = "test-support")]
impl Change {
    /// Simulate an already verified OS default change without touching audio.
    pub fn confirmed_for_test(old: Key, current: Key) -> Self {
        Self {
            old,
            current,
            roles: Roles::PrimaryOnly,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    Read,
    Select(Key),
    Product { pid: u16, active: Key, target: Key },
    Restore(Change),
}
pub struct Reply {
    pub list: List,
    /// A confirmed forward selection can be restored once. A restore
    /// consumes that change without authorizing a second switch.
    pub change: Option<Change>,
}
// Never infer the physical adapter from a user-editable endpoint name.
#[cfg(any(not(windows), test))]
fn unverified_headsets(endpoints: &Endpoints, receivers: &BTreeSet<String>) -> Headsets {
    endpoints
        .1
        .iter()
        .filter(|(id, _, pid)| pid.is_none() && receivers.contains(id))
        .map(|(id, ..)| (super::key(id), Availability::Unknown))
        .collect()
}

fn survey(
    flow: Flow,
    requested: &BTreeSet<Key>,
    current: &impl Fn() -> bool,
) -> Result<(Endpoints, Headsets)> {
    ensure!(current(), "Audio device scan interrupted.");
    let (endpoints, receivers) = backend::automatic_endpoints(flow)?;
    #[cfg(windows)]
    let statuses = super::hs80::statuses(receivers, requested, current);
    #[cfg(not(windows))]
    let statuses = {
        let _ = requested;
        unverified_headsets(&endpoints, &receivers)
    };
    Ok((endpoints, statuses))
}

pub fn automatic_scan(
    flow: Flow,
    requested: &BTreeSet<Key>,
    current: &impl Fn() -> bool,
) -> Result<(List, Headsets)> {
    let (endpoints, statuses) = survey(flow, requested, current)?;
    Ok((describe(&endpoints)?, statuses))
}

/// Carry the identities that authorized the decision to the audio thread.
/// A newly arrived higher-priority endpoint or a receiver whose identity
/// changed invalidates the decision, even if the target itself still exists.
pub struct AutomaticChange {
    selection: Selection,
    devices: BTreeMap<Key, Option<u16>>,
    statuses: Headsets,
    pub(super) roles: Roles,
}

impl AutomaticChange {
    pub(super) fn new(selection: Selection, list: &List, statuses: &Headsets) -> Self {
        Self {
            selection,
            devices: list.available.iter().map(|o| (o.key, o.pid)).collect(),
            statuses: statuses.clone(),
            roles: Roles::FollowLinked,
        }
    }

    fn check(&self, list: &List, actual: &Headsets) -> Result<()> {
        let Selection {
            active,
            target,
            pid,
        } = self.selection;
        ensure!(
            active == list.active
                && self.devices.get(&target) == Some(&pid)
                && self.devices.len() == list.available.len()
                && list
                    .available
                    .iter()
                    .all(|o| self.devices.get(&o.key) == Some(&o.pid))
                && self.statuses == *actual
                && actual
                    .get(&target)
                    .is_none_or(|s| *s == Availability::Ready),
            "Audio devices changed. Refresh and choose the endpoint again."
        );
        Ok(())
    }

    pub fn apply(self, flow: Flow, current: &impl Fn() -> bool) -> Result<(List, Change)> {
        // A passive or inconclusive observation never authorizes new HID traffic.
        let requested = self
            .statuses
            .iter()
            .filter_map(|(&key, &s)| (s != Availability::Unknown).then_some(key))
            .collect();
        let mut first = true;
        let reply = choose(
            Command::Select(self.selection.target),
            || {
                if !first {
                    return backend::endpoints(flow);
                }
                first = false;
                let (endpoints, actual) = survey(flow, &requested, current)?;
                self.check(&describe(&endpoints)?, &actual)?;
                Ok(endpoints)
            },
            |from, to| super::switch_if(flow, from, to, self.roles, current),
        )?;
        let change = reply
            .change
            .context("The system did not confirm the new audio device.")?;
        Ok((reply.list, change))
    }
}

impl Command {
    fn roles(self) -> Roles {
        match self {
            Command::Restore(change) => change.roles,
            _ => Roles::FollowLinked,
        }
    }
}

pub fn route(flow: Flow, action: Command) -> Result<Reply> {
    choose(
        action,
        || backend::endpoints(flow),
        |from, to| super::switch_if(flow, from, to, action.roles(), &|| true),
    )
}
fn choose(
    action: Command,
    mut scan: impl FnMut() -> Result<Endpoints>,
    mut set: impl FnMut(&str, &str) -> Result<Roles>,
) -> Result<Reply> {
    let first = scan()?;
    let list = describe(&first)?;
    let old = list.active;
    let key = match action {
        Command::Read => return Ok(Reply { list, change: None }),
        Command::Select(k) => k,
        Command::Product {
            pid,
            active,
            target,
        } => {
            ensure!(
                old == active
                    && list
                        .available
                        .iter()
                        .any(|a| a.pid == Some(pid) && a.key == target),
                "Audio devices changed. Refresh and choose the endpoint again."
            );
            target
        }
        Command::Restore(c) if c.current == old => c.old,
        Command::Restore(_) => return Ok(Reply { list, change: None }),
    };
    if old == key {
        return Ok(Reply { list, change: None });
    }
    let pos = list
        .available
        .iter()
        .position(|x| x.key == key)
        .context("Reconnect the selected audio device.")?;
    let id = &first.1[pos].0;
    let roles = set(&first.0, id)?;
    let active = scan()?;
    let list = describe(&active)?;
    ensure!(
        &active.0 == id && list.active == key,
        "The system did not confirm the new audio device."
    );
    Ok(Reply {
        list,
        change: (!matches!(action, Command::Restore(_))).then_some(Change {
            old,
            current: key,
            roles,
        }),
    })
}
pub struct Microphone {
    pub cable: Option<bool>,
    pub list: List,
}
pub type MicResult = Result<Microphone, String>;
#[derive(Clone, Copy)]
pub struct MicRequest {
    pub pid: u16,
    pub select: Option<(Key, Key)>,
}
impl MicRequest {
    pub fn run(self, session: &mut crate::catalog::Session) -> Result<Microphone> {
        let pid = self.pid;
        ensure!(
            crate::catalog::listening::Field::Source.supported(pid),
            "This device has no microphone jack control."
        );
        let (link, _) = session
            .0
            .as_mut()
            .filter(|(link, _)| link.pid == pid)
            .context("Refresh the speaker connection first.")?;
        let cable = match link.request(31, 24, 147, 5, &[])?.as_slice() {
            [0] => Some(false),
            [1] => Some(true),
            [2] => None,
            _ => anyhow::bail!("Unexpected speaker connection status."),
        };
        let command = if let Some((active, target)) = self.select {
            ensure!(
                cable != Some(false),
                "Plug a microphone into the speaker first."
            );
            Command::Product {
                pid,
                active,
                target,
            }
        } else {
            Command::Read
        };
        let Reply { list, .. } = route(Flow::Capture, command)?;
        Ok(Microphone { cable, list })
    }
}

#[cfg(test)]
mod tests {
    use super::super::key;
    use super::*;

    #[test]
    fn core_audio_keeps_generic_choices_but_rejects_a_peers_product_route() -> Result<()> {
        use super::super::core_audio_pid;
        use crate::catalog::units::{Scope, Unit};

        let pid = 0x5ad;
        let model = "USB:1532:05ad";
        let unit = Unit::new(pid, b"first", 1);
        let peer = Unit::new(pid, b"second", 1);
        let unscoped = |model| core_audio_pid(model, "peer", |_| unreachable!());
        for scope in [Scope::Unfiltered, Scope::primary()] {
            scope.run(|| assert_eq!(unscoped(model), Some(pid)));
        }
        Scope::Device(Unit::paired(pid, b"first")).run(|| assert_eq!(unscoped(model), None));
        Scope::Device(unit).run(|| {
            assert_eq!(unscoped("USB:1532:0560"), Some(0x560));
            assert_eq!(unscoped("USB:1234:05ad"), None);
            assert_eq!(unscoped("USB:1532:05ad:extra"), None);
            let endpoints = |active: &str| {
                let product = core_audio_pid(model, "peer", |_| Some(peer));
                (
                    active.into(),
                    vec![
                        ("built-in".into(), "Internal".into(), None),
                        ("peer".into(), "External".into(), product),
                    ],
                )
            };
            let target = key("peer");
            let product = Command::Product {
                pid,
                active: key("built-in"),
                target,
            };
            assert!(choose(product, || Ok(endpoints("built-in")), |_, _| unreachable!()).is_err());
            let mut scans = [endpoints("built-in"), endpoints("peer")].into_iter();
            let reply = choose(
                Command::Select(target),
                || Ok(scans.next().unwrap()),
                |from, to| {
                    assert_eq!((from, to), ("built-in", "peer"));
                    Ok(Roles::PrimaryOnly)
                },
            )?;
            assert_eq!(reply.list.active, target);
            assert_eq!(reply.list.label(target), "External");
            Ok(())
        })
    }

    #[test]
    fn default_mic_click_is_scoped_to_the_current_speaker_and_default() -> Result<()> {
        let select = Command::Product {
            pid: 0x5ad,
            active: key("Default"),
            target: key("USB"),
        };
        for (initial, pid) in [
            ("Default", Some(0x5ad)),
            ("Third", Some(0x5ad)),
            ("Default", None),
            ("Default", Some(0x5ab)),
        ] {
            let mut current = initial;
            let rows = [
                ("Default".to_string(), "Mic".to_string(), None),
                ("USB".into(), "Mic".into(), pid),
                ("Third".into(), "Mic".into(), None),
            ];
            let mut writes = 0;
            let result = choose(
                select,
                || {
                    let id = current;
                    current = "USB";
                    Ok((id.into(), rows.to_vec()))
                },
                |a, b| {
                    assert_eq!((a, b), ("Default", "USB"));
                    writes += 1;
                    Ok(Roles::PrimaryOnly)
                },
            );
            let valid = initial == "Default" && pid == Some(0x5ad);
            assert_eq!(result.is_ok(), valid);
            assert_eq!(writes, usize::from(valid));
        }
        Ok(())
    }
    #[test]
    fn automatic_switch_rechecks_default_and_endpoint_identity() -> Result<()> {
        let mut first = names("Monitor");
        first.1[1].2 = Some(0x568);
        let change = AutomaticChange::new(
            Selection {
                active: key("Monitor"),
                target: key("Headset"),
                pid: Some(0x568),
            },
            &describe(&first)?,
            &Headsets::new(),
        );
        change.check(&describe(&first)?, &Headsets::new())?;
        let mut new = first.clone();
        new.1.push(("New".into(), "Newcomer".into(), None));
        assert!(change.check(&describe(&new)?, &Headsets::new()).is_err());
        for (current, pid) in [("Other", Some(0x568)), ("Monitor", None)] {
            let mut rows = names(current);
            rows.1[1].2 = pid;
            assert!(change.check(&describe(&rows)?, &Headsets::new()).is_err());
        }
        first.1.reverse();
        change.check(&describe(&first)?, &Headsets::new())?;
        // Cancellation before a scan must not even enumerate the machine.
        assert!(change.apply(Flow::Playback, &|| false).is_err());
        Ok(())
    }

    #[test]
    fn automatic_unknown_receiver_never_authorizes_a_write() -> Result<()> {
        use super::super::automatic::{Entry, Policy, Rules, availability};
        let mut endpoints = names("Monitor");
        endpoints.1[1].1 = "CORSAIR HS80 MAX WIRELESS".into();
        assert!(unverified_headsets(&endpoints, &BTreeSet::new()).is_empty());
        let receivers = BTreeSet::from(["Headset".to_owned()]);
        let statuses = unverified_headsets(&endpoints, &receivers);
        assert_eq!(statuses.get(&key("Headset")), Some(&Availability::Unknown));
        assert!(!statuses.contains_key(&key("Monitor")));
        let list = describe(&endpoints)?;
        let entry = Entry::from(&list.available[1]);
        assert_eq!(
            availability(&entry, &list, |_| None, &statuses),
            Availability::Unknown
        );
        let rules = Rules {
            enabled: true,
            order: vec![entry, Entry::from(&list.available[2])],
        };
        let mut policy = Policy::default();
        for _ in 0..3 {
            assert!(policy.observe(&rules, &list, |_| None, &statuses).is_none());
        }
        let target = key("Headset");
        let selection = Selection {
            active: key("Monitor"),
            target,
            pid: None,
        };
        let ready = Headsets::from([(target, Availability::Ready)]);
        let offline = Headsets::from([(target, Availability::Offline)]);
        let unknown = Headsets::from([(target, Availability::Unknown)]);
        let none = Headsets::new();
        for seen in [&none, &ready, &offline, &unknown] {
            let change = AutomaticChange::new(selection, &list, seen);
            for now in [&none, &ready, &offline, &unknown] {
                assert_eq!(
                    change.check(&list, now).is_ok(),
                    seen == now && (seen == &none || seen == &ready)
                );
            }
        }
        endpoints.1[1].1 = "USB Audio".into();
        assert_eq!(unverified_headsets(&endpoints, &receivers), statuses);
        Ok(())
    }

    #[test]
    fn automatic_ordinary_endpoint_can_be_selected() -> Result<()> {
        let command = Selection {
            active: key("Monitor"),
            target: key("Other"),
            pid: None,
        };
        let change = AutomaticChange::new(command, &describe(&names("Monitor"))?, &Headsets::new());
        let mut scans = [names("Monitor"), names("Other")].into_iter();
        let mut first = true;
        let reply = choose(
            Command::Select(command.target),
            || {
                let endpoints = scans.next().unwrap();
                if first {
                    let actual = unverified_headsets(&endpoints, &BTreeSet::new());
                    assert!(actual.is_empty());
                    change.check(&describe(&endpoints)?, &actual)?;
                    first = false;
                }
                Ok(endpoints)
            },
            |from, to| {
                assert_eq!((from, to), ("Monitor", "Other"));
                Ok(Roles::PrimaryOnly)
            },
        )?;
        assert_eq!(reply.list.active, key("Other"));
        Ok(())
    }

    fn names(active: &str) -> Endpoints {
        (
            active.into(),
            ["Monitor", "Headset", "Other"]
                .map(|s| (s.into(), "Headphones".into(), None))
                .to_vec(),
        )
    }
    #[test]
    fn route_by_id_then_restore_only_if_still_selected() -> Result<()> {
        let change = Change {
            old: key("Monitor"),
            current: key("Headset"),
            roles: Roles::PrimaryOnly,
        };
        let mut scans = [names("Monitor"), names("Headset")].into_iter();
        let r = choose(
            Command::Select(change.current),
            || Ok(scans.next().unwrap()),
            |from, to| {
                assert_eq!((from, to), ("Monitor", "Headset"));
                Ok(Roles::PrimaryOnly)
            },
        )?;
        assert_eq!(r.change, Some(change));
        assert_eq!(
            Command::Restore(r.change.unwrap()).roles(),
            Roles::PrimaryOnly
        );
        assert_eq!(r.list.active, change.current);
        let mut scans = [names("Headset"), names("Monitor")].into_iter();
        let r = choose(
            Command::Restore(change),
            || Ok(scans.next().unwrap()),
            |from, to| {
                assert_eq!((from, to), ("Headset", "Monitor"));
                Ok(Roles::PrimaryOnly)
            },
        )?;
        assert_eq!(r.list.active, change.old);
        // A stand can miss Lift while its editor is open. The next Return
        // must not use this reply to switch back to the headset.
        assert_eq!(r.change, None);
        for s in ["Monitor", "Other"] {
            assert!(
                choose(
                    Command::Restore(change),
                    || Ok(names(s)),
                    |_, _| unreachable!()
                )?
                .change
                .is_none()
            );
        }
        assert!(
            choose(
                Command::Select(key("Gone")),
                || Ok(names("Monitor")),
                |_, _| unreachable!()
            )
            .is_err()
        );
        assert!(
            choose(
                Command::Select(change.current),
                || Ok(names("Monitor")),
                |_, _| Ok(Roles::PrimaryOnly)
            )
            .is_err()
        );
        Ok(())
    }
}
