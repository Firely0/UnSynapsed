//! Request only this test stream's format. Never force the shared
//! server clock, change profiles or move the user's recording streams.
use super::*;
use crate::catalog::levels::surround::recording::Signal;

async fn capture_test(
    client: &Client,
    signal: &Signal,
    input: voice::Input,
) -> Result<RecordStream> {
    let source = match input.index {
        Some(index) => client.source_info(index).await?,
        None => {
            client
                .source_info_by_name(CString::new(input.name.as_str())?)
                .await?
        }
    };
    ensure!(
        source.name.as_bytes() == input.name.as_bytes() && source.monitor_of_sink_index.is_none(),
        "The microphone changed."
    );
    let channels = source.channel_map.num_channels();
    ensure!(
        (1..=2).contains(&channels) && source.sample_spec.channels == channels,
        "Use a mono or stereo microphone at 16 to 192 kHz."
    );
    let target = p::SampleSpec {
        sample_rate: signal.rate,
        ..spec(channels)
    };
    let index = source.index;
    let params = p::RecordStreamParams {
        sample_spec: target,
        channel_map: source.channel_map,
        source_index: Some(index),
        flags: StreamFlags {
            no_remix_channels: true,
            ..flags()
        },
        buffer_attr: buffers(channels, false),
        ..Default::default()
    };
    let capture = signal.clone();
    if signal.bus.preview_stopped()? {
        bail!("The microphone changed.");
    }
    let stream = client
        .create_record_stream(params, move |bytes: &[u8]| {
            if !bytes.len().is_multiple_of(4) {
                capture.bus.fail();
                return;
            }
            capture.capture(bytes.len() / 4, usize::from(channels), |i| {
                let offset = i * 4;
                f32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap())
            });
        })
        .await?;
    ensure!(
        stream.sink() == index
            && stream.sample_spec() == &target
            && stream.channel_map() == &source.channel_map,
        "The microphone changed."
    );
    Ok(stream)
}

pub(in crate::catalog::levels::surround) fn record(
    signal: &Signal,
    input: voice::Input,
    mut check: impl FnMut() -> Result<()>,
) -> Result<()> {
    let client = connect()?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()?;
    let stream = runtime.block_on(audio_request(TIMEOUT, capture_test(&client, signal, input)))?;
    check()?;
    signal.bus.opened.store(true, Ordering::Release);
    signal.wait(false, || {
        runtime.block_on(audio_request(TIMEOUT, stream.timing_info()))?;
        check()
    })
}

pub(in crate::catalog::levels::surround) fn play(
    signal: &Signal,
    id: &str,
    mut check: impl FnMut() -> Result<()>,
) -> Result<()> {
    let client = connect()?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()?;
    let ready = PlaybackState::for_system(&signal.bus);
    let stream = runtime.block_on(audio_request(
        TIMEOUT,
        output(&client, id, ready, signal.player(RATE)),
    ))?;
    check()?;
    signal.bus.opened.store(true, Ordering::Release);
    signal.wait(true, || {
        runtime.block_on(audio_request(TIMEOUT, stream.timing_info()))?;
        check()
    })
}
