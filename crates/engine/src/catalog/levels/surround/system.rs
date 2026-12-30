//! User-started, desktop-wide headphone rendering. The route is independent
//! of device profiles and can be used with any physical headphone output.
//! A profile load, game launch or app restart never starts capture.
#[cfg(windows)]
pub mod apps;
#[cfg(target_os = "macos")]
pub use super::native::Player;
use super::{
    Mix, Mode, Route, Session,
    outputs::{self, Key, List},
    spatial,
};
use anyhow::{Context, Result, ensure};
use std::{
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, AtomicU8, AtomicU16, Ordering},
    },
    time::{Duration, Instant},
};

/// Canonical PCM ordering, before headphone processing. The last four
/// lanes require declared top-front and top-back pairs in a 7.1.4 source.
pub const CHANNELS: [&str; 12] = [
    "FL", "FR", "C", "LFE", "BL", "BR", "SL", "SR", "TFL", "TFR", "TBL", "TBR",
];

/// Keep an uncertain restore distinguishable from an ordinary open error,
/// even when the worker completes outside the audio settings page.
#[derive(Debug)]
pub struct RestoreError(std::borrow::Cow<'static, str>);

impl RestoreError {
    pub const OUTPUT: Self = Self(std::borrow::Cow::Borrowed(
        "The previous default audio output could not be restored.",
    ));
    #[cfg(target_os = "linux")]
    pub(super) const STREAMS: Self = Self(std::borrow::Cow::Borrowed(
        "Some playback streams could not be restored.",
    ));
    pub(super) const WORKER: Self = Self(std::borrow::Cow::Borrowed(
        "Speaker playback ended unexpectedly.",
    ));
    #[cfg(windows)]
    pub(in crate::catalog) fn rollback(error: &anyhow::Error) -> Self {
        Self(format!("{error}. Could not confirm the old audio device.").into())
    }
}

impl std::fmt::Display for RestoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for RestoreError {}

/// Indices in CHANNELS for each directional speaker in spatial::POINTS.
/// Clockwise from the center, then the upper ring. LFE is nondirectional.
pub const SPEAKER_CHANNELS: [usize; 11] = [2, 1, 7, 5, 4, 6, 0, 9, 11, 10, 8];

/// Only the PipeWire bridge can create an output tied to our session.
/// Its command-line helper is optional for existing playback monitors.
#[cfg(target_os = "linux")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TemporaryOutput {
    Available,
    Unsupported,
    MissingSocket,
    MissingTool,
}

/// Core Audio channel assignments for the verified BlackHole device.
/// One-based in Audio MIDI Setup, in CHANNELS order. Zero means unassigned.
#[cfg(target_os = "macos")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Loopback {
    pub lanes: [u8; 12],
    /// With no speaker names, the user must configure the first eight lanes.
    pub manual: bool,
}

pub struct Choices {
    pub outputs: List,
    /// Only endpoints with a known playback capture path may be selected.
    /// PipeWire supplies the source itself when the session starts.
    pub sources: Vec<(Key, u16)>,
    #[cfg(target_os = "linux")]
    pub temporary: TemporaryOutput,
    #[cfg(target_os = "macos")]
    pub direct: Vec<Key>,
    /// Property-only eligibility. This does not enumerate running apps.
    #[cfg(target_os = "macos")]
    pub player_sources: Vec<Key>,
    /// Only offered for a verified virtual input, regardless of its name.
    #[cfg(target_os = "macos")]
    pub loopback: Option<(Key, Loopback)>,
    /// Playback devices whose front pair can receive the headphone mix.
    pub redirect_targets: Vec<Key>,
}
impl Choices {
    /// A remembered output still needs a current, supported speaker map.
    pub fn output_allowed(&self, key: Key) -> bool {
        self.redirect_targets.contains(&key)
            && self.outputs.available.iter().any(|entry| entry.key == key)
    }
}
fn playback_devices() -> Result<outputs::Endpoints> {
    #[cfg(target_os = "linux")]
    {
        Ok(super::pulse::devices()?.endpoints)
    }
    #[cfg(not(target_os = "linux"))]
    {
        super::backend::endpoints(crate::catalog::levels::Flow::Playback)
    }
}

pub fn choices() -> Result<Choices> {
    #[cfg(target_os = "linux")]
    let super::pulse::Devices {
        endpoints: devices,
        sources,
        redirect_targets,
        pipewire,
    } = super::pulse::devices()?;
    #[cfg(not(target_os = "linux"))]
    let devices = playback_devices()?;
    let outputs = outputs::describe(&devices)?;
    #[cfg(windows)]
    let sources: Vec<_> = devices
        .1
        .iter()
        .filter_map(|(id, _, _)| Some((outputs::key(id), super::native::channels(id)?)))
        .collect();
    // The WASAPI mix parser requires FL and FR in the first two lanes.
    // Reuse that check instead of accepting every enumerated endpoint.
    #[cfg(windows)]
    let redirect_targets = sources
        .iter()
        .filter_map(|&(key, n)| (n <= 8).then_some(key))
        .collect();
    #[cfg(target_os = "macos")]
    let mut loopback = None;
    #[cfg(target_os = "macos")]
    let sources = devices
        .1
        .iter()
        .filter_map(|(id, _, _)| {
            let (channels, layout) = super::native::channels(id)?;
            let key = outputs::key(id);
            if let Some(order) = layout {
                loopback = Some((key, order));
            }
            Some((key, channels))
        })
        .collect();
    #[cfg(target_os = "macos")]
    let direct = devices
        .1
        .iter()
        .filter(|(id, _, _)| super::native::direct_stereo(id))
        .map(|(id, _, _)| outputs::key(id))
        .collect();
    #[cfg(target_os = "macos")]
    let player_sources = devices
        .1
        .iter()
        .filter(|(id, _, _)| super::native::player_source(id))
        .map(|(id, _, _)| outputs::key(id))
        .collect();
    #[cfg(target_os = "macos")]
    let redirect_targets = devices
        .1
        .iter()
        .filter(|(id, _, _)| super::native::redirect_target(id))
        .map(|(id, _, _)| outputs::key(id))
        .collect();
    Ok(Choices {
        outputs,
        sources,
        #[cfg(target_os = "linux")]
        temporary: super::pulse::temporary_output(pipewire),
        #[cfg(target_os = "macos")]
        direct,
        #[cfg(target_os = "macos")]
        player_sources,
        #[cfg(target_os = "macos")]
        loopback,
        redirect_targets,
    })
}

/// Called only by the explicit app picker. A selection is tied to one
/// running application and one output. Names are for display only.
#[cfg(target_os = "macos")]
pub fn players(source: Key) -> Result<Vec<Player>> {
    let devices = playback_devices()?;
    outputs::describe(&devices)?;
    let mut sources = devices.1.iter().filter(|d| outputs::key(&d.0) == source);
    let id = &sources.next().context("Speaker disconnected")?.0;
    ensure!(sources.next().is_none(), "Ambiguous speaker route");
    super::native::players(id)
}

/// Opaque render endpoint IDs from a single explicit refresh. Only the
/// system-wide choice binds the route to that refresh's active default.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Selection {
    pub source: Option<Key>,
    pub output: Key,
    pub take_default: Option<Key>,
    /// Separate, non-persistent permission for a self-excluding stereo tap.
    #[cfg(target_os = "macos")]
    pub direct_stereo: bool,
    /// Recheck the complete BlackHole layout shown in the picker at Start.
    #[cfg(target_os = "macos")]
    pub loopback: Option<Loopback>,
}

impl Selection {
    pub fn valid(self, list: &List) -> bool {
        let found = |key| list.available.iter().any(|d| d.key == key);
        #[cfg(target_os = "macos")]
        if self.direct_stereo {
            return self.loopback.is_none()
                && self.take_default.is_none()
                && self.source == Some(self.output)
                && found(self.output);
        }
        found(self.output)
            && self.take_default.is_none_or(|key| key == list.active)
            && match self.source {
                None => cfg!(target_os = "linux"),
                Some(key) => key != self.output && found(key),
            }
    }
    fn resolve(self, devices: &outputs::Endpoints) -> Result<(Option<String>, String)> {
        ensure!(
            self.valid(&outputs::describe(devices)?),
            "Audio devices changed. Refresh and choose the endpoint again."
        );
        let name = |id| {
            devices
                .1
                .iter()
                .find(|d| outputs::key(&d.0) == id)
                .map(|d| d.0.clone())
                .context("Speaker disconnected")
        };
        Ok((self.source.map(name).transpose()?, name(self.output)?))
    }
}

/// Local ten-band curves for headphones. They do not select a firmware
/// preset or change a headset's EQ. Keep the listener's custom curve
/// independently so browsing presets is reversible.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Preset {
    Flat,
    Music,
    Movie,
    Game,
    Custom,
}
impl Preset {
    pub const ALL: [Self; 5] = [
        Self::Flat,
        Self::Music,
        Self::Movie,
        Self::Game,
        Self::Custom,
    ];
    pub fn label(self) -> &'static str {
        match self {
            Self::Flat => "Flat",
            Self::Music => "Music",
            Self::Movie => "Movie",
            Self::Game => "Game",
            Self::Custom => "Custom",
        }
    }
    pub fn curve(self, custom: [i8; 10]) -> [i8; 10] {
        match self {
            Self::Flat => [0; 10],
            Self::Music => [2, 2, 1, 0, -1, 0, 0, 1, 2, 1],
            Self::Movie => [2, 2, 0, -1, -1, 1, 2, 1, 0, 0],
            Self::Game => [-3, -2, -1, -1, 0, 1, 2, 2, 1, 0],
            Self::Custom => custom,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Settings {
    pub plan: spatial::Plan,
    pub preset: Preset,
    pub volume: u8,
    /// Derive ambience only during stereo passages. Never show synthesized
    /// content as measured LFE, surrounds or other discrete channels.
    pub expand: bool,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            plan: Default::default(),
            preset: Preset::Flat,
            volume: 70,
            expand: false,
        }
    }
}
impl Settings {
    pub fn valid(&self) -> bool {
        self.plan.valid() && self.mix().valid()
    }
    fn mix(self) -> Mix {
        Mix {
            headphones: Some(spatial::Plan {
                eq: self.preset.curve(self.plan.eq),
                ..self.plan
            }),
            master: self.volume,
            rear: 100,
            ..Mix::default()
        }
    }
}

#[derive(Default)]
pub(super) struct Meters {
    pub(super) solo: Option<usize>,
    pub(super) test_heights: bool,
    /// Completed preview buffers, expressed at the selected output's rate.
    pub(super) preview_ms: std::sync::atomic::AtomicU32,
    #[cfg(target_os = "macos")]
    pub(super) loopback: Option<Loopback>,
    #[cfg(target_os = "macos")]
    pub(super) unmapped_channels: AtomicBool,
    #[cfg(target_os = "linux")]
    pub(super) streams: super::StreamRoutes,
    #[cfg(target_os = "linux")]
    pub(super) temporary_source: OnceLock<Key>,
    #[cfg(any(windows, target_os = "macos"))]
    pub(super) rendering: AtomicBool,
    channels: AtomicU8,
    source_mask: AtomicU16,
    peaks: [AtomicU8; 12],
    pub(super) expand: AtomicBool,
}
impl Meters {
    pub(super) fn set_map(&self, present: [bool; 12]) {
        let mut mask = 0u16;
        for (i, assigned) in present.iter().enumerate() {
            mask |= u16::from(*assigned) << i;
        }
        self.source_mask.store(mask, Ordering::Release);
        self.channels
            .store(mask.count_ones() as u8, Ordering::Release);
    }
    // Called once per audio buffer, never on each sample.
    pub(super) fn publish(&self, block: [f32; 12]) {
        for (slot, sample) in self.peaks.iter().zip(block) {
            // A value of 1 on the meter includes peaks down to -60 dBFS.
            if sample >= 0.001 {
                slot.fetch_max((sample * 100.).ceil().min(100.) as u8, Ordering::Relaxed);
            }
        }
    }
    fn take(&self) -> [u8; 12] {
        self.peaks.each_ref().map(|v| v.swap(0, Ordering::Relaxed))
    }
}

pub struct Playback {
    session: Session,
    meters: Arc<Meters>,
    stopping_since: OnceLock<Instant>,
}

impl Playback {
    /// Play a low-level identification pulse for each position through
    /// the selected output. Never open a capture or change any defaults.
    pub fn test(output: Key, settings: Settings) -> Result<Self> {
        Self::audition(output, settings, None, false)
    }
    pub fn test_heights(output: Key, settings: Settings) -> Result<Self> {
        Self::audition(output, settings, None, true)
    }
    pub fn test_channel(output: Key, settings: Settings, index: usize) -> Result<Self> {
        ensure!(
            index < CHANNELS.len(),
            "Check the speaker volumes and the selected outputs."
        );
        Self::audition(output, settings, Some(index), index >= 8)
    }
    pub fn solo(&self) -> Option<usize> {
        self.meters.solo
    }
    fn audition(
        output: Key,
        settings: Settings,
        solo: Option<usize>,
        test_heights: bool,
    ) -> Result<Self> {
        ensure!(
            settings.valid(),
            "Check the speaker volumes and the selected outputs."
        );
        let meters = Arc::new(Meters {
            solo,
            test_heights,
            ..Meters::default()
        });
        let monitor = meters.clone();
        let route = Route {
            rear: Some(output),
            ..Default::default()
        };
        let session = Session::spawn(
            route,
            String::new(),
            settings.mix(),
            Mode::Test,
            move |mut bus| {
                let devices = playback_devices()?;
                outputs::describe(&devices)?;
                let rear = devices
                    .1
                    .into_iter()
                    .find(|d| outputs::key(&d.0) == output)
                    .context("Speaker disconnected")?
                    .0;
                if bus.stopped() {
                    return Ok(());
                }
                bus.meters = Some(monitor);
                super::play(
                    super::Endpoints {
                        front: None,
                        rear,
                        source: None,
                    },
                    bus,
                    Mode::Test,
                )
            },
        )?;
        Ok(Self {
            session,
            meters,
            stopping_since: OnceLock::new(),
        })
    }
    pub fn testing(&self) -> bool {
        self.session.mode == Mode::Test
    }
    #[cfg(target_os = "linux")]
    pub fn streams(&self) -> &super::StreamRoutes {
        &self.meters.streams
    }
    pub fn start(choice: Selection, settings: Settings) -> Result<Self> {
        Self::start_session(choice, settings, move |source, output, bus| {
            #[cfg(target_os = "linux")]
            {
                match source {
                    Some(source) => {
                        super::pulse::existing(source, output, bus, choice.take_default)
                    }
                    None => super::pulse::system(output, bus, choice.take_default),
                }
            }
            #[cfg(any(windows, target_os = "macos"))]
            {
                super::native::system(
                    source.context("Speaker disconnected")?,
                    output,
                    bus,
                    choice.take_default,
                )
            }
        })
    }

    #[cfg(target_os = "macos")]
    pub fn start_player(choice: Selection, settings: Settings, player: Player) -> Result<Self> {
        ensure!(
            choice.take_default.is_none() && choice.loopback.is_none(),
            "Audio devices changed. Refresh and choose the endpoint again."
        );
        Self::start_session(choice, settings, move |source, output, bus| {
            super::native::play_player(
                &source.context("Speaker disconnected")?,
                &output,
                &bus,
                &player,
            )
        })
    }

    /// Redirect only a verified single player. Its original output is
    /// silenced by the private tap while this listener is running.
    #[cfg(target_os = "macos")]
    pub fn redirect_player(choice: Selection, settings: Settings, player: Player) -> Result<Self> {
        ensure!(
            choice.take_default.is_none()
                && !choice.direct_stereo
                && choice.loopback.is_none()
                && choice.source.is_some_and(|source| source != choice.output),
            "Audio devices changed. Refresh and choose the endpoint again."
        );
        Self::start_session(choice, settings, move |source, output, bus| {
            super::native::redirect_player(
                &source.context("Speaker disconnected")?,
                &output,
                &bus,
                &player,
            )
        })
    }

    fn start_session(
        choice: Selection,
        settings: Settings,
        play: impl FnOnce(Option<String>, String, super::Shared) -> Result<()> + Send + 'static,
    ) -> Result<Self> {
        let mix = settings.mix();
        ensure!(
            settings.valid(),
            "Check the speaker volumes and the selected outputs."
        );
        let meters = Arc::new(Meters {
            expand: AtomicBool::new(settings.expand),
            #[cfg(target_os = "macos")]
            loopback: choice.loopback,
            ..Meters::default()
        });
        let monitor = meters.clone();
        let route = Route {
            source: choice.source,
            rear: Some(choice.output),
            ..Route::default()
        };
        let session = Session::spawn(route, String::new(), mix, Mode::Live, move |mut bus| {
            let devices = playback_devices()?;
            let (source, output) = choice.resolve(&devices)?;
            if bus.stopped() {
                return Ok(());
            }
            #[cfg(target_os = "linux")]
            if source.is_none() {
                monitor.set_map(std::array::from_fn(|i| i < 8));
            }
            bus.meters = Some(monitor);
            play(source, output, bus)
        })?;
        Ok(Self {
            session,
            meters,
            stopping_since: OnceLock::new(),
        })
    }

    pub fn update(&self, settings: Settings) {
        let mix = settings.mix();
        if settings.valid() {
            self.meters
                .expand
                .store(!self.testing() && settings.expand, Ordering::Relaxed);
            self.session.update(mix);
        }
    }
    pub fn opened(&self) -> bool {
        self.session.opened()
    }
    pub fn channels(&self) -> u8 {
        self.meters.channels.load(Ordering::Acquire)
    }
    /// The caller must get explicit permission before inspecting app names.
    pub fn client_check(&self) -> Option<super::clients::Query> {
        if self.testing() {
            return None;
        }
        let source = self.session.route.source;
        #[cfg(target_os = "linux")]
        let source = source.or_else(|| self.meters.temporary_source.get().copied());
        super::clients::Query::playback(&self.session.shared, source?)
    }
    pub fn source_map(&self) -> Vec<&'static str> {
        let mask = self.meters.source_mask.load(Ordering::Acquire);
        CHANNELS
            .iter()
            .enumerate()
            .filter_map(|(i, &label)| (mask & (1 << i) != 0).then_some(label))
            .collect()
    }
    pub fn heights(&self) -> bool {
        self.meters.test_heights || self.channels() == 12
    }
    pub fn peaks(&self) -> [u8; 12] {
        self.meters.take()
    }
    pub fn stop(&self) {
        // Exit anyway must not restart an already exhausted wait in Drop.
        self.stopping_since.get_or_init(Instant::now);
        self.session.stop()
    }
    pub fn poll(&mut self) -> Option<Result<()>> {
        self.session.poll()
    }
}
// Cmd-Q can go straight from AppKit to eframe's final drop, without any
// more window ticks. A pending Core Audio default request and its restore
// can each take over a second to confirm. Allow the normal exit budget for
// a live macOS route, but still return if a driver fails to respond.
fn cleanup_pause(elapsed: Duration, live_macos: bool) -> Duration {
    let budget = Duration::from_secs(if live_macos { 10 } else { 1 });
    budget
        .saturating_sub(elapsed)
        .min(Duration::from_millis(10))
}

impl Drop for Playback {
    fn drop(&mut self) {
        // Normal Stop polls without blocking the window. On process exit,
        // wait for the worker's conditional default-device restoration.
        self.stop();
        if let Some(handle) = self.session.handle.take() {
            let start = self.stopping_since.get_or_init(Instant::now);
            let live_macos = cfg!(target_os = "macos") && !self.testing();
            while !handle.is_finished() {
                let pause = cleanup_pause(start.elapsed(), live_macos);
                if pause.is_zero() {
                    return;
                }
                std::thread::sleep(pause);
            }
            let _ = handle.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn final_drop_allows_both_core_audio_confirmations_and_remains_bounded() {
        let after_two_requests = Duration::from_millis(2100);
        assert_eq!(
            cleanup_pause(after_two_requests, true),
            Duration::from_millis(10)
        );
        assert_eq!(cleanup_pause(after_two_requests, false), Duration::ZERO);
        for (live_macos, limit) in [(true, 10), (false, 1)] {
            let limit = Duration::from_secs(limit);
            let last = Duration::from_millis(3);
            assert_eq!(cleanup_pause(limit - last, live_macos), last);
            assert!(cleanup_pause(limit, live_macos).is_zero());
            assert!(cleanup_pause(limit + last, live_macos).is_zero());
        }
    }

    #[cfg(windows)]
    #[test]
    fn playback_worker_keeps_the_endpoint_apartment_for_the_entire_session() {
        use windows::Win32::System::Com::{
            APTTYPE, APTTYPE_MTA, APTTYPEQUALIFIER, CoGetApartmentType,
        };
        let mut session = Session::spawn(
            Route::default(),
            String::new(),
            Settings::default().mix(),
            Mode::Live,
            |_| {
                let check = || -> Result<()> {
                    let mut kind = APTTYPE::default();
                    let mut qualifier = APTTYPEQUALIFIER::default();
                    // SAFETY: query this thread only with two valid output pointers.
                    unsafe { CoGetApartmentType(&mut kind, &mut qualifier)? };
                    assert_eq!(kind, APTTYPE_MTA);
                    Ok(())
                };
                check()?;
                // Opening the device picker briefly takes a nested COM reference.
                drop(crate::catalog::winrt::Runtime::enter()?);
                check()
            },
        )
        .unwrap();
        session.handle.take().unwrap().join().unwrap().unwrap();
    }

    #[test]
    fn local_presets_keep_custom_values_and_never_change_volume_or_routes() {
        let mut settings = Settings::default();
        settings.plan.eq[7] = -11;
        let mut curves = std::collections::BTreeSet::new();
        for preset in Preset::ALL {
            settings.preset = preset;
            assert!(settings.valid());
            let mix = settings.mix();
            assert_eq!(mix.master, 70);
            assert!(curves.insert(mix.headphones.unwrap().eq));
        }
        assert_eq!(settings.mix().headphones.unwrap().eq[7], -11);
        settings.plan.eq[0] = 13;
        settings.preset = Preset::Flat;
        assert!(!settings.valid());
    }
    #[test]
    fn meter_and_renderer_positions_agree() {
        for (point, slot) in spatial::POINTS.iter().zip(SPEAKER_CHANNELS) {
            assert_eq!(point.short, CHANNELS[slot]);
        }
    }

    #[test]
    fn endpoint_choices_are_checked_against_the_current_list() {
        let devices = (
            "headset".into(),
            vec![
                ("headset".into(), "Speakers".into(), None),
                ("source".into(), "Speakers".into(), None),
            ],
        );
        let output = outputs::key("headset");
        let source = outputs::key("source");
        let mut choice = Selection {
            source: (!cfg!(target_os = "linux")).then_some(source),
            output,
            take_default: Some(output),
            #[cfg(target_os = "macos")]
            direct_stereo: false,
            #[cfg(target_os = "macos")]
            loopback: None,
        };
        assert_eq!(choice.resolve(&devices).unwrap().1, "headset");
        choice.take_default = Some(source);
        assert!(choice.resolve(&devices).is_err());
        choice.take_default = None;
        assert!(choice.resolve(&devices).is_ok());
        #[cfg(target_os = "linux")]
        {
            choice.source = Some(source);
            assert_eq!(
                choice.resolve(&devices).unwrap().0.as_deref(),
                Some("source")
            );
            choice.take_default = Some(output);
            assert!(choice.resolve(&devices).is_ok());
            choice.take_default = Some(source);
            assert!(choice.resolve(&devices).is_err());
            choice.take_default = None;
        }
        choice.source = Some(output);
        assert!(choice.resolve(&devices).is_err());
        #[cfg(target_os = "macos")]
        {
            choice.direct_stereo = true;
            assert!(choice.valid(&outputs::describe(&devices).unwrap()));
            choice.loopback = Some(Loopback {
                lanes: [1, 2, 3, 4, 5, 6, 7, 8, 0, 0, 0, 0],
                manual: true,
            });
            assert!(choice.resolve(&devices).is_err());
            choice.loopback = None;
            choice.take_default = Some(output);
            assert!(choice.resolve(&devices).is_err());
            choice.take_default = None;
            choice.source = Some(source);
            assert!(choice.resolve(&devices).is_err());
        }
        choice.output = [2; 32];
        assert!(choice.resolve(&devices).is_err());
    }

    #[test]
    fn meters_have_distinct_channels_and_consume_each_peak_once() {
        let m = Meters::default();
        m.publish([
            0.5, 0.25, 0., 0.0009, 0.008, 0.04, 0.01, 0.03, 0.5, 0., 0.25, 0.,
        ]);
        m.publish([0., 0.5, 1., 0., 0., 0., 0., 0., 0., 0.5, 0., 1.]);
        assert_eq!(m.take(), [50, 50, 100, 0, 1, 4, 1, 3, 50, 50, 25, 100]);
        assert_eq!(m.take(), [0; 12]);
    }
}
