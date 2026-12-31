//! Select an OS endpoint without opening a stream. Restore is conditional
//! on the last verified change. Manual switches always take precedence.
use super::{Endpoints, Flow, Key, List, backend, describe};
use anyhow::{Context, Result, ensure};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Change {
    pub old: Key,
    pub current: Key,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    Read,
    Select(Key),
    Checked {
        active: Key,
        target: Key,
        pid: Option<u16>,
    },
    Product {
        pid: u16,
        active: Key,
        target: Key,
    },
    Restore(Change),
}
pub struct Reply {
    pub list: List,
    pub change: Option<Change>,
}
#[cfg(windows)]
pub fn automatic_scan(flow: Flow, probe: bool) -> Result<(Reply, super::automatic::Headsets)> {
    let (endpoints, headsets) = backend::automatic_endpoints(flow)?;
    let list = describe(&endpoints)?;
    let statuses = super::hs80::statuses(headsets, probe);
    Ok((Reply { list, change: None }, statuses))
}

#[cfg(windows)]
pub fn automatic_select(
    flow: Flow,
    action: Command,
    expected: &super::automatic::Headsets,
) -> Result<Reply> {
    if !expected.is_empty() {
        let (_, actual) = automatic_scan(flow, true)?;
        ensure!(
            expected
                .iter()
                .all(|(key, state)| actual.get(key) == Some(state)),
            "Audio devices changed. Refresh and choose the endpoint again."
        );
    }
    route(flow, action)
}

// These backends expose OS availability, not a verified HS80 headset link.
// Never treat a recognized receiver as ready just because its USB audio
// endpoint remains present. A recognizable name can only block a write,
// never prove physical identity or authorize one.
#[cfg(any(not(windows), test))]
fn unverified_headsets(
    endpoints: &Endpoints,
    receivers: &std::collections::BTreeSet<String>,
) -> super::automatic::Headsets {
    endpoints
        .1
        .iter()
        .filter(|(id, label, pid)| {
            pid.is_none()
                && (receivers.contains(id)
                    || [id, label].iter().any(|name| {
                        name.to_ascii_lowercase()
                            .replace(['_', '-'], " ")
                            .contains("hs80 max")
                    }))
        })
        .map(|(id, _, _)| (super::key(id), super::automatic::Availability::Unknown))
        .collect()
}

#[cfg(not(windows))]
pub fn automatic_scan(flow: Flow, _probe: bool) -> Result<(Reply, super::automatic::Headsets)> {
    let (endpoints, receivers) = backend::automatic_endpoints(flow)?;
    let list = describe(&endpoints)?;
    let statuses = unverified_headsets(&endpoints, &receivers);
    Ok((Reply { list, change: None }, statuses))
}

#[cfg(any(not(windows), test))]
fn verify_unix_selection(
    action: Command,
    expected: &super::automatic::Headsets,
    actual: &super::automatic::Headsets,
) -> Result<()> {
    ensure!(
        matches!(action, Command::Checked { target, .. } if !actual.contains_key(&target))
            && expected
                .iter()
                .all(|(key, state)| actual.get(key) == Some(state)),
        "Audio devices changed. Refresh and choose the endpoint again."
    );
    Ok(())
}

#[cfg(not(windows))]
pub fn automatic_select(
    flow: Flow,
    action: Command,
    expected: &super::automatic::Headsets,
) -> Result<Reply> {
    let mut first = true;
    choose(
        action,
        || {
            // Validate receiver status on the same scan that validates the
            // selected endpoint and current default, before any write.
            let (endpoints, receivers) = backend::automatic_endpoints(flow)?;
            if first {
                let actual = unverified_headsets(&endpoints, &receivers);
                verify_unix_selection(action, expected, &actual)?;
                first = false;
            }
            Ok(endpoints)
        },
        |from, to| super::switch(flow, from, to),
    )
}

pub fn route(flow: Flow, action: Command) -> Result<Reply> {
    choose(
        action,
        || backend::endpoints(flow),
        |from, to| super::switch(flow, from, to),
    )
}
fn choose(
    action: Command,
    mut scan: impl FnMut() -> Result<Endpoints>,
    mut set: impl FnMut(&str, &str) -> Result<()>,
) -> Result<Reply> {
    let first = scan()?;
    let list = describe(&first)?;
    let old = list.active;
    let key = match action {
        Command::Read => return Ok(Reply { list, change: None }),
        Command::Select(k) => k,
        Command::Checked {
            active,
            target,
            pid,
        } => {
            ensure!(
                old == active
                    && list
                        .available
                        .iter()
                        .any(|a| a.key == target && a.pid == pid),
                "Audio devices changed. Refresh and choose the endpoint again."
            );
            target
        }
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
    set(&first.0, id)?;
    let active = scan()?;
    let list = describe(&active)?;
    ensure!(
        &active.0 == id && list.active == key,
        "The system did not confirm the new audio device."
    );
    Ok(Reply {
        list,
        change: Some(Change { old, current: key }),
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
                    Ok(())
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
                    Ok(())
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
        let command = Command::Checked {
            active: key("Monitor"),
            target: key("Headset"),
            pid: Some(0x568),
        };
        for (current, pid) in [("Other", Some(0x568)), ("Monitor", None)] {
            let mut rows = names(current);
            rows.1[1].2 = pid;
            assert!(choose(command, || Ok(rows.clone()), |_, _| panic!("stale write")).is_err());
        }
        let mut first = names("Monitor");
        first.1[1].2 = Some(0x568);
        let mut second = first.clone();
        second.0 = "Headset".into();
        let mut scans = [first, second].into_iter();
        let reply = choose(
            command,
            || Ok(scans.next().unwrap()),
            |from, to| {
                assert_eq!((from, to), ("Monitor", "Headset"));
                Ok(())
            },
        )?;
        assert_eq!(reply.list.active, key("Headset"));
        Ok(())
    }

    #[test]
    fn unix_automatic_audio_unknown_receiver_never_authorizes_a_write() -> Result<()> {
        use super::super::automatic::{Availability, Entry, Headsets, Policy, Rules, availability};
        use std::collections::BTreeSet;

        let mut endpoints = names("Monitor");
        endpoints.1[1].1 = "CORSAIR HS80 MAX WIRELESS".into();
        let statuses = unverified_headsets(&endpoints, &BTreeSet::new());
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

        let command = Command::Checked {
            active: key("Monitor"),
            target: key("Headset"),
            pid: None,
        };
        // A newly recognized receiver must block even a previously ordinary
        // endpoint, despite the old observation having no headset status.
        assert!(
            choose(
                command,
                || {
                    verify_unix_selection(command, &Headsets::new(), &statuses)?;
                    Ok(endpoints.clone())
                },
                |_, _| panic!("unverified receiver write"),
            )
            .is_err()
        );
        // A renamed endpoint still matches exact backend receiver metadata.
        endpoints.1[1].1 = "USB Audio".into();
        let receivers = BTreeSet::from(["Headset".to_owned()]);
        assert_eq!(unverified_headsets(&endpoints, &receivers), statuses);
        assert!(verify_unix_selection(command, &statuses, &Headsets::new()).is_err());
        Ok(())
    }

    #[test]
    fn unix_automatic_audio_ordinary_endpoint_can_be_selected() -> Result<()> {
        use super::super::automatic::Headsets;
        use std::collections::BTreeSet;

        let command = Command::Checked {
            active: key("Monitor"),
            target: key("Other"),
            pid: None,
        };
        let mut scans = [names("Monitor"), names("Other")].into_iter();
        let reply = choose(
            command,
            || {
                let endpoints = scans.next().unwrap();
                let actual = unverified_headsets(&endpoints, &BTreeSet::new());
                assert!(actual.is_empty());
                verify_unix_selection(command, &Headsets::new(), &actual)?;
                Ok(endpoints)
            },
            |from, to| {
                assert_eq!((from, to), ("Monitor", "Other"));
                Ok(())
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
        };
        let mut scans = [names("Monitor"), names("Headset")].into_iter();
        let r = choose(
            Command::Select(change.current),
            || Ok(scans.next().unwrap()),
            |from, to| {
                assert_eq!((from, to), ("Monitor", "Headset"));
                Ok(())
            },
        )?;
        assert_eq!(r.change, Some(change));
        assert_eq!(r.list.active, change.current);
        let mut scans = [names("Headset"), names("Monitor")].into_iter();
        let r = choose(
            Command::Restore(change),
            || Ok(scans.next().unwrap()),
            |from, to| {
                assert_eq!((from, to), ("Headset", "Monitor"));
                Ok(())
            },
        )?;
        assert_eq!(r.list.active, change.old);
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
                |_, _| Ok(())
            )
            .is_err()
        );
        Ok(())
    }
}
