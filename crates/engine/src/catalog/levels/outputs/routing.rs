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
    Product { pid: u16, active: Key, target: Key },
    Restore(Change),
}
pub struct Reply {
    pub list: List,
    pub change: Option<Change>,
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
