//! macOS playback monitor. A tap-only private aggregate contains no input
//! subdevices, including when a physical output has a microphone. The only
//! device opened directly for input is the explicit BlackHole 16ch loopback.
//! <https://existential.audio/blackhole/>
//! <https://developer.apple.com/documentation/coreaudio/capturing-system-audio-with-core-audio-taps>
//! <https://developer.apple.com/documentation/coreaudio/catapdescription/init(excludingprocesses:deviceuid:stream:)>
use super::{Shared, Tap};
use crate::catalog::levels::surround::system::Loopback;
use anyhow::{Context, Result, bail, ensure};
use coreaudio::audio_unit::{
    AudioUnit, Element, SampleFormat, Scope, StreamFormat, audio_format::LinearPcmFlags,
    macos_helpers::audio_unit_from_device_id_uninitialized,
};
use cpal::{Stream, traits::StreamTrait};
use objc2::{AnyThread, rc::Retained};
use objc2_core_audio as hal;
use objc2_core_audio_types as audio;
use objc2_core_foundation::{CFArray, CFBoolean, CFDictionary, CFRetained, CFString, CFType};
use objc2_foundation::{NSArray, NSNumber, NSString};
use std::{
    cell::RefCell,
    ffi::CStr,
    mem::MaybeUninit,
    ptr::{self, NonNull},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

pub(super) mod direct;
mod duplex;
mod io;
mod map;
pub(super) mod player;
pub(super) mod speaker;
mod startup;
use duplex::Input;
use map::Map;

const GLOBAL: u32 = hal::kAudioObjectPropertyScopeGlobal;
const INPUT: u32 = hal::kAudioObjectPropertyScopeInput;
const OUTPUT: u32 = hal::kAudioObjectPropertyScopeOutput;
pub(super) const ASSIGN_SPEAKERS: &str =
    "Choose stereo or assign supported speakers in Audio MIDI Setup.";
const LOOPBACK: &str = "BlackHole16ch_UID";
const MODEL: &str = "BlackHole16ch_ModelUID";
// AudioUnitProperties.h, kAudioOutputUnitProperty_CurrentDevice
const CURRENT_DEVICE: u32 = 2000;

fn address(selector: u32, scope: u32) -> hal::AudioObjectPropertyAddress {
    hal::AudioObjectPropertyAddress {
        mSelector: selector,
        mScope: scope,
        mElement: hal::kAudioObjectPropertyElementMain,
    }
}

// Only use with the property's documented fixed-size Core Audio value.
unsafe fn property<T>(object: u32, selector: u32) -> Option<T> {
    let mut data = MaybeUninit::<T>::uninit();
    let mut bytes = size_of::<T>() as u32;
    // SAFETY: the caller supplies the type for the selector. No value is
    // read until the HAL has initialized exactly one complete T.
    unsafe {
        let status = hal::AudioObjectGetPropertyData(
            object,
            NonNull::from(&address(selector, GLOBAL)),
            0,
            ptr::null(),
            NonNull::from(&mut bytes),
            NonNull::from(&mut data).cast(),
        );
        (status == 0 && bytes as usize == size_of::<T>()).then(|| data.assume_init())
    }
}

fn uid(object: u32, selector: u32) -> Option<String> {
    if !matches!(
        selector,
        hal::kAudioDevicePropertyDeviceUID | hal::kAudioDevicePropertyModelUID
    ) {
        return None;
    }
    // SAFETY: both kAudioDeviceProperty{Device,Model}UID return a
    // retained CFStringRef. The owning wrapper releases it on return.
    unsafe {
        let value = property::<*mut CFType>(object, selector)?;
        let owned = CFRetained::from_raw(NonNull::new(value)?);
        owned.downcast_ref::<CFString>().map(ToString::to_string)
    }
}

// Device and stream lists contain UInt32 IDs. AudioChannelLayout has a
// three-word header followed by zero or more five-word descriptions.
fn words(object: u32, selector: u32, scope: u32) -> Option<Vec<u32>> {
    let key = address(selector, scope);
    let mut len = 0;
    // SAFETY: these selectors have four-byte aligned records. Check both
    // lengths in case a device is hot-plugged during enumeration.
    unsafe {
        if hal::AudioObjectGetPropertyDataSize(
            object,
            NonNull::from(&key),
            0,
            ptr::null(),
            NonNull::from(&mut len),
        ) != 0
            || len > 32768
            || !len.is_multiple_of(4)
        {
            return None;
        }
        if len == 0 {
            return Some(Vec::new());
        }
        let mut data = vec![0u32; len as usize / 4];
        let initial = len;
        let status = hal::AudioObjectGetPropertyData(
            object,
            NonNull::from(&key),
            0,
            ptr::null(),
            NonNull::from(&mut len),
            NonNull::from(data.as_mut_slice()).cast(),
        );
        (status == 0 && len == initial).then_some(data)
    }
}

fn resolve(id: &str) -> Option<u32> {
    let devices = words(
        hal::kAudioObjectSystemObject as u32,
        hal::kAudioHardwarePropertyDevices,
        GLOBAL,
    )?;
    let mut matches = devices
        .into_iter()
        .filter(|&d| uid(d, hal::kAudioDevicePropertyDeviceUID).as_deref() == Some(id));
    let object = matches.next()?;
    // SAFETY: DeviceIsAlive is a UInt32.
    let alive = unsafe { property::<u32>(object, hal::kAudioDevicePropertyDeviceIsAlive) }?;
    (matches.next().is_none() && alive == 1 && object != 0).then_some(object)
}

fn format(stream: u32, selector: u32) -> Option<(u16, u32)> {
    // SAFETY: both StreamPropertyVirtualFormat and TapPropertyFormat
    // return an AudioStreamBasicDescription.
    let f = unsafe { property::<audio::AudioStreamBasicDescription>(stream, selector) }?;
    let channels = u16::try_from(f.mChannelsPerFrame).ok()?;
    (f.mFormatID == audio::kAudioFormatLinearPCM
        && (32000.0..=192000.0).contains(&f.mSampleRate)
        && f.mSampleRate.fract() == 0.0)
        .then_some((channels, f.mSampleRate as u32))
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Purpose {
    System,
    Player,
    Headphones,
    Legacy,
}

impl Purpose {
    fn monitor(shared: &Shared, allow_loopback: bool) -> Result<Self> {
        if shared.meters.is_some() {
            return Ok(if allow_loopback {
                Self::System
            } else {
                Self::Player
            });
        }
        // A device-page headphone monitor also renders every assigned
        // speaker. It has no permission to read a virtual input.
        let mix = shared
            .mix
            .lock()
            .map_err(|_| anyhow::anyhow!("Check the speaker volumes and the selected outputs."))?;
        Ok(if mix.headphones.is_some() {
            Self::Headphones
        } else {
            Self::Legacy
        })
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct Source {
    purpose: Purpose,
    device: u32,
    output: u32,
    input: Input,
    rate: u32,
    map: Map,
}

struct VirtualInput {
    transport: u32,
    model: String,
    format: (u16, u32),
}

// Never classify an input by its display name, or merely because it
// advertises 16 channels. A physical duplex tap is checked separately.
fn loopback_input(
    id: &str,
    allowed: bool,
    inputs: &[u32],
    outputs: &[u32],
    output: (u16, u32),
    inspect: impl FnOnce(u32) -> Option<VirtualInput>,
) -> Result<Option<u32>> {
    if id != LOOPBACK {
        ensure!(inputs.is_empty(), "Select an output-only playback device.");
        return Ok(None);
    }
    ensure!(
        allowed,
        "Select BlackHole 16ch explicitly to use its virtual input."
    );
    let &[input] = inputs else {
        bail!("Expected one BlackHole 16ch input stream.")
    };
    let info = inspect(input).context("Could not verify the selected virtual input.")?;
    ensure!(
        info.transport == hal::kAudioDeviceTransportTypeVirtual
            && info.model == MODEL
            && outputs.len() == 1
            && input != 0
            && input != outputs[0]
            && output.0 == 16
            && info.format == output,
        "Use the original BlackHole 16ch virtual device with 16 matching input and output channels."
    );
    Ok(Some(input))
}

fn layout(device: u32) -> Option<map::Preferences> {
    // A missing property permits the usual stereo or manual loopback
    // convention. A failed read of an advertised property cannot.
    let has = |selector| {
        let key = address(selector, OUTPUT);
        // SAFETY: the output property address is live through this call.
        unsafe { hal::AudioObjectHasProperty(device, NonNull::from(&key)) }
    };
    let layout = hal::kAudioDevicePropertyPreferredChannelLayout;
    let layout = if has(layout) {
        words(device, layout, OUTPUT)?
    } else {
        Vec::new()
    };
    let pair = hal::kAudioDevicePropertyPreferredChannelsForStereo;
    let stereo = if has(pair) {
        Some(words(device, pair, OUTPUT)?)
    } else {
        None
    };
    Some(map::Preferences { layout, stereo })
}

fn source(id: &str, purpose: Purpose) -> Result<Source> {
    let device = resolve(id).context("Selected playback device disconnected or ambiguous.")?;
    let streams = |scope| {
        words(device, hal::kAudioDevicePropertyStreams, scope)
            .context("Could not verify Core Audio stream directions.")
    };
    let inputs = streams(INPUT)?;
    let outputs = streams(OUTPUT)?;
    let &output = outputs.first().context("No playback stream.")?;
    let (n, rate) = format(output, hal::kAudioStreamPropertyVirtualFormat)
        .context("Use a PCM playback source at 32 to 192 kHz.")?;
    // SAFETY: DeviceTransportType is a four-byte UInt32.
    let transport = unsafe { property::<u32>(device, hal::kAudioDevicePropertyTransportType) };
    let input = if id != LOOPBACK && !inputs.is_empty() {
        Input::duplex(
            purpose,
            transport.context("Select an output-only playback device.")?,
            device,
            &inputs,
            &outputs,
            &streams(GLOBAL)?,
            // SAFETY: AudioObject owner and stream direction are UInt32.
            |stream| unsafe {
                Some((
                    property::<u32>(stream, hal::kAudioObjectPropertyOwner)?,
                    property::<u32>(stream, hal::kAudioStreamPropertyDirection)?,
                ))
            },
        )
        .context("Select an output-only playback device.")?
    } else {
        loopback_input(
            id,
            purpose == Purpose::System,
            &inputs,
            &outputs,
            (n, rate),
            |input| {
                Some(VirtualInput {
                    transport: transport?,
                    model: uid(device, hal::kAudioDevicePropertyModelUID)?,
                    format: format(input, hal::kAudioStreamPropertyVirtualFormat)?,
                })
            },
        )?
        .map_or(Input::PlaybackTap, Input::BlackHole)
    };
    let map = if !input.is_tap() {
        layout(device).and_then(|p| Map::loopback(&p.layout, p.stereo.as_deref()))
    } else {
        ensure!(
            objc2::available!(macos = 14.2)
                && objc2::runtime::AnyClass::get(c"CATapDescription").is_some(),
            "System audio routing requires macOS 14.2 or later."
        );
        if purpose != Purpose::Legacy {
            // An aggregate could include the chosen stereo destination.
            ensure!(
                transport.is_some_and(|t| t != hal::kAudioDeviceTransportTypeAggregate),
                "Select an output-only playback device."
            );
        }
        ensure!(
            matches!(n, 2..=8 | 12),
            "Choose stereo, 5.1, 7.1 or mapped 7.1.4 PCM as the source format."
        );
        // Device taps capture one selected stream. A multi-stream device's
        // overall preferred layout may include unrelated output streams.
        if outputs.len() != 1 {
            Map::playback(n, None, purpose)
        } else if matches!(purpose, Purpose::System | Purpose::Player) {
            layout(device).and_then(|p| p.playback(n, purpose))
        } else {
            // Existing device-page monitors can still use their first-pair
            // fallback when a preferred layout is unavailable.
            let words = words(
                device,
                hal::kAudioDevicePropertyPreferredChannelLayout,
                OUTPUT,
            )
            .unwrap_or_default();
            Map::playback(n, Some(&words), purpose)
        }
    }
    .context(ASSIGN_SPEAKERS)?;
    Ok(Source {
        purpose,
        device,
        output,
        input,
        rate,
        map,
    })
}

// The picker only inspects properties. It never creates a tap or requests
// permission, even if a BlackHole device is listed.
impl Source {
    fn loopback(&self) -> Option<Loopback> {
        (!self.input.is_tap()).then(|| Loopback {
            lanes: self.map.lanes(),
            manual: self.map.manual_order,
        })
    }
}

pub(super) fn channels(id: &str) -> Option<(u16, Option<Loopback>)> {
    let selected = source(id, Purpose::System).ok()?;
    Some((u16::from(selected.map.channels()), selected.loopback()))
}

struct Object {
    id: u32,
    destroy: fn(u32),
}
impl Drop for Object {
    fn drop(&mut self) {
        (self.destroy)(self.id);
    }
}

// Rust drops fields in declaration order. Disconnect the aggregate
// before removing its tap, including when later setup fails.
struct Capture {
    aggregate: Object,
    tap: Object,
    uid: String,
}

fn key(value: &'static CStr) -> CFRetained<CFString> {
    CFString::from_static_str(value.to_str().expect("ASCII Core Audio key"))
}

#[derive(Clone, Copy)]
enum Processes {
    All,
    Except(u32),
    Only(u32),
}

impl Processes {
    // Reading a private tap is not enough: a reversed include/exclude
    // flag would capture precisely the clients the user didn't select.
    fn verified(self, own: u32, exclude: bool, count: usize, first: Option<u64>) -> bool {
        if own == 0 || count != 1 {
            return false;
        }
        match self {
            Self::All => false,
            Self::Except(me) => exclude && me == own && first == Some(u64::from(me)),
            Self::Only(app) => !exclude && app != 0 && app != own && first == Some(u64::from(app)),
        }
    }
}

impl Capture {
    fn aggregate_uid(tap_uid: &str) -> String {
        format!("org.unsynapsed.playback.{tap_uid}")
    }

    fn matches(&self, selected: &Source) -> bool {
        let aggregate = self.aggregate.id;
        selected.input.binding(selected.device, Some(aggregate)) == Some(aggregate)
            && uid(aggregate, hal::kAudioDevicePropertyDeviceUID).as_deref() == Some(&self.uid)
            && format(self.tap.id, hal::kAudioTapPropertyFormat)
                == Some((selected.map.stride as u16, selected.rate))
            && (!matches!(selected.input, Input::DuplexTap { .. }) || self.tap_only() == Some(true))
    }

    // Never bind to a microphone-capable physical device. For a duplex
    // source, also verify that the aggregate contains only our process tap.
    // https://developer.apple.com/documentation/coreaudio/audiohardwareaggregatedevice
    fn tap_only(&self) -> Option<bool> {
        let aggregate = self.aggregate.id;
        let active = words(
            aggregate,
            hal::kAudioAggregateDevicePropertyActiveSubDeviceList,
            GLOBAL,
        )?;
        // SAFETY: both selectors return retained CFArrays of CFStrings.
        // Keep the returned arrays alive while checking their contents.
        let (devices, taps) = unsafe {
            let array = |selector| {
                let p = property::<*mut CFArray<CFType>>(aggregate, selector)?;
                Some(CFRetained::from_raw(NonNull::new(p)?))
            };
            (
                array(hal::kAudioAggregateDevicePropertyFullSubDeviceList)?,
                array(hal::kAudioAggregateDevicePropertyTapList)?,
            )
        };
        let name = taps.get(0)?;
        let tap_uid = name.downcast_ref::<CFString>()?.to_string();
        Some(duplex::tap_only(
            &active,
            devices.len(),
            taps.len(),
            &self.uid,
            &Self::aggregate_uid(&tap_uid),
        ))
    }

    fn description(&self, id: &str) -> Option<Retained<hal::CATapDescription>> {
        // SAFETY: kAudioTapPropertyDescription returns a retained
        // CATapDescription*. Adopt and release exactly that reference.
        let d = unsafe {
            let p = property::<*mut hal::CATapDescription>(
                self.tap.id,
                hal::kAudioTapPropertyDescription,
            )?;
            Retained::from_raw(p)?
        };
        // SAFETY: source() checked macOS availability. Verify the private
        // tap's identity and exact playback stream before using the object.
        let valid = unsafe {
            d.isPrivate()
                && !d.isMixdown()
                && !d.isMono()
                && d.stream().is_some_and(|n| n.as_i64() == 0)
                && d.deviceUID().is_some_and(|s| s.to_string() == id)
                && self.uid == Self::aggregate_uid(&d.UUID().UUIDString().to_string())
        };
        valid.then_some(d)
    }

    fn set_description(&self, d: &Retained<hal::CATapDescription>) -> i32 {
        let pointer = Retained::as_ptr(d);
        // SAFETY: only update our private tap with a verified description.
        // The setter borrows the retained pointer for this call.
        unsafe {
            hal::AudioObjectSetPropertyData(
                self.tap.id,
                NonNull::from(&address(hal::kAudioTapPropertyDescription, GLOBAL)),
                0,
                ptr::null(),
                size_of_val(&pointer) as u32,
                NonNull::from(&pointer).cast(),
            )
        }
    }

    fn unmuted_monitor(&self, id: &str) -> Option<Retained<hal::CATapDescription>> {
        let d = self.description(id)?;
        // SAFETY: a system monitor excludes no processes and may never
        // silence the original. Scoped players use their own filter check.
        let valid = unsafe {
            d.isExclusive()
                && d.processes().is_empty()
                && d.isMuted() == hal::CATapMuteBehavior::Unmuted
        };
        valid.then_some(d)
    }

    fn open(id: &str, selected: &Source, filter: Processes) -> Result<Self> {
        ensure!(
            selected.input.is_tap(),
            "Select an output-only playback device."
        );
        let processes = match filter {
            Processes::Except(object) | Processes::Only(object) => {
                NSArray::from_retained_slice(&[NSNumber::new_u32(object)])
            }
            Processes::All => NSArray::new(),
        };
        // SAFETY: source() checked availability, output direction and
        // stream zero. Start unmuted even for direct stereo. That path
        // must confirm process exclusion and real audio before redirecting.
        let (description, unique) = unsafe {
            let init = if matches!(filter, Processes::Only(_)) {
                hal::CATapDescription::initWithProcesses_andDeviceUID_withStream
            } else {
                hal::CATapDescription::initExcludingProcesses_andDeviceUID_withStream
            };
            let d = init(
                hal::CATapDescription::alloc(),
                &processes,
                &NSString::from_str(id),
                0,
            );
            d.setPrivate(true);
            d.setMixdown(false);
            if !matches!(filter, Processes::All) && objc2::available!(macos = 26.0) {
                d.setProcessRestoreEnabled(false);
            }
            d.setMuteBehavior(hal::CATapMuteBehavior::Unmuted);
            d.setName(&NSString::from_str("UnSynapsed playback"));
            let uuid = d.UUID().UUIDString().to_string();
            (d, uuid)
        };
        let mut tap = 0;
        // SAFETY: the description lives through this synchronous call.
        let status = unsafe { hal::AudioHardwareCreateProcessTap(Some(&description), &mut tap) };
        ensure!(
            status == 0 && tap != 0,
            "Could not tap the selected playback stream ({status}). Allow system audio recording in Privacy & Security."
        );
        let uid = Self::aggregate_uid(&unique);
        let tap = Object {
            id: tap,
            // SAFETY: the guard owns this newly created tap exclusively.
            destroy: |id| unsafe {
                hal::AudioHardwareDestroyProcessTap(id);
            },
        };
        ensure!(
            format(tap.id, hal::kAudioTapPropertyFormat)
                == Some((selected.map.stride as u16, selected.rate)),
            "The Core Audio tap did not preserve the selected channel count and sample rate."
        );
        let entry = CFDictionary::<CFString, CFType>::from_slices(
            &[
                &key(hal::kAudioSubTapUIDKey),
                &key(hal::kAudioSubTapDriftCompensationKey),
            ],
            &[&CFString::from_str(&unique), CFBoolean::new(true)],
        );
        let entries = CFArray::from_objects(&[&*entry]);
        let properties = CFDictionary::<CFString, CFType>::from_slices(
            &[
                &key(hal::kAudioAggregateDeviceUIDKey),
                &key(hal::kAudioAggregateDeviceNameKey),
                &key(hal::kAudioAggregateDeviceIsPrivateKey),
                &key(hal::kAudioAggregateDeviceTapListKey),
                &key(hal::kAudioAggregateDeviceTapAutoStartKey),
            ],
            &[
                &CFString::from_str(&uid),
                &CFString::from_str("UnSynapsed playback"),
                CFBoolean::new(true),
                &entries,
                CFBoolean::new(true),
            ],
        );
        let mut aggregate = 0;
        // SAFETY: the dictionary contains one private tap and no physical
        // subdevices. Keep all retained objects live until creation ends.
        let status = unsafe {
            hal::AudioHardwareCreateAggregateDevice(
                properties.as_ref(),
                NonNull::from(&mut aggregate),
            )
        };
        ensure!(
            status == 0 && aggregate != 0,
            "Could not attach the private playback tap ({status})."
        );
        Ok(Self {
            aggregate: Object {
                id: aggregate,
                // SAFETY: the guard owns this newly created aggregate exclusively.
                destroy: |id| unsafe {
                    hal::AudioHardwareDestroyAggregateDevice(id);
                },
            },
            tap,
            uid,
        })
    }
}

// Dropping AudioUnit stops the callback and disposes of its buffers
// before the private aggregate and tap go away.
struct Monitor {
    unit: RefCell<io::Unit>,
    capture: Option<Capture>,
    receiving: Arc<AtomicBool>,
    id: String,
    selected: Source,
    rate: u32,
}
enum Backend {
    Other(Stream),
    Playback(Box<Monitor>),
}
pub(super) struct Listener(Backend);
impl From<Stream> for Listener {
    fn from(stream: Stream) -> Self {
        Self(Backend::Other(stream))
    }
}

impl Listener {
    pub(super) fn ready(&self, bus: &Shared) -> Result<bool> {
        let Backend::Playback(m) = &self.0 else {
            bail!(startup::CAPTURE)
        };
        let ready = startup::ready(bus, &m.receiving, || {
            objc2::rc::autoreleasepool(|_| match &m.capture {
                Some(c) => startup::probe(|| c.unmuted_monitor(&m.id), |d| c.set_description(d)),
                None => startup::loopback_permission(),
            })
        })?;
        if ready {
            self.check()?;
        }
        Ok(ready)
    }

    pub(super) fn check_input(&self) -> Result<()> {
        let Backend::Playback(m) = &self.0 else {
            bail!(startup::CAPTURE)
        };
        startup::progress(&m.receiving)?;
        objc2::rc::autoreleasepool(|_| match &m.capture {
            Some(c) => c.unmuted_monitor(&m.id).context(startup::CAPTURE).map(drop),
            None => {
                ensure!(startup::loopback_permission()?, startup::CAPTURE);
                Ok(())
            }
        })
    }

    pub(super) fn check(&self) -> Result<()> {
        let Backend::Playback(m) = &self.0 else {
            return Ok(());
        };
        let selected = &m.selected;
        ensure!(
            source(&m.id, selected.purpose)? == *selected,
            "Playback source changed. Reselect the device."
        );
        let bound = m.unit.borrow();
        let unit = bound.unit();
        let current: u32 = unit.get_property(CURRENT_DEVICE, Scope::Global, Element::Output)?;
        let device = unit.stream_format(Scope::Input, Element::Input)?;
        ensure!(
            device.channels as usize == selected.map.stride
                && device.sample_rate == f64::from(m.rate),
            "Playback format changed. Reselect the device."
        );
        let verified = if let Some(c) = &m.capture {
            current == c.aggregate.id
                && c.matches(selected)
                && (!matches!(selected.input, Input::DuplexTap { .. })
                    || objc2::rc::autoreleasepool(|_| c.unmuted_monitor(&m.id).is_some()))
        } else {
            selected.input.binding(selected.device, None) == Some(current)
        };
        ensure!(
            verified,
            "The selected playback input is no longer available."
        );
        Ok(())
    }
    pub(super) fn play(&self) -> Result<()> {
        self.check()?;
        match &self.0 {
            Backend::Other(stream) => stream.play()?,
            Backend::Playback(m) => m.unit.borrow_mut().start().context(startup::CAPTURE)?,
        }
        Ok(())
    }
}

fn prepare(
    id: &str,
    selected: &Source,
    capture: Option<&Capture>,
) -> Result<(AudioUnit, StreamFormat)> {
    let object = selected
        .input
        .binding(selected.device, capture.map(|c| c.aggregate.id))
        .context("The private Core Audio monitor is unavailable.")?;
    if let Some(c) = capture {
        ensure!(
            c.matches(selected),
            "The private Core Audio monitor is unavailable."
        );
    }
    // Bind AUHAL to this exact AudioObjectID. Never select a default
    // input, fall back to another device, or set a physical format.
    ensure!(
        source(id, selected.purpose)? == *selected,
        "Playback source changed."
    );
    let mut unit = audio_unit_from_device_id_uninitialized(object, true)
        .context("Could not open the selected Core Audio monitor.")?;
    let current: u32 = unit.get_property(CURRENT_DEVICE, Scope::Global, Element::Output)?;
    ensure!(
        current == object,
        "Core Audio selected another audio input."
    );
    let device = unit.stream_format(Scope::Input, Element::Input)?;
    let map = selected.map;
    ensure!(
        device.channels as usize == map.stride
            && (32000.0..=192000.0).contains(&device.sample_rate)
            && device.sample_rate.fract() == 0.0,
        "Playback source format is unavailable or changed."
    );
    // Core Audio can clock a private aggregate independently. Request
    // interleaved floats at its actual rate on the client side only.
    let client = StreamFormat {
        sample_rate: device.sample_rate,
        channels: device.channels,
        sample_format: SampleFormat::F32,
        flags: LinearPcmFlags::IS_FLOAT | LinearPcmFlags::IS_PACKED,
    };
    unit.set_stream_format(client, Scope::Output, Element::Input)?;
    Ok((unit, client))
}

pub(super) fn listen(
    id: &str,
    shared: &Shared,
    count: usize,
    allow_loopback: bool,
) -> Result<(Listener, Vec<Tap>)> {
    let purpose = Purpose::monitor(shared, allow_loopback)?;
    let selected = source(id, purpose)?;
    // A layout change after Refresh must never silently opt the listener
    // in to the first-eight convention or override the order they saw.
    ensure!(
        selected.loopback() == shared.meters.as_ref().and_then(|m| m.loopback),
        "Audio devices changed. Refresh and choose the endpoint again."
    );
    let capture = selected
        .input
        .is_tap()
        .then(|| objc2::rc::autoreleasepool(|_| Capture::open(id, &selected, Processes::All)))
        .transpose()?;
    let (unit, client) = prepare(id, &selected, capture.as_ref())?;
    let map = selected.map;
    let outputs = (0..count)
        .map(|_| Tap::new(client.sample_rate as u32))
        .collect::<Vec<_>>();
    let taps = outputs.clone();
    let bus = shared.clone();
    let receiving = Arc::new(AtomicBool::new(false));
    let heartbeat = receiving.clone();
    let mut unit = io::Unit::input(unit, shared, map.stride, move |data| {
        // The input unit has already validated and rendered this complete
        // buffer. A silent buffer still proves its clock is advancing.
        heartbeat.store(true, Ordering::Release);
        if bus.stopped() || !bus.opened.load(Ordering::Acquire) {
            return true;
        }
        if !map.accepts_block(data) {
            if let Some(meters) = &bus.meters {
                meters.unmapped_channels.store(true, Ordering::Release);
            }
            return false;
        }
        for tap in &taps {
            map.feed(tap, data);
        }
        true
    })?;
    unit.initialize().context(
        "Could not initialize playback capture. Check recording permission for this app.",
    )?;
    let listener = Listener(Backend::Playback(Box::new(Monitor {
        unit: RefCell::new(unit),
        capture,
        receiving,
        id: id.to_owned(),
        selected,
        rate: client.sample_rate as u32,
    })));
    listener.check()?;
    if let Some(m) = &shared.meters {
        m.set_map(map.present());
    }
    Ok((listener, outputs))
}

impl Map {
    fn feed(&self, tap: &Tap, data: &[f32]) {
        let samples = data.len() / self.stride * self.width;
        tap.feed(samples, self.width, |i| self.sample(data, i));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const FORMAT: (u16, u32) = (16, 48_000);
    fn verified() -> VirtualInput {
        VirtualInput {
            transport: hal::kAudioDeviceTransportTypeVirtual,
            model: MODEL.into(),
            format: FORMAT,
        }
    }
    #[test]
    fn only_explicit_verified_loopback_can_bind_a_device_directly_for_input() {
        assert_eq!(
            loopback_input("HDMI", false, &[], &[3], (8, 48_000), |_| unreachable!()).unwrap(),
            None
        );
        for (id, allowed, inputs) in [
            ("BlackHole 16ch", true, &[2][..]),
            ("BlackHole2ch_UID", true, &[2]),
            ("Headset", true, &[2]),
            (LOOPBACK, false, &[2]),
            (LOOPBACK, true, &[]),
            (LOOPBACK, true, &[2, 4]),
        ] {
            assert!(loopback_input(id, allowed, inputs, &[3], FORMAT, |_| unreachable!()).is_err());
        }
        let check = |out: &[u32], input| {
            loopback_input(LOOPBACK, true, &[2], out, FORMAT, |id| {
                assert_eq!(id, 2);
                input
            })
        };
        assert_eq!(check(&[3], Some(verified())).unwrap(), Some(2));
        for bad in [
            None,
            Some(VirtualInput {
                model: "Other".into(),
                ..verified()
            }),
            Some(VirtualInput {
                transport: u32::from_be_bytes(*b"usb "),
                ..verified()
            }),
            Some(VirtualInput {
                format: (8, 48_000),
                ..verified()
            }),
            Some(VirtualInput {
                format: (16, 44_100),
                ..verified()
            }),
        ] {
            assert!(check(&[3], bad).is_err());
        }
        for outputs in [&[2][..], &[], &[3, 4]] {
            assert!(check(outputs, Some(verified())).is_err());
        }
    }

    #[test]
    fn partial_and_completed_taps_release_exactly_once_in_dependency_order() {
        use std::sync::Mutex;
        static RELEASED: Mutex<Vec<u32>> = Mutex::new(Vec::new());
        let fake = |id| Object {
            id,
            destroy: |id| RELEASED.lock().unwrap().push(id),
        };
        let open = |fail: bool| {
            let tap = fake(1);
            if fail {
                return None;
            }
            Some(Capture {
                aggregate: fake(2),
                tap,
                uid: String::new(),
            })
        };
        assert!(open(true).is_none());
        let guard = open(false).unwrap();
        assert_eq!(*RELEASED.lock().unwrap(), [1]);
        drop(guard);
        assert_eq!(*RELEASED.lock().unwrap(), [1, 2, 1]);
    }
}
