//! The check uses the exact capture endpoint selected for Sampling Rate.
//! Playback is a separate action and never selects a default output.
use super::*;
use crate::catalog::levels::surround::recording::Signal;

pub(in crate::catalog::levels::surround) fn record(
    signal: &Signal,
    input: voice::Input,
    mut check: impl FnMut() -> Result<()>,
) -> Result<()> {
    let (device, format, config) = microphone(&input.name)?;
    ensure!(
        config.sample_rate == signal.rate,
        "Microphone format changed. Refresh before applying."
    );
    let channels = usize::from(config.channels);
    let captured = signal.clone();
    let errors = signal.bus.clone();
    macro_rules! open {
        ($ty:ty) => {
            device.build_input_stream(
                config,
                move |data: &[$ty], _| {
                    captured.capture(data.len(), channels, |i| {
                        <f32 as cpal::FromSample<$ty>>::from_sample_(data[i])
                    })
                },
                move |_| errors.fail(),
                Some(Duration::from_secs(2)),
            )?
        };
    }
    let stream = match format {
        SampleFormat::F32 => open!(f32),
        SampleFormat::I16 => open!(i16),
        SampleFormat::I32 => open!(i32),
        SampleFormat::U16 => open!(u16),
        _ => bail!("Only standard PCM and float microphone formats are supported"),
    };
    check()?;
    if signal.bus.preview_stopped()? {
        return Ok(());
    }
    signal.bus.opened.store(true, Ordering::Release);
    stream.play()?;
    signal.wait(false, check)
}

pub(in crate::catalog::levels::surround) fn play(
    signal: &Signal,
    output: &str,
    mut check: impl FnMut() -> Result<()>,
) -> Result<()> {
    let stream = render_to(output, &signal.bus, |rate| signal.player(rate))?;
    check()?;
    if signal.bus.preview_stopped()? {
        return Ok(());
    }
    signal.bus.opened.store(true, Ordering::Release);
    stream.play()?;
    signal.wait(true, check)
}
