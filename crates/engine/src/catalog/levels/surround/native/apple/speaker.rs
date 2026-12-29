//! All system headphone paths render to one pinned stereo AUHAL unit.
//! Only set the client format. Never set a device sample rate, physical
//! format, channel assignments, or buffer size to satisfy this request.
use super::super::{Mode, Render, Sink, follow_preview};
use super::*;
use coreaudio::audio_unit::IOType;

const CHANGED: &str = "Audio devices changed. Refresh and choose the endpoint again.";
const STEREO: &str = "Choose a stereo playback output.";

pub(super) fn physical_target(transport: u32) -> bool {
    player::physical(transport)
        || matches!(
            transport,
            hal::kAudioDeviceTransportTypeBluetooth | hal::kAudioDeviceTransportTypeBluetoothLE
        )
}

#[derive(Clone, Copy, PartialEq)]
pub(super) struct Destination<'a> {
    id: &'a str,
    pub(super) device: u32,
    stream: u32,
    pub(super) rate: u32,
    reversed: bool,
}

impl<'a> Destination<'a> {
    pub(super) fn inspect(id: &'a str) -> Result<Self> {
        let device = resolve(id).context(CHANGED)?;
        // SAFETY: DeviceTransportType returns a UInt32. An aggregate,
        // multi-output or virtual device could feed back into capture.
        let transport = unsafe { property::<u32>(device, hal::kAudioDevicePropertyTransportType) };
        ensure!(physical_target(transport.context(CHANGED)?), STEREO);
        // A headset microphone is never an input to this render unit.
        let streams = words(device, hal::kAudioDevicePropertyStreams, OUTPUT).context(CHANGED)?;
        let &[stream] = streams.as_slice() else {
            bail!(STEREO)
        };
        let (n, rate) = format(stream, hal::kAudioStreamPropertyVirtualFormat).context(CHANGED)?;
        ensure!(stream != 0 && n == 2, STEREO);
        let map = layout(device)
            .and_then(|p| p.playback(n, Purpose::Player))
            .context(STEREO)?;
        Ok(Self {
            id,
            device,
            stream,
            rate,
            reversed: map.reversed(),
        })
    }
}

pub(in super::super) struct Speaker<'a> {
    destination: Destination<'a>,
    bound: io::Unit,
}

impl<'a> Speaker<'a> {
    pub(super) fn open(
        destination: Destination<'a>,
        bus: &Shared,
        mut render: impl FnMut(&mut [f32], usize) + Send + 'static,
    ) -> Result<Self> {
        // A DefaultOutput unit would follow a default change, potentially
        // routing the processed output straight back into the source.
        let mut unit = AudioUnit::new_uninitialized(IOType::HalOutput)?;
        unit.set_property(
            CURRENT_DEVICE,
            Scope::Global,
            Element::Output,
            Some(&destination.device),
        )?;
        let current: u32 = unit.get_property(CURRENT_DEVICE, Scope::Global, Element::Output)?;
        ensure!(current == destination.device, CHANGED);
        unit.set_stream_format(
            StreamFormat {
                sample_rate: f64::from(destination.rate),
                channels: 2,
                sample_format: SampleFormat::F32,
                flags: LinearPcmFlags::IS_FLOAT | LinearPcmFlags::IS_PACKED,
            },
            Scope::Input,
            Element::Output,
        )?;
        let swap = usize::from(destination.reversed);
        let mut bound = io::Unit::output(unit, bus, move |data| render(data, swap))?;
        bound.initialize()?;
        let speaker = Self { destination, bound };
        speaker.check()?;
        Ok(speaker)
    }

    pub(in super::super) fn play(&mut self) -> Result<()> {
        self.check()?;
        self.bound.start()
    }

    pub(super) fn current(&self) -> Result<u32> {
        Ok(self
            .bound
            .unit()
            .get_property(CURRENT_DEVICE, Scope::Global, Element::Output)?)
    }

    pub(in super::super) fn check(&self) -> Result<()> {
        let dst = self.destination;
        ensure!(
            self.current()? == dst.device && Destination::inspect(dst.id)? == dst,
            CHANGED
        );
        let output = self
            .bound
            .unit()
            .stream_format(Scope::Output, Element::Output)?;
        ensure!(
            output.channels == 2 && output.sample_rate == f64::from(dst.rate),
            CHANGED
        );
        Ok(())
    }
}

pub(in super::super) fn system<'a>(
    id: &'a str,
    bus: &Shared,
    mode: Mode,
    tap: Option<Tap>,
) -> Result<Speaker<'a>> {
    let dst = Destination::inspect(id)?;
    let mut sink = Box::new(Sink::new(bus.clone(), mode, dst.rate, true, tap));
    Speaker::open(dst, bus, move |data, swap| {
        sink.render(data.len(), 2, |i, v| data[i ^ swap] = v)
    })
}

// A preview opens no tap and never acquires a default-output lease.
pub(in super::super) fn preview(id: &str, bus: &Shared) -> Result<()> {
    let mut speaker = system(id, bus, Mode::Test, None)?;
    if bus.preview_stopped()? {
        return Ok(());
    }
    speaker.play()?;
    follow_preview(bus, || speaker.check())
}
