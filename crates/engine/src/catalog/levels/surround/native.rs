use super::{
    dsp::{Sink, Tap},
    *,
};
use cpal::{
    Device, SampleFormat, Stream, StreamConfig,
    traits::{DeviceTrait, HostTrait, StreamTrait},
};
#[cfg(target_os = "macos")]
mod apple;
#[cfg(windows)]
mod windows;
#[cfg(target_os = "macos")]
use apple::Listener;
#[cfg(target_os = "macos")]
pub use apple::player::Player;
#[cfg(target_os = "macos")]
pub(super) use apple::{
    direct::{play_player, redirect_player, redirect_target},
    player::{player_source, players},
};
#[cfg(windows)]
type Listener = Stream;
pub(super) mod check_mic;
mod system;
pub(super) use system::system;

#[cfg(target_os = "macos")]
pub(super) fn direct_stereo(id: &str) -> bool {
    apple::direct::supported(id)
}

#[cfg(windows)]
pub(super) fn channels(id: &str) -> Option<u16> {
    windows::channels(id).ok()
}
#[cfg(target_os = "macos")]
pub(super) fn channels(id: &str) -> Option<(u16, Option<super::system::Loopback>)> {
    apple::channels(id)
}
fn playback(id: &str) -> Result<(Device, SampleFormat, StreamConfig)> {
    let mut endpoints = cpal::default_host()
        .output_devices()?
        .filter(|d| d.id().is_ok_and(|k| k.id() == id));
    let device = endpoints.next().context("Selected output disconnected")?;
    ensure!(
        endpoints.next().is_none() && device.supports_output(),
        "Ambiguous speaker route"
    );
    let caps = device.default_output_config()?;
    let config = caps.config();
    ensure!(
        (2..=8).contains(&config.channels) && (32000..=192000).contains(&config.sample_rate),
        "Use a stereo or multichannel speaker at 32 to 192 kHz."
    );
    Ok((device, caps.sample_format(), config))
}
fn output(id: &str, shared: &Shared, mode: Mode, rear: bool, tap: Option<Tap>) -> Result<Stream> {
    render_to(id, shared, |rate| {
        Sink::new(shared.clone(), mode, rate, rear, tap)
    })
}
// CPAL can queue play() before the device has actually started. Wait on
// the session worker for a complete, still-silent render callback before
// starting the system listener or requesting a temporary default change.
fn wait_for_output(bus: &Shared) -> Result<()> {
    wait_for_render(bus, Duration::from_secs(2))
}
fn wait_for_render(bus: &Shared, timeout: Duration) -> Result<()> {
    const STOPPED: &str = "Playback stopped. Check the selected audio devices.";
    let meters = bus.meters.as_ref().context(STOPPED)?;
    let start = Instant::now();
    while !bus.stopped() && !meters.rendering.load(Ordering::Acquire) {
        ensure!(start.elapsed() < timeout, STOPPED);
        thread::park_timeout(Duration::from_millis(5));
    }
    ensure!(!bus.failed.load(Ordering::Acquire), STOPPED);
    Ok(())
}
fn follow_preview(bus: &Shared, mut check: impl FnMut() -> Result<()>) -> Result<()> {
    wait_for_output(bus)?;
    if bus.preview_stopped()? {
        return Ok(());
    }
    check()?;
    let mut checked = Instant::now();
    let mut preview = Preview::begin(bus, checked)?;
    while preview.running(Instant::now())? {
        if checked.elapsed() >= Duration::from_secs(1) {
            check()?;
            checked = Instant::now();
        }
        thread::park_timeout(Duration::from_millis(20));
    }
    if !bus.preview_stopped()? {
        check()?;
    }
    bus.preview_stopped().map(|_| ())
}
fn render_to<R: Render>(
    id: &str,
    shared: &Shared,
    create: impl FnOnce(u32) -> R,
) -> Result<Stream> {
    let (device, format, config) = playback(id)?;
    #[cfg(windows)]
    let format = if shared.meters.is_some() {
        windows::headphone_output(id, &config, format)?
    } else {
        format
    };
    let channels = usize::from(config.channels);
    let mut sink = create(config.sample_rate);
    let errors = shared.clone();
    let bus = shared.clone();
    macro_rules! open {
        ($ty:ty) => {
            device.build_output_stream(
                config,
                move |data: &mut [$ty], _| {
                    if data.len() >= channels
                        && let Some(guard) = &bus.cable
                    {
                        guard.tick(false);
                    }
                    sink.render(data.len(), channels, |i, v| {
                        data[i] = <$ty as cpal::FromSample<f32>>::from_sample_(v)
                    });
                    // Stop can race the computation of a block. Recheck
                    // here before handing even an unsigned PCM buffer back.
                    if bus.stopped() || !bus.opened.load(Ordering::Acquire) {
                        data.fill(<$ty as cpal::FromSample<f32>>::from_sample_(0.0));
                    }
                    if data.len() >= channels
                        && let Some(meters) = &bus.meters
                    {
                        meters.rendering.store(true, Ordering::Release);
                    }
                },
                move |_| errors.fail(),
                Some(Duration::from_secs(2)),
            )?
        };
    }
    Ok(match format {
        SampleFormat::F32 => open!(f32),
        SampleFormat::I16 => open!(i16),
        SampleFormat::I32 => open!(i32),
        SampleFormat::U16 => open!(u16),
        _ => bail!("Use a standard PCM or floating point speaker format."),
    })
}
fn microphone(id: &str) -> Result<(Device, SampleFormat, StreamConfig)> {
    let mut inputs = cpal::default_host()
        .input_devices()?
        .filter(|d| d.id().is_ok_and(|k| k.id() == id));
    let device = inputs
        .next()
        .context("Selected headset microphone disconnected")?;
    ensure!(
        inputs.next().is_none() && device.supports_input(),
        "Ambiguous microphone"
    );
    let caps = device.default_input_config()?;
    let config = caps.config();
    ensure!(
        (1..=2).contains(&config.channels) && (16000..=192000).contains(&config.sample_rate),
        "Use a mono or stereo microphone at 16 to 192 kHz."
    );
    Ok((device, caps.sample_format(), config))
}
fn monitor(input: &Source, shared: &Shared, front: bool) -> Result<(Listener, Option<Tap>, Tap)> {
    let (stream, mut taps) = fanout(input, shared, 1 + usize::from(front))?;
    let rear = taps.pop().context("Missing monitor tap")?;
    Ok((stream, taps.pop(), rear))
}
fn fanout(input: &Source, shared: &Shared, count: usize) -> Result<(Listener, Vec<Tap>)> {
    let (device, format, config) = match input {
        Source::Microphone(mic) => microphone(&mic.name)?,
        Source::SelectedInput(id) => microphone(id)?,
        #[cfg(target_os = "macos")]
        Source::Monitor(id) => return apple::listen(id, shared, count, shared.meters.is_some()),
        #[cfg(windows)]
        Source::Monitor(id) => {
            ensure!(
                crate::foreground::on_console(),
                "Playback stopped. Check the selected audio devices."
            );
            // Headphone routes use windows::listen for an exact speaker
            // mask. Independent speaker pairs and mixers keep CPAL.
            let (device, format, config) = playback(id)?;
            ensure!(
                !device.supports_input(),
                "Select an output-only device as the signal source."
            );
            (device, format, config)
        }
    };
    let channels = usize::from(config.channels);
    let outputs = (0..count)
        .map(|_| Tap::new(config.sample_rate))
        .collect::<Vec<_>>();
    let taps = outputs.clone();
    let session = shared.clone();
    #[cfg(windows)]
    let loopback = matches!(input, Source::Monitor(_));
    let errors = shared.clone();
    macro_rules! open {
        ($ty:ty) => {
            device.build_input_stream(
                config,
                move |data: &[$ty], _| {
                    if data.len() >= channels
                        && let Some(guard) = &session.cable
                    {
                        guard.tick(true);
                    }
                    if session.stopped() || !session.opened.load(Ordering::Acquire) {
                        return;
                    }
                    #[cfg(windows)]
                    if loopback && !crate::foreground::on_console() {
                        session.fail();
                        return;
                    }
                    for tap in &taps {
                        tap.feed(data.len(), channels, |i| {
                            <f32 as cpal::FromSample<$ty>>::from_sample_(data[i])
                        });
                    }
                },
                move |_| errors.fail(),
                Some(Duration::from_secs(2)),
            )?
        };
    }
    let s = match format {
        SampleFormat::F32 => open!(f32),
        SampleFormat::I16 => open!(i16),
        SampleFormat::I32 => open!(i32),
        SampleFormat::U16 => open!(u16),
        _ => bail!("Use a standard PCM or floating point playback source."),
    };
    #[cfg(target_os = "macos")]
    let s = Listener::from(s);
    Ok((s, outputs))
}
// A Core Audio tap can go silent after its source changes or disconnects.
// Recheck on the existing worker clock, never from the audio callback.
#[cfg(target_os = "macos")]
fn check(inputs: &[Listener]) -> Result<()> {
    inputs.iter().try_for_each(Listener::check)
}
#[cfg(windows)]
fn check(_: &[Listener]) -> Result<()> {
    // WASAPI disconnects surface through the CPAL error callback.
    Ok(())
}

pub(super) fn play(devices: Endpoints, bus: Shared, mode: Mode) -> Result<()> {
    #[cfg(windows)]
    if let Some(source) = windows::headphone_source(&devices, &bus, mode)? {
        // Reuse the exact-mask WASAPI path, including its render watchdog.
        // The device page needs only private meters for this worker and
        // never has permission to change the Windows playback default.
        let mut bus = bus;
        bus.meters = Some(Default::default());
        return system(source.to_owned(), devices.rear, bus, None);
    }
    if bus.meters.is_some() {
        ensure!(
            mode == Mode::Test && devices.front.is_none() && devices.source.is_none(),
            "Check the speaker volumes and the selected outputs."
        );
        #[cfg(target_os = "macos")]
        return apple::speaker::preview(&devices.rear, &bus);
        #[cfg(windows)]
        {
            let speaker = output(&devices.rear, &bus, mode, true, None)?;
            if bus.preview_stopped()? {
                return Ok(());
            }
            speaker.play()?;
            return follow_preview(&bus, || Ok(()));
        }
    }
    let (source, front, rear) = if let Some(id) = &devices.source {
        let (s, a, b) = monitor(id, &bus, devices.front.is_some())?;
        b.offer(id, &bus);
        (Some(s), a, Some(b))
    } else {
        (None, None, None)
    };
    let a = devices
        .front
        .as_ref()
        .map(|id| output(id, &bus, mode, false, front))
        .transpose()?;
    let b = output(&devices.rear, &bus, mode, true, rear)?;
    if bus.stopped() {
        return Ok(());
    }
    if let Some(ref s) = source {
        s.play()?
    }
    if let Some(ref s) = a {
        s.play()?
    }
    b.play()?;
    bus.follow(mode, || check(source.as_slice()))
}

pub(super) fn spectrum(id: String, bus: &Shared, worker: &mut spectrum::Worker) -> Result<()> {
    let (stream, _, tap) = monitor(&Source::Monitor(id), bus, false)?;
    stream.play()?;
    worker.follow(&tap, || check(std::slice::from_ref(&stream)))
}

pub(super) fn broadcast(wires: broadcast::Wiring, live: broadcast::Live) -> Result<()> {
    let mut inputs = vec![];
    let mut outputs = vec![];
    let mut sources = vec![Vec::new(); wires.outputs.len()];
    let count = wires.outputs.iter().flatten().count();
    for (index, id) in &wires.inputs {
        if live.bus.stopped() {
            return Ok(());
        }
        let (stream, taps) = fanout(id, &live.bus, count)?;
        if let Some(first) = taps.first() {
            first.offer(id, &live.bus);
        }
        inputs.push(stream);
        for (bus, tap) in wires
            .outputs
            .iter()
            .enumerate()
            .filter_map(|(i, out)| out.as_ref().map(|_| i))
            .zip(taps)
        {
            sources[bus].push((*index, tap));
        }
    }
    for (bus, (id, taps)) in wires.outputs.iter().zip(sources).enumerate() {
        if let Some(id) = id {
            outputs.push(render_to(id, &live.bus, |rate| {
                broadcast::Mixdown::new(bus, live.clone(), taps, rate)
            })?);
        }
    }
    if live.bus.stopped() {
        return Ok(());
    }
    for stream in &outputs {
        stream.play()?;
    }
    for stream in &inputs {
        stream.play()?;
    }
    live.bus.follow(Mode::Live, || check(&inputs))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn output_start_requires_a_callback_and_distinguishes_stop_from_failure() {
        let mut bus = Shared::new(Default::default());
        assert!(wait_for_render(&bus, Duration::ZERO).is_err());
        bus.meters = Some(Arc::default());
        assert!(wait_for_render(&bus, Duration::ZERO).is_err());
        let rendering = &bus.meters.as_ref().unwrap().rendering;
        rendering.store(true, Ordering::Release);
        wait_for_render(&bus, Duration::ZERO).unwrap();
        assert!(!bus.opened.load(Ordering::Acquire));
        rendering.store(false, Ordering::Release);
        bus.stop();
        wait_for_render(&bus, Duration::ZERO).unwrap();
        bus.fail();
        rendering.store(true, Ordering::Release);
        assert!(wait_for_render(&bus, Duration::ZERO).is_err());
    }

    #[test]
    fn preview_cannot_open_after_stop_or_a_failed_startup_check() {
        let mut bus = Shared::new(Default::default());
        bus.meters = Some(Arc::default());
        bus.stop();
        follow_preview(&bus, || unreachable!()).unwrap();
        assert!(!bus.opened.load(Ordering::Acquire));

        let mut bus = Shared::new(Default::default());
        bus.meters = Some(Arc::default());
        bus.meters
            .as_ref()
            .unwrap()
            .rendering
            .store(true, Ordering::Release);
        assert!(follow_preview(&bus, || bail!("output changed")).is_err());
        assert!(!bus.opened.load(Ordering::Acquire));
        follow_preview(&bus, || {
            assert!(!bus.opened.load(Ordering::Acquire));
            bus.stop();
            Ok(())
        })
        .unwrap();
        assert!(!bus.opened.load(Ordering::Acquire));
    }
}
