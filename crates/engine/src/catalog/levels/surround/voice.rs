//! Foreground mic monitoring. The route is ephemeral and cannot come from a
//! profile, an imported shortcut or a previously selected default device.
use super::super::{Channel, Flow, PRODUCTS, binding};
use super::{Route, backend, outputs};
use anyhow::{Context, Result, ensure};

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub struct Plan {
    pub eq: [i8; 10],
    pub hz: [u16; 10],
    pub denoise: u8,
    pub clarity: u8,
    pub normalize: u8,
    /// None bypasses the gate. Zero is the lowest enabled threshold.
    pub gate: Option<u8>,
    /// Digital protection on the selected local route. The Seiren V2
    /// service's analog controls are not exposed as USB feature reports.
    pub limiter: bool,
    pub high_pass: bool,
}
impl Plan {
    pub(super) fn accepts(self, pid: u16) -> bool {
        if seiren_v2(pid) {
            return self
                == Self {
                    limiter: self.limiter,
                    high_pass: self.high_pass && pid == 0x542,
                    ..Self::default()
                };
        }
        !self.limiter && !self.high_pass
    }
    pub(super) fn valid(&self) -> bool {
        [
            self.denoise,
            self.clarity,
            self.normalize,
            self.gate.unwrap_or_default(),
        ]
        .iter()
        .all(|v| *v <= 100)
            && self
                .eq
                .iter()
                .zip(self.hz)
                .all(|(v, h)| (-12..=12).contains(v) && (*v == 0 || (20..=20000).contains(&h)))
    }
}
pub fn seiren_v2(pid: u16) -> bool {
    matches!(pid, 0x542 | 0x543)
}
pub fn supported(pid: u16) -> bool {
    seiren_v2(pid)
        || PRODUCTS.get(&pid).is_some_and(|p| {
            p.variant != "Other"
                && matches!(p.family, "Audio" | "Earbuds" | "Audio earphones")
                && !matches!(p.model, 1459 | 1465 | 2644 | 4130)
                && (binding(p, Flow::Capture)
                    .is_some_and(|b| b.tab == "Mic" && b.group == "Microphone")
                    || crate::catalog::microphone::known(pid))
        })
}
/// These combined sidetone events use a host service. Never substitute
/// dormant reports on the same device, or monitor over a native control.
pub fn local_sidetone(pid: u16) -> bool {
    use crate::catalog::{Control, sound::Setting as Sound, valkyrie::Setting as Kitty};
    matches!(
        pid,
        0x521 | 0x527 | 0x529 | 0x554 | 0x560 | 0x56d | 0x59f | 0x5b6
    ) && supported(pid)
        && !PRODUCTS[&pid].controls.iter().any(|field| {
            matches!(
                field,
                Control::Sidetone(_)
                    | Control::Sound(Sound::Sidetone | Sound::SideLevel)
                    | Control::Valkyrie(Kitty::Monitoring | Kitty::Sidetone(_))
            )
        })
}

/// A running monitor never substitutes a new endpoint after a disconnect.
#[cfg(any(windows, target_os = "macos"))]
pub(super) fn recheck(route: Route) -> Result<()> {
    choose(route, backend::list(route.pid, Flow::Capture)?)?;
    let list = outputs::describe(&backend::endpoints(Flow::Playback)?)?;
    ensure!(
        ready(route, &list),
        "Selected headset microphone disconnected"
    );
    Ok(())
}

pub fn route(pid: u16, input: &Channel, output: outputs::Key) -> Route {
    Route {
        rear: Some(output),
        ..input_route(pid, input)
    }
}
pub fn input_route(pid: u16, input: &Channel) -> Route {
    Route {
        pid,
        source: Some(outputs::key(&input.id)),
        ..Route::default()
    }
}
pub(super) fn ready(r: Route, list: &outputs::List) -> bool {
    supported(r.pid)
        && r.front.is_none()
        && r.blade.is_none()
        && r.source.is_some()
        && r.source != r.rear
        && list
            .available
            .iter()
            .filter(|o| Some(o.key) == r.rear)
            .map(|o| o.pid)
            .eq([Some(r.pid)])
}
#[cfg(target_os = "linux")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Identity {
    PulseIndex(u32),
    PipeWireSerial(u64),
}

#[derive(Debug, PartialEq)]
pub(super) struct Input {
    pub name: String,
    #[cfg(target_os = "linux")]
    pub identity: Identity,
}
fn choose(r: Route, inputs: Vec<Channel>) -> Result<Channel> {
    let mut selected = inputs
        .into_iter()
        .filter(|c| Some(outputs::key(&c.id)) == r.source);
    let ch = selected.next().context("The microphone disconnected.")?;
    ensure!(selected.next().is_none(), "Choose one microphone.");
    ensure!(ch.muted != Some(true), "Unmute the microphone first.");
    #[cfg(windows)]
    if let (Some(input), Some(output)) = (r.source, r.rear) {
        ensure!(
            crate::catalog::levels::monitor::permits_local(r.pid, input, output, ch.usb.sidetone),
            "Headset monitoring is active or could not be isolated. Check sidetone first."
        );
    }
    Ok(ch)
}
pub(super) fn resolve(r: Route) -> Result<Input> {
    let ch = choose(r, backend::list(r.pid, Flow::Capture)?)?;
    input(&ch.id)
}
pub(super) fn input(channel: &str) -> Result<Input> {
    #[cfg(windows)]
    let name = channel.rsplit_once('|').map(|(_, id)| id);
    #[cfg(target_os = "macos")]
    let name = channel.split_once(':').map(|(_, uid)| uid);
    #[cfg(target_os = "linux")]
    let (identity, name) = {
        let (prefix, order) = channel.rsplit_once(':').context("Invalid channel list")?;
        ensure!(!order.is_empty(), "Missing microphone channels");
        let (prefix, id) = prefix.rsplit_once(':').context("Invalid source")?;
        ensure!(
            id.starts_with("alsa_input.") && !id.ends_with(".monitor"),
            "Choose a hardware microphone."
        );
        // The native PipeWire backend's final number is an object serial.
        // Keep it to check the Pulse bridge's reply after a name lookup.
        let key = prefix.rsplit_once(':').context("Invalid source index")?.1;
        let identity = if prefix.starts_with("pipewire:") {
            Identity::PipeWireSerial(key.parse()?)
        } else {
            Identity::PulseIndex(key.parse()?)
        };
        (identity, Some(id))
    };
    let name = name
        .filter(|s| !s.is_empty())
        .context("Microphone ID unavailable")?
        .to_owned();
    Ok(Input {
        name,
        #[cfg(target_os = "linux")]
        identity,
    })
}
#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "linux")]
    #[test]
    fn pipewire_serial_cannot_be_used_as_a_pulse_source_index() -> Result<()> {
        let pulse = input("/sys/devices/usb:2:15:alsa_input.usb-Razer.mono:mono")?;
        let native = input(
            r#"pipewire:/sys/devices/usb:2:48:7254893010:alsa_input.usb-Razer.mono:["MONO"]"#,
        )?;
        assert_eq!(pulse.name, native.name);
        assert_eq!(pulse.identity, Identity::PulseIndex(15));
        assert_eq!(native.identity, Identity::PipeWireSerial(7254893010));
        assert!(input("pipewire:usb:2:3:bad:alsa_input.usb-Razer.mono:mono").is_err());
        assert!(input("pipewire:usb:2:3:4:alsa_output.usb-Razer.monitor:mono").is_err());
        assert!(input("pipewire:usb:2:3:4:alsa_input.usb-Razer.monitor:mono").is_err());
        assert!(input("usb:2:3:virtual.input:mono").is_err());
        Ok(())
    }

    #[test]
    fn seiren_filters_require_the_matching_v2_and_never_enable_sidetone() {
        let limiter = Plan {
            limiter: true,
            ..Plan::default()
        };
        let high_pass = Plan {
            high_pass: true,
            ..limiter
        };
        for pid in PRODUCTS.keys().copied() {
            assert_eq!(limiter.accepts(pid), matches!(pid, 0x542 | 0x543));
            assert_eq!(high_pass.accepts(pid), pid == 0x542);
            if seiren_v2(pid) {
                assert!(supported(pid) && !local_sidetone(pid));
                assert!(
                    !Plan {
                        denoise: 1,
                        ..limiter
                    }
                    .accepts(pid)
                );
            }
        }
    }

    #[test]
    fn core_audio_sidetone_requires_the_selected_headsets_usb_arrival() -> Result<()> {
        use crate::catalog::units::{Scope, Unit};

        let pid = 0x560;
        let first = Unit::new(pid, b"left", 1);
        let second = Unit::new(pid, b"right", 1);
        let output = |uid: &str, parent| {
            let model = outputs::core_audio_pid("USB:1532:0560", uid, |engine| {
                assert_eq!(engine, uid);
                parent
            });
            (uid.into(), "Headphones".into(), model)
        };
        let route = |uid| Route {
            pid,
            source: Some(outputs::key("mic")),
            rear: Some(outputs::key(uid)),
            ..Route::default()
        };
        for (owner, other) in [(first, second), (second, first)] {
            let list = Scope::Device(owner).run(|| {
                outputs::describe(&(
                    "default".into(),
                    vec![output("default", Some(other)), output("own", Some(owner))],
                ))
            })?;
            assert_eq!(list.active, outputs::key("default"));
            assert_eq!(list.available.len(), 2);
            assert!(ready(route("own"), &list));
            assert!(!ready(route("default"), &list));
        }
        for parent in [
            None,
            Some(second),
            Some(Unit::new(pid, b"left", 2)),
            Some(Unit::new(0x56d, b"left", 1)),
        ] {
            // A single output would otherwise be auto-selected by the editor.
            let list = Scope::Device(first)
                .run(|| outputs::describe(&("only".into(), vec![output("only", parent)])))?;
            assert!(!ready(route("only"), &list));
            assert!(!route("only").render_output(&list.available[0]));
        }
        Ok(())
    }

    #[test]
    fn local_sidetone_requires_a_matching_unique_headset_and_excludes_all_native_models() {
        let mut local = PRODUCTS
            .keys()
            .copied()
            .filter(|&pid| local_sidetone(pid))
            .collect::<Vec<_>>();
        local.sort_unstable();
        assert_eq!(
            local,
            [0x521, 0x527, 0x529, 0x554, 0x560, 0x56d, 0x59f, 0x5b6]
        );
        for pid in local {
            let mut list = outputs::describe(&(
                "headset".into(),
                vec![("headset".into(), "Headphones".into(), Some(pid))],
            ))
            .unwrap();
            let selected = Route {
                pid,
                source: Some(outputs::key("mic")),
                rear: Some(outputs::key("headset")),
                ..Route::default()
            };
            assert!(ready(selected, &list));
            assert!(!ready(
                Route {
                    source: selected.rear,
                    ..selected
                },
                &list
            ));
            list.available.push(list.available[0].clone());
            assert!(!ready(selected, &list));
            list.available.pop();
            list.available[0].pid = Some(0x533);
            assert!(!ready(selected, &list));
            list.available[0].pid = None;
            assert!(!ready(selected, &list));
            list.available.clear();
            assert!(!ready(selected, &list));
        }
    }

    #[cfg(windows)]
    #[test]
    fn headset_monitor_status_guards_the_exact_mic_and_output_not_the_app_cable() {
        use crate::catalog::levels::monitor::{Reading, Status};
        for pid in [0x560, 0x56d, 0x59f, 0x5b6] {
            let mut ch = Channel {
                usb: Default::default(),
                id: "usb|capture".into(),
                label: "Mic".into(),
                levels: vec![0.5],
                muted: Some(false),
            };
            let output = [4; 32];
            let r = route(pid, &ch, output);
            let reported = |muted| {
                Some(Status::Verified(Reading::simulated(
                    pid,
                    r.source.unwrap(),
                    output,
                    muted,
                    -24.,
                )))
            };
            for bad in [reported(false), Some(Status::Ambiguous), None] {
                ch.usb.sidetone = bad;
                assert!(choose(r, vec![ch.clone()]).is_err());
                assert!(choose(input_route(pid, &ch), vec![ch.clone()]).is_ok());
            }
            ch.usb.sidetone = reported(true);
            assert!(choose(r, vec![ch.clone()]).is_ok());
            assert!(choose(route(pid, &ch, [5; 32]), vec![ch.clone()]).is_err());
            ch.usb.sidetone = Some(Status::Unavailable);
            assert!(choose(r, vec![ch]).is_ok());
        }
    }

    #[test]
    fn microphone_must_be_selected_unique_unmuted_and_still_connected() {
        let ch = Channel {
            usb: Default::default(),
            id: "chosen".into(),
            label: "Mic".into(),
            levels: vec![0.5],
            muted: Some(false),
        };
        let r = route(1398, &ch, [7; 32]);
        assert!(supported(1398));
        assert!(!supported(1459));
        assert!(choose(r, vec![]).is_err());
        assert!(choose(r, vec![ch.clone(), ch.clone()]).is_err());
        assert!(
            choose(
                r,
                vec![Channel {
                    muted: Some(true),
                    ..ch.clone()
                }]
            )
            .is_err()
        );
        assert!(
            choose(
                r,
                vec![Channel {
                    id: "default".into(),
                    ..ch.clone()
                }]
            )
            .is_err()
        );
        let mut hardware = ch.clone();
        hardware.muted = Some(true);
        hardware.usb.mute = true;
        assert!(hardware.system_mute().is_none());
        assert!(choose(r, vec![hardware]).is_err());
        assert_eq!(choose(r, vec![ch.clone()]).unwrap(), ch);
    }
}
