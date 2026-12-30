//! Match the internal codec separately from USB, display audio and
//! loopback outputs. Model names and endpoint labels never select a path.
#[cfg(test)]
use super::outputs;
use super::{List, outputs::Key};
use crate::catalog::system::panel;
#[cfg(any(windows, target_os = "linux", test))]
use anyhow::{Result, ensure};

// Product prefixes from https://mysupport.razer.com/app/answers/detail/a_id/5481
const MODELS: [(&[u8; 4], u16); 8] = [
    (b"0508", 0x2b6),
    (b"0510", 0x2b7),
    (b"0509", 0x2b8),
    (b"0530", 0x2c5),
    (b"0528", 0x2c6),
    (b"0529", 0x2c7),
    (b"0581", 0x2e0),
    (b"0582", 0x2e1),
];

pub fn supported(pid: u16) -> bool {
    MODELS.iter().any(|&(_, p)| pid == p)
}

fn host(labels: impl IntoIterator<Item = String>) -> Option<u16> {
    let mut matched = None;
    for label in labels {
        for id in label.as_bytes().windows(9) {
            if !id[..5].eq_ignore_ascii_case(b"RZ09-") {
                continue;
            }
            let pid = MODELS.iter().find(|(prefix, _)| id[5..] == prefix[..])?.1;
            if matched.replace(pid).is_some_and(|p| p != pid) {
                return None;
            }
        }
    }
    matched
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Port {
    Speakers,
    Headphones,
}

#[cfg(any(windows, target_os = "linux"))]
pub(super) const CHECK_INTERVAL: std::time::Duration = std::time::Duration::from_millis(250);

#[cfg(any(windows, target_os = "linux"))]
pub(super) fn app_output(
    route: super::Route,
    devices: &super::outputs::Endpoints,
) -> Result<String> {
    use crate::catalog::levels::Flow;
    use anyhow::Context;
    let ports = playback_ports(route.pid, Flow::Playback)?.context(super::PREVIEW_FAILED)?;
    resolve(route, devices, &ports)
}

#[cfg(any(windows, target_os = "linux", test))]
fn resolve(
    route: super::Route,
    devices: &super::outputs::Endpoints,
    ports: &[(Key, Port)],
) -> Result<String> {
    use anyhow::Context;
    let mut list = super::outputs::describe(devices)?;
    mark(&mut list, route.pid, ports);
    list.available
        .iter()
        .zip(&devices.1)
        .find_map(|(output, (name, ..))| {
            (Some(output.key) == route.rear && route.render_output(output)).then(|| name.clone())
        })
        .context(
            "This Blade’s audio port could not be verified. Check the output and refresh devices.",
        )
}

#[cfg(target_os = "linux")]
impl Port {
    pub(in crate::catalog::levels) fn pulse_name(self, name: &[u8]) -> bool {
        match self {
            Self::Speakers => matches!(name, b"analog-output-speaker" | b"[Out] Speaker"),
            Self::Headphones => matches!(
                name,
                b"analog-output-headphones"
                    | b"analog-output-headset"
                    | b"[Out] Headphones"
                    | b"[Out] Headset"
            ),
        }
    }
}

#[cfg(any(windows, target_os = "linux"))]
fn scan() -> Result<Vec<(Key, Port)>> {
    #[cfg(windows)]
    use super::backend::blade_ports;
    #[cfg(target_os = "linux")]
    use super::pulse::blade_ports;
    blade_ports()
}

#[cfg(any(windows, target_os = "linux"))]
pub(in crate::catalog) fn playback_ports(
    pid: u16,
    flow: crate::catalog::levels::Flow,
) -> Result<Option<Vec<(Key, Port)>>> {
    if !supported(pid) {
        return Ok(None);
    }
    ensure!(
        flow == crate::catalog::levels::Flow::Playback && host(panel::model_labels()) == Some(pid),
        "This Blade’s audio port could not be verified. Check the output and refresh devices."
    );
    scan().map(Some)
}

pub(in crate::catalog::levels) fn annotate(list: &mut List) {
    let Some(pid) = host(panel::model_labels()) else {
        return;
    };
    #[cfg(any(windows, target_os = "linux"))]
    let candidates = scan().unwrap_or_default();
    #[cfg(not(any(windows, target_os = "linux")))]
    let candidates = vec![];
    mark(list, pid, &candidates);
}

fn mark(list: &mut List, pid: u16, ports: &[(Key, Port)]) {
    for output in &mut list.available {
        // Require a single physical output for this port and a single
        // role per key. Never reclassify a Razer USB endpoint.
        output.blade = verified(ports, output.key)
            .filter(|_| output.pid.is_none())
            .map(|port| (pid, port));
    }
}

pub(in crate::catalog) fn verified(ports: &[(Key, Port)], key: Key) -> Option<Port> {
    let &(_, port) = ports.iter().find(|&&(k, _)| k == key)?;
    unique(ports, key, port).then_some(port)
}

fn unique(ports: &[(Key, Port)], key: Key, port: Port) -> bool {
    ports
        .iter()
        .filter(|&&(k, p)| k == key || p == port)
        .copied()
        .eq([(key, port)])
}

#[cfg(any(windows, target_os = "linux", test))]
#[derive(Clone, Copy, Debug)]
pub(super) struct Guard {
    pub key: Key,
    pub port: Port,
}
#[cfg(any(windows, target_os = "linux", test))]
impl Guard {
    pub(super) fn check(self, ports: &[(Key, Port)]) -> Result<()> {
        ensure!(
            unique(ports, self.key, self.port),
            "Audio devices changed. Refresh and choose the endpoint again."
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn requires_a_single_recognized_blade_model() {
        for (prefix, pid) in MODELS {
            let label = format!("Blade (RZ09-{}XX)", std::str::from_utf8(prefix).unwrap());
            assert_eq!(host([label.clone(), label.to_lowercase()]), Some(pid));
            assert_eq!(host([label, "RZ09-0000".to_owned()]), None);
        }
        assert_eq!(host(["Blade 18".into()]), None);
        assert_eq!(host(["RZ09-0528".into(), "RZ09-0529".into()]), None);
    }
    #[test]
    fn each_supported_blade_requires_its_own_matching_output_and_distinct_source() {
        use super::super::Route;
        use Port::*;
        let mut list = outputs::describe(&(
            "a".into(),
            vec![
                ("a".into(), "Speakers".into(), None),
                ("b".into(), "Headphones".into(), None),
                ("c".into(), "Monitor".into(), None),
            ],
        ))
        .unwrap();
        let [a, b, c] = ["a", "b", "c"].map(outputs::key);
        for (_, pid) in MODELS {
            let mut route = Route {
                pid,
                blade: Some(Speakers),
                rear: Some(a),
                source: Some(c),
                front: None,
            };
            mark(&mut list, pid, &[]);
            assert!(!route.ready(&list));
            mark(&mut list, pid, &[(a, Speakers), (b, Headphones)]);
            assert!(route.ready(&list));
            for source in [None, Some(a), Some(b)] {
                assert!(!Route { source, ..route }.ready(&list));
            }
            assert!(
                !Route {
                    blade: None,
                    ..route
                }
                .ready(&list)
            );
            assert!(
                !Route {
                    rear: Some(b),
                    ..route
                }
                .ready(&list)
            );
            mark(&mut list, pid, &[(a, Headphones)]);
            assert!(!route.ready(&list));
            route.blade = Some(Headphones);
            assert!(route.ready(&list));
            mark(&mut list, pid ^ 1, &[(a, Headphones)]);
            assert!(!route.ready(&list));
        }
    }
    #[test]
    fn app_streams_require_the_matching_blade_curve_and_current_physical_port() {
        use super::super::{Mix, Mode, Route, spatial};
        use Port::*;
        let [a, b] = ["a", "b"].map(outputs::key);
        let mut devices = (
            "a".into(),
            vec![
                ("a".into(), "Speakers".into(), None),
                ("b".into(), "Jack".into(), None),
            ],
        );
        for (_, pid) in MODELS {
            for (port, other, key, name) in [
                (Speakers, Headphones, a, "a"),
                (Headphones, Speakers, b, "b"),
            ] {
                let route = Route {
                    pid,
                    blade: Some(port),
                    rear: Some(key),
                    ..Default::default()
                };
                let mix = Mix {
                    headphones: Some(spatial::Plan {
                        enabled: false,
                        ..Default::default()
                    }),
                    blade: Some(port),
                    ..Default::default()
                };
                if cfg!(any(windows, target_os = "linux")) {
                    assert_eq!(route.processed_mode(mix).unwrap(), Mode::Live);
                } else {
                    assert!(route.processed_mode(mix).is_err());
                }
                for bad in [
                    Route {
                        blade: None,
                        ..route
                    },
                    Route {
                        blade: Some(other),
                        ..route
                    },
                    Route {
                        pid: 0x555,
                        ..route
                    },
                    Route {
                        source: Some(a),
                        ..route
                    },
                    Route {
                        front: Some(b),
                        ..route
                    },
                ] {
                    assert!(bad.processed_mode(mix).is_err());
                }
                assert_eq!(
                    resolve(route, &devices, &[(a, Speakers), (b, Headphones)]).unwrap(),
                    name
                );
                assert!(resolve(route, &devices, &[(key, other)]).is_err());
                assert!(resolve(route, &devices, &[(a, port), (b, port)]).is_err());
                devices.1.iter_mut().find(|d| d.0 == name).unwrap().2 = Some(0x555);
                assert!(resolve(route, &devices, &[(key, port)]).is_err());
                devices.1.iter_mut().find(|d| d.0 == name).unwrap().2 = None;
            }
        }
    }

    #[test]
    fn ambiguous_ports_unplug_and_headphone_replacement_invalidate_speakers() {
        use Port::*;
        let mut list = outputs::describe(&(
            "a".into(),
            vec![
                ("a".into(), "Speakers".into(), None),
                ("b".into(), "Speakers".into(), None),
                ("c".into(), "Speakers".into(), Some(0x548)),
            ],
        ))
        .unwrap();
        let [a, b, c] = ["a", "b", "c"].map(outputs::key);
        let guard = Guard {
            key: a,
            port: Speakers,
        };
        for bad in [
            vec![],
            vec![(b, Speakers)],
            vec![(a, Speakers), (b, Speakers)],
            vec![(a, Headphones)],
            vec![(a, Headphones), (a, Speakers)],
        ] {
            mark(&mut list, 0x2e1, &bad);
            assert_ne!(list.available[0].blade, Some((0x2e1, Speakers)));
            assert!(guard.check(&bad).is_err());
        }
        mark(&mut list, 0x2c5, &[(c, Speakers)]);
        assert!(list.available.iter().all(|o| o.blade.is_none()));
        let valid = [(a, Speakers), (b, Headphones)];
        mark(&mut list, 0x2c7, &valid);
        assert!(guard.check(&valid).is_ok());
        assert_eq!(list.available[0].blade, Some((0x2c7, Speakers)));
        assert_eq!(list.available[1].blade, Some((0x2c7, Headphones)));
    }
}
