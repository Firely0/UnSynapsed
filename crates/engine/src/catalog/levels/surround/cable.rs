//! Installed, paired virtual devices. One direction per cable. Endpoint
//! identities and labels stay in memory for this session only.
//! https://vb-audio.com/Cable/
//! https://github.com/ExistentialAudio/BlackHole
use super::*;
use crate::catalog::levels::{Channel, Flow, PRODUCTS};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::catalog) struct Port {
    pub adapter: String,
    pub id: String,
    pub label: String,
    pub flow: Flow,
    pub default_output: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cable {
    render: Port,
    capture: Port,
}

const CHANGED: &str = "Audio devices changed. Refresh and choose the endpoint again.";

impl Cable {
    #[cfg(feature = "test-support")]
    pub fn simulated() -> Self {
        let port = |flow: Flow| Port {
            adapter: "virtual-test-only".into(),
            default_output: false,
            flow,
            id: flow.label().into(),
            label: format!("Test {}", flow.label()),
        };
        Self {
            render: port(Flow::Playback),
            capture: port(Flow::Capture),
        }
    }

    pub fn input(&self) -> &str {
        &self.capture.label
    }
    pub fn output(&self) -> &str {
        &self.render.label
    }
    pub fn available(&self, flow: Flow) -> bool {
        // Avoid sharing a call input with unrelated system playback.
        flow == Flow::Playback || !self.render.default_output
    }
    pub fn overlaps(&self, other: &Self) -> bool {
        self.render.adapter == other.render.adapter
            || self.render.id == other.render.id
            || self.capture.id == other.capture.id
    }
    pub(super) fn verified_target(&self, flow: Flow) -> Result<&str> {
        self.verify(flow, &scan()?)?;
        Ok(match flow {
            Flow::Capture => &self.capture.id,
            Flow::Playback => &self.render.id,
        })
    }
    fn verify(&self, flow: Flow, now: &[Self]) -> Result<()> {
        ensure!(
            self.available(flow) && now.iter().filter(|c| self.overlaps(c)).eq([self]),
            CHANGED
        );
        Ok(())
    }
}

fn pairs(ports: &[Port]) -> Vec<Cable> {
    let unique = |p: &Port| {
        !p.adapter.is_empty()
            && !p.id.is_empty()
            && !p.id.contains('\0')
            && !p.label.trim().is_empty()
            && p.label.chars().count() <= 160
            && !p.label.chars().any(char::is_control)
            && ports
                .iter()
                .filter(|q| p.flow == q.flow && (p.id == q.id || p.adapter == q.adapter))
                .count()
                == 1
    };
    ports
        .iter()
        .filter(|p| p.flow == Flow::Playback && unique(p))
        .filter_map(|render| {
            let capture = ports
                .iter()
                .find(|p| p.adapter == render.adapter && p.flow == Flow::Capture && unique(p))?;
            // Core Audio represents both directions of a duplex device
            // with one UID. Windows MMDevice IDs must be distinct.
            if cfg!(windows) && capture.id == render.id {
                return None;
            }
            Some(Cable {
                render: render.clone(),
                capture: capture.clone(),
            })
        })
        .collect()
}

// Check the complete adapter before considering its format. A mono,
// multichannel or temporarily unreadable sibling can still carry system
// playback to the same call input.
#[cfg(windows)]
fn stereo_pairs(ports: &[Port], channels: impl Fn(&str) -> Option<u16>) -> Vec<Cable> {
    pairs(ports)
        .into_iter()
        .filter(|c| channels(&c.render.id) == Some(2))
        .collect()
}

/// Read device properties only. Opening audio is a separate user action.
pub fn scan() -> Result<Vec<Cable>> {
    if crate::TEST_SUPPORT {
        return Ok(vec![]);
    }
    let ports = backend::cable_ports()?;
    #[cfg(windows)]
    let cables = stereo_pairs(&ports, native::channels);
    #[cfg(target_os = "macos")]
    let cables = pairs(&ports);
    Ok(cables)
}

pub(super) struct Guard {
    route: Route,
    flow: Flow,
    cable: Cable,
    input: AtomicBool,
    output: AtomicBool,
}

fn playback(route: Route, channels: &[Channel]) -> Result<String> {
    let mut matching = channels.iter().filter_map(|c| {
        #[cfg(windows)]
        let (_, id) = c.id.rsplit_once('|')?;
        #[cfg(target_os = "macos")]
        let (_, id) = c.id.split_once(':')?;
        (!id.is_empty() && Some(outputs::key(id)) == route.rear).then_some(id)
    });
    let id = matching.next().context(CHANGED)?;
    ensure!(matching.next().is_none(), CHANGED);
    Ok(id.to_owned())
}

impl Guard {
    fn new(route: Route, mix: Mix, cable: Cable) -> Result<Self> {
        let flow = match (mix.mic, mix.headphones, route.source, route.rear) {
            (Some(_), None, Some(_), None) if voice::supported(route.pid) => Flow::Capture,
            (None, Some(_), None, Some(_))
                if PRODUCTS.get(&route.pid).is_some_and(|p| {
                    !p.bluetooth && matches!(p.family, "Audio" | "Audio earphones" | "Earbuds")
                }) =>
            {
                Flow::Playback
            }
            _ => bail!("Choose a connected headset input or output."),
        };
        ensure!(
            route.front.is_none()
                && route.blade.is_none()
                && mix.blade.is_none()
                && mix.valid_for(route.pid)
                && !mix.mute
                && mix.delay == 0
                && cable.available(flow),
            "Check the selected audio device and levels."
        );
        Ok(Self {
            route,
            flow,
            cable,
            input: AtomicBool::new(false),
            output: AtomicBool::new(false),
        })
    }
    pub(super) fn tick(&self, input: bool) {
        let counter = if input { &self.input } else { &self.output };
        counter.store(true, Ordering::Release);
    }
    fn ready(&self) -> bool {
        self.input.load(Ordering::Acquire) && self.output.load(Ordering::Acquire)
    }
    pub(super) fn check(&self) -> Result<()> {
        ensure!(
            self.input.swap(false, Ordering::AcqRel) & self.output.swap(false, Ordering::AcqRel),
            PREVIEW_FAILED
        );
        Ok(())
    }
    // A successful CPAL play request alone is insufficient. Both sides
    // must advance while muted, then pass the identity checks again.
    pub(super) fn prime(&self, bus: &Shared) -> Result<()> {
        let start = Instant::now();
        while !self.ready() && !bus.stopped() {
            ensure!(start.elapsed() < Duration::from_secs(2), PREVIEW_FAILED);
            thread::park_timeout(Duration::from_millis(10));
        }
        if !bus.stopped() {
            self.check()?;
            self.resolve()?;
        }
        Ok(())
    }
    pub(super) fn resolve(&self) -> Result<Endpoints> {
        self.cable.verify(self.flow, &scan()?)?;
        #[cfg(windows)]
        ensure!(crate::foreground::on_console(), PREVIEW_FAILED);
        let (source, rear) = match self.flow {
            Flow::Capture => (
                Source::Microphone(voice::resolve(self.route)?),
                self.cable.render.id.clone(),
            ),
            Flow::Playback => {
                let channels = backend::list(self.route.pid, Flow::Playback)?;
                let output = playback(self.route, &channels)?;
                ensure!(output != self.cable.render.id, CHANGED);
                (Source::SelectedInput(self.cable.capture.id.clone()), output)
            }
        };
        Ok(Endpoints {
            front: None,
            rear,
            source: Some(source),
        })
    }
}

impl Session {
    /// No route is synthesized from the system default or from a profile.
    pub fn start_processed(route: Route, profile: String, mix: Mix, cable: Cable) -> Result<Self> {
        let guard = Guard::new(route, mix, cable)?;
        let mode = if guard.flow == Flow::Capture {
            Mode::Mic
        } else {
            Mode::Live
        };
        Self::spawn(route, profile, mix, mode, move |mut bus| {
            // Keep the call cable out of shortcuts and stand playback
            // switches from the final default check through stream teardown.
            let _mic = (guard.flow == Flow::Capture)
                .then(|| outputs::reservation::capture(outputs::key(&guard.cable.render.id)))
                .transpose()?;
            let endpoints = guard.resolve()?;
            if bus.stopped() {
                return Ok(());
            }
            bus.cable = Some(Arc::new(guard));
            play(endpoints, bus, mode)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn ports() -> [Port; 2] {
        [Flow::Playback, Flow::Capture].map(|flow| Port {
            flow,
            id: flow.label().into(),
            label: "Cable".into(),
            adapter: "virtual-1".into(),
            default_output: false,
        })
    }

    #[test]
    #[cfg(windows)]
    fn a_non_stereo_or_unreadable_sibling_cannot_hide_a_default_output() {
        let mut ports = ports().to_vec();
        let cable = stereo_pairs(&ports, |_| Some(2)).pop().unwrap();
        assert!(cable.available(Flow::Capture));
        assert!(stereo_pairs(&ports, |_| None).is_empty());
        assert!(stereo_pairs(&ports, |_| Some(8)).is_empty());

        ports.push(Port {
            id: "Other playback".into(),
            default_output: true,
            ..ports[0].clone()
        });
        for channels in [None, Some(1), Some(8)] {
            let check = |id: &str| {
                if id == "Other playback" {
                    channels
                } else {
                    Some(2)
                }
            };
            let now = stereo_pairs(&ports, check);
            assert!(now.is_empty());
            assert!(cable.verify(Flow::Capture, &now).is_err());
        }
        ports[2].adapter = "Other adapter".into();
        assert_eq!(stereo_pairs(&ports, |_| Some(2)), [cable]);
    }

    #[test]
    fn one_unambiguous_pair_survives_only_an_unchanged_adapter_and_endpoints() {
        let ports = ports();
        let cable = pairs(&ports).pop().unwrap();
        for flow in [Flow::Capture, Flow::Playback] {
            cable.verify(flow, &pairs(&ports)).unwrap();
            assert!(cable.verify(flow, &[]).is_err());
            for index in [0, 1] {
                let mut duplicate = ports.to_vec();
                duplicate.push(duplicate[index].clone());
                assert!(pairs(&duplicate).is_empty());
                let mut changed = ports.clone();
                changed[index].id.push('2');
                assert!(cable.verify(flow, &pairs(&changed)).is_err());
                changed[index].adapter.push('2');
                assert!(pairs(&changed).is_empty());
            }
        }
        let mut defaults = ports;
        defaults[0].default_output = true;
        let new = pairs(&defaults);
        assert!(new[0].available(Flow::Playback) && !new[0].available(Flow::Capture));
        assert!(cable.verify(Flow::Capture, &new).is_err());
    }

    #[test]
    fn cable_capture_is_explicit_and_does_not_extend_preview() {
        let cable = pairs(&ports()).pop().unwrap();
        let route = Route {
            pid: 0x555,
            source: Some([1; 32]),
            ..Default::default()
        };
        let mix = Mix {
            mic: Some(Default::default()),
            ..Default::default()
        };
        assert!(Guard::new(route, Mix::default(), cable.clone()).is_err());
        assert!(
            Guard::new(
                Route {
                    rear: Some([2; 32]),
                    ..route
                },
                mix,
                cable.clone()
            )
            .is_err()
        );
        assert!(
            Guard::new(
                Route {
                    source: None,
                    ..route
                },
                mix,
                cable.clone()
            )
            .is_err()
        );
        let mut bus = Shared::new(mix);
        assert_eq!(bus.duration(Mode::Mic), Some(Duration::from_secs(60)));
        bus.cable = Some(Arc::new(Guard::new(route, mix, cable).unwrap()));
        assert_eq!(bus.duration(Mode::Mic), None);
        bus.stop();
        assert!(bus.stopped());
    }

    #[test]
    fn both_virtual_and_usb_callbacks_must_keep_advancing() {
        let pair = pairs(&ports()).pop().unwrap();
        let route = Route {
            pid: 0x555,
            source: Some([4; 32]),
            ..Default::default()
        };
        let guard = Guard::new(
            route,
            Mix {
                mic: Some(Default::default()),
                ..Default::default()
            },
            pair,
        )
        .unwrap();
        for callbacks in [
            vec![],
            vec![true],
            vec![false],
            vec![false, true],
            vec![true, false],
            vec![],
        ] {
            for &input in &callbacks {
                guard.tick(input);
            }
            assert_eq!(guard.ready(), callbacks.len() == 2);
            assert_eq!(guard.check().is_ok(), callbacks.len() == 2);
        }
    }

    #[test]
    fn playback_rejects_ambiguous_outputs_and_a_replacement_with_the_same_label() {
        let route = Route {
            pid: 0x555,
            rear: Some(outputs::key("chosen")),
            ..Default::default()
        };
        let row = |name| Channel {
            id: format!("usb:adapter|{name}"),
            label: "Headphones".into(),
            levels: vec![0.5],
            muted: Some(false),
            usb: Default::default(),
        };
        #[cfg(target_os = "macos")]
        let row = |name| Channel {
            id: format!("2:{name}"),
            ..row(name)
        };
        assert_eq!(
            playback(route, &[row("other"), row("chosen")]).unwrap(),
            "chosen"
        );
        assert!(playback(route, &[row("chosen"), row("chosen")]).is_err());
        assert!(playback(route, &[row("other")]).is_err());
    }
}
